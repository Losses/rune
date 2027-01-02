//! Anchored similarity roaming engine with track-history and artist-spacing deduplication.
//!
//! Roaming stays anchored to the initial seed track(s) rather than iteratively chaining
//! track N as the new seed for track N+1, preventing gradual topic/mood drift.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use sea_orm::{ColumnTrait, EntityTrait, JoinType, QueryFilter, QuerySelect, RelationTrait};
use semantic_tone::{l2_normalize, unpack_f32_blob};

use crate::actions::analysis::{current_analysis_condition, get_centralized_analysis_result};
use crate::actions::recommendation::recommend_from_vectors;
use crate::actions::semantic_tone::{
    current_semantic_tone_condition, get_or_build_semantic_tone_knn,
};
use crate::connection::{MainDbConnection, RecommendationDbConnection};
use crate::entities::{audio_artists, media_analysis, media_analysis_semantic_tone, media_files};

/// Default minimum number of intervening tracks before the same artist may repeat.
pub const DEFAULT_ROAMING_ARTIST_SPACING: usize = 3;

/// Similarity engine used for anchored roaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoamingEngine {
    /// Use Semantic 64-D anchored k-NN when the seed has current semantic analysis
    /// and semantic candidates exist; transparently fall back to legacy Acoustic
    /// recommendation otherwise.
    #[default]
    Auto,
    /// Use Semantic 64-D anchored k-NN exclusively.
    Semantic,
    /// Use legacy 61-D Acoustic recommendation exclusively.
    Acoustic,
}

impl RoamingEngine {
    /// Parse a persisted or wire engine identifier, defaulting to `Auto`.
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "semantic" => Self::Semantic,
            "acoustic" => Self::Acoustic,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Semantic => "semantic",
            Self::Acoustic => "acoustic",
        }
    }
}

/// Configuration for anchored similarity roaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoamingOptions {
    pub engine: RoamingEngine,
    /// Minimum number of intervening tracks before the same artist may repeat.
    /// `0` turns off artist-spacing deduplication.
    pub artist_spacing: usize,
}

impl Default for RoamingOptions {
    fn default() -> Self {
        Self {
            engine: RoamingEngine::Auto,
            artist_spacing: DEFAULT_ROAMING_ARTIST_SPACING,
        }
    }
}

/// Result of an anchored roaming query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoamingResult {
    pub file_ids: Vec<i32>,
    /// The concrete engine that produced `file_ids` (`Semantic` or `Acoustic`).
    pub effective_engine: RoamingEngine,
}

/// Returns `true` if `main_db` has at least one current verified Semantic Tone record.
pub async fn has_current_semantic_tone_analysis(main_db: &MainDbConnection) -> Result<bool> {
    let exists = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .select_only()
        .column(media_analysis_semantic_tone::Column::FileId)
        .into_tuple::<i32>()
        .one(main_db)
        .await
        .context("Failed to check Semantic Tone analysis availability")?
        .is_some();
    Ok(exists)
}

async fn resolve_semantic_anchor(
    main_db: &MainDbConnection,
    seed_file_ids: &[i32],
) -> Result<Option<(String, i32, Vec<f32>)>> {
    if seed_file_ids.is_empty() {
        return Ok(None);
    }

    let mut unique_seeds: Vec<i32> = Vec::with_capacity(seed_file_ids.len());
    let mut seen_seed_ids: HashSet<i32> = HashSet::with_capacity(seed_file_ids.len());
    for &id in seed_file_ids {
        if seen_seed_ids.insert(id) {
            unique_seeds.push(id);
        }
    }

    let mut raw_seed_rows: Vec<(i32, String, i32, Vec<u8>)> =
        Vec::with_capacity(unique_seeds.len());
    const SEED_CHUNK_SIZE: usize = 500;
    for chunk in unique_seeds.chunks(SEED_CHUNK_SIZE) {
        let rows: Vec<(i32, String, i32, Vec<u8>)> = media_analysis_semantic_tone::Entity::find()
            .join(
                JoinType::InnerJoin,
                media_analysis_semantic_tone::Relation::MediaFiles.def(),
            )
            .filter(current_semantic_tone_condition())
            .filter(media_analysis_semantic_tone::Column::FileId.is_in(chunk.iter().copied()))
            .select_only()
            .columns([
                media_analysis_semantic_tone::Column::FileId,
                media_analysis_semantic_tone::Column::ModelSha256,
                media_analysis_semantic_tone::Column::EmbeddingDim,
                media_analysis_semantic_tone::Column::EmbeddingBlob,
            ])
            .into_tuple::<(i32, String, i32, Vec<u8>)>()
            .all(main_db)
            .await?;
        raw_seed_rows.extend(rows);
    }

    let seed_ids_owned = seed_file_ids.to_vec();
    tokio::task::spawn_blocking(move || {
        let mut seed_by_id: HashMap<i32, (String, i32, Vec<f32>)> =
            HashMap::with_capacity(raw_seed_rows.len());
        for (file_id, model_sha256, embedding_dim, embedding_blob) in raw_seed_rows {
            let Ok(embedding) = unpack_f32_blob(
                &embedding_blob,
                Some(usize::try_from(embedding_dim).unwrap_or(0)),
            ) else {
                continue;
            };
            seed_by_id.insert(file_id, (model_sha256, embedding_dim, embedding));
        }

        let first_seed = seed_ids_owned
            .iter()
            .filter_map(|id| seed_by_id.get(id))
            .find(|(_, _, embedding)| !embedding.is_empty());

        let (seed_model, seed_dim_i32, first_emb) = first_seed?;
        let seed_model = seed_model.clone();
        let seed_dim_i32 = *seed_dim_i32;
        let seed_dim = first_emb.len();

        let mut anchor_sum = vec![0.0_f32; seed_dim];
        let mut seed_count = 0usize;
        let mut seen_seeds = HashSet::new();
        for &seed_id in &seed_ids_owned {
            if !seen_seeds.insert(seed_id) {
                continue;
            }
            let Some((model_sha256, _, embedding)) = seed_by_id.get(&seed_id) else {
                continue;
            };
            if model_sha256 != &seed_model || embedding.len() != seed_dim {
                continue;
            }
            let unit = l2_normalize(embedding);
            for (acc, val) in anchor_sum.iter_mut().zip(unit) {
                *acc += val;
            }
            seed_count += 1;
        }

        if seed_count == 0 {
            return None;
        }

        Some((seed_model, seed_dim_i32, l2_normalize(&anchor_sum)))
    })
    .await
    .context("Roaming seed anchor worker panicked")
}

/// Compute an anchored Semantic 64-D ranking over all verified tracks matching the
/// seed's `model_sha256` and embedding dimension.
///
/// The anchor is computed once from `seed_file_ids` (single seed embedding or
/// L2-normalized centroid of multiple seeds) and never updated during selection.
pub async fn semantic_anchored_ranking(
    main_db: &MainDbConnection,
    seed_file_ids: &[i32],
) -> Result<Option<Vec<i32>>> {
    let Some((seed_model, seed_dim_i32, anchor)) =
        resolve_semantic_anchor(main_db, seed_file_ids).await?
    else {
        return Ok(None);
    };

    let knn = get_or_build_semantic_tone_knn(main_db, &seed_model, seed_dim_i32).await?;
    tokio::task::spawn_blocking(move || {
        if knn.is_empty() {
            return None;
        }

        let ranked = knn
            .nearest(&anchor, knn.len())
            .into_iter()
            .map(|(id, _)| id as i32)
            .collect();
        Some(ranked)
    })
    .await
    .context("Roaming k-NN ranking worker panicked")
}

async fn resolve_acoustic_anchor(
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
    seed_file_ids: &[i32],
) -> Result<Option<[f32; 61]>> {
    if seed_file_ids.is_empty() {
        return Ok(None);
    }
    let total = recommend_db.vectors().len();
    if total == 0 {
        return Ok(None);
    }
    let mut has_analyzed_seed = false;
    for chunk in seed_file_ids.chunks(500) {
        if media_analysis::Entity::find()
            .join(
                JoinType::InnerJoin,
                media_analysis::Relation::MediaFiles.def(),
            )
            .filter(current_analysis_condition())
            .filter(media_analysis::Column::FileId.is_in(chunk.iter().copied()))
            .select_only()
            .column(media_analysis::Column::FileId)
            .into_tuple::<i32>()
            .one(main_db)
            .await
            .context("Failed to check acoustic analysis availability for roaming seeds")?
            .is_some()
        {
            has_analyzed_seed = true;
            break;
        }
    }
    if !has_analyzed_seed {
        return Ok(None);
    }
    let virtual_point: [f32; 61] = get_centralized_analysis_result(main_db, seed_file_ids.to_vec())
        .await
        .context("Failed to query centralized acoustic analysis for roaming")?
        .into();
    Ok(Some(virtual_point))
}

/// Compute an anchored legacy 61-D Acoustic ranking over all vectors in `recommend_db`.
pub async fn acoustic_anchored_ranking(
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
    seed_file_ids: &[i32],
) -> Result<Vec<i32>> {
    let Some(virtual_point) = resolve_acoustic_anchor(main_db, recommend_db, seed_file_ids).await?
    else {
        return Ok(Vec::new());
    };
    let vectors = recommend_db.vectors();
    let total = vectors.len();
    tokio::task::spawn_blocking(move || {
        recommend_from_vectors(&vectors, &virtual_point, total)
            .into_iter()
            .map(|(id, _)| id as i32)
            .collect()
    })
    .await
    .context("Acoustic roaming ranking worker panicked")
}

/// Load artist identifiers (`artist_uuid`) for a set of `media_files.id` values.
pub async fn load_track_artist_map(
    main_db: &MainDbConnection,
    file_ids: &[i32],
) -> Result<HashMap<i32, Vec<String>>> {
    let mut unique_ids: Vec<i32> = Vec::with_capacity(file_ids.len());
    let mut seen = HashSet::with_capacity(file_ids.len());
    for &id in file_ids {
        if seen.insert(id) {
            unique_ids.push(id);
        }
    }
    if unique_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut map: HashMap<i32, Vec<String>> = HashMap::new();
    const CHUNK_SIZE: usize = 500;

    for chunk in unique_ids.chunks(CHUNK_SIZE) {
        let rows: Vec<(i32, String)> = audio_artists::Entity::find()
            .join(
                JoinType::InnerJoin,
                audio_artists::Relation::MediaFiles.def(),
            )
            .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
            .select_only()
            .column(media_files::Column::Id)
            .column(audio_artists::Column::ArtistUuid)
            .into_tuple::<(i32, String)>()
            .all(main_db)
            .await
            .context("Failed to load track artists for roaming deduplication")?;

        for (file_id, artist_uuid) in rows {
            if !artist_uuid.trim().is_empty() {
                let entry = map.entry(file_id).or_default();
                if !entry.contains(&artist_uuid) {
                    entry.push(artist_uuid);
                }
            }
        }
    }

    Ok(map)
}

#[inline]
fn artists_collide_o1(
    candidate_artists: &[String],
    last_seen: &HashMap<String, usize>,
    current_slot: usize,
    spacing: usize,
) -> bool {
    if candidate_artists.is_empty() || spacing == 0 {
        return false;
    }
    candidate_artists.iter().any(|artist| {
        last_seen
            .get(artist)
            .is_some_and(|&prev_slot| current_slot.saturating_sub(prev_slot) <= spacing)
    })
}

fn pick_from_pool(
    pool: &[i32],
    selected: &mut Vec<i32>,
    last_seen: &mut HashMap<String, usize>,
    current_slot: &mut usize,
    artist_map: &HashMap<i32, Vec<String>>,
    artist_spacing: usize,
    limit: usize,
) {
    let mut used = vec![false; pool.len()];
    let empty: Vec<String> = Vec::new();

    while selected.len() < limit {
        let mut chosen_idx: Option<usize> = None;

        for spacing in (0..=artist_spacing).rev() {
            if let Some((idx, _)) = pool.iter().enumerate().find(|(idx, file_id)| {
                if used[*idx] {
                    return false;
                }
                if spacing == 0 {
                    return true;
                }
                let artists = artist_map.get(file_id).unwrap_or(&empty);
                !artists_collide_o1(artists, last_seen, *current_slot, spacing)
            }) {
                chosen_idx = Some(idx);
                break;
            }
        }

        let Some(idx) = chosen_idx else {
            break;
        };
        used[idx] = true;
        let file_id = pool[idx];
        selected.push(file_id);
        if let Some(artists) = artist_map.get(&file_id) {
            for artist in artists {
                last_seen.insert(artist.clone(), *current_slot);
            }
        }
        *current_slot += 1;
    }
}

/// Select up to `limit` roaming track IDs from anchor-ranked `ranked_candidates`,
/// applying track-history deduplication and artist-spacing deduplication with
/// graceful relaxation so small or single-artist libraries never stall.
pub fn select_roaming_candidates(
    ranked_candidates: &[i32],
    recent_track_ids: &[i32],
    artist_map: &HashMap<i32, Vec<String>>,
    artist_spacing: usize,
    limit: usize,
    allow_history_fallback: bool,
) -> Vec<i32> {
    if limit == 0 || ranked_candidates.is_empty() {
        return Vec::new();
    }

    let recent_set: HashSet<i32> = recent_track_ids.iter().copied().collect();
    let mut seen = HashSet::with_capacity(ranked_candidates.len());
    let mut fresh = Vec::with_capacity(ranked_candidates.len());
    let mut history = Vec::new();

    for &id in ranked_candidates {
        if !seen.insert(id) {
            continue;
        }
        if recent_set.contains(&id) {
            history.push(id);
        } else {
            fresh.push(id);
        }
    }

    // Seed artist history from the most recent `artist_spacing` tracks so the very first
    // picked track also respects artist spacing against recently played items.
    let tail_start = recent_track_ids.len().saturating_sub(artist_spacing);
    let mut last_seen: HashMap<String, usize> = HashMap::new();
    let mut current_slot = 0usize;
    for id in &recent_track_ids[tail_start..] {
        if let Some(artists) = artist_map.get(id) {
            for artist in artists {
                last_seen.insert(artist.clone(), current_slot);
            }
        }
        current_slot += 1;
    }

    let mut selected = Vec::with_capacity(limit.min(fresh.len() + history.len()));
    pick_from_pool(
        &fresh,
        &mut selected,
        &mut last_seen,
        &mut current_slot,
        artist_map,
        artist_spacing,
        limit,
    );

    if allow_history_fallback && selected.len() < limit && !history.is_empty() {
        pick_from_pool(
            &history,
            &mut selected,
            &mut last_seen,
            &mut current_slot,
            artist_map,
            artist_spacing,
            limit,
        );
    }

    selected
}

fn try_select_strict_fresh(
    ranked_prefix: &[i32],
    recent_set: &HashSet<i32>,
    initial_last_seen: &HashMap<String, usize>,
    initial_slot: usize,
    artist_map: &HashMap<i32, Vec<String>>,
    artist_spacing: usize,
    limit: usize,
) -> Option<Vec<i32>> {
    let mut seen = HashSet::with_capacity(ranked_prefix.len());
    let mut fresh = Vec::with_capacity(ranked_prefix.len());
    for &id in ranked_prefix {
        if seen.insert(id) && !recent_set.contains(&id) {
            fresh.push(id);
        }
    }
    if fresh.len() < limit {
        return None;
    }

    let mut used = vec![false; fresh.len()];
    let mut last_seen = initial_last_seen.clone();
    let mut current_slot = initial_slot;
    let mut selected = Vec::with_capacity(limit);
    let empty: Vec<String> = Vec::new();

    while selected.len() < limit {
        let (idx, &file_id) = fresh.iter().enumerate().find(|(idx, file_id)| {
            if used[*idx] {
                return false;
            }
            let artists = artist_map.get(file_id).unwrap_or(&empty);
            !artists_collide_o1(artists, &last_seen, current_slot, artist_spacing)
        })?;

        used[idx] = true;
        selected.push(file_id);
        if let Some(artists) = artist_map.get(&file_id) {
            for artist in artists {
                last_seen.insert(artist.clone(), current_slot);
            }
        }
        current_slot += 1;
    }

    Some(selected)
}

enum AnchorBackend {
    Semantic {
        knn: std::sync::Arc<semantic_tone::CalibratedKnn>,
        anchor: Vec<f32>,
    },
    Acoustic {
        vectors: crate::connection::RecommendationVectors,
        anchor: Box<[f32; 61]>,
    },
}

impl AnchorBackend {
    fn total(&self) -> usize {
        match self {
            Self::Semantic { knn, .. } => knn.len(),
            Self::Acoustic { vectors, .. } => vectors.len(),
        }
    }

    async fn rank_top_k(&self, k: usize) -> Result<Vec<i32>> {
        let capped = k.min(self.total());
        if capped == 0 {
            return Ok(Vec::new());
        }
        match self {
            Self::Semantic { knn, anchor } => {
                let knn = std::sync::Arc::clone(knn);
                let anchor = anchor.clone();
                tokio::task::spawn_blocking(move || {
                    knn.nearest(&anchor, capped)
                        .into_iter()
                        .map(|(id, _)| id as i32)
                        .collect()
                })
                .await
                .context("Roaming progressive k-NN worker panicked")
            }
            Self::Acoustic { vectors, anchor } => {
                let vectors = vectors.clone();
                let anchor = **anchor;
                tokio::task::spawn_blocking(move || {
                    recommend_from_vectors(&vectors, &anchor, capped)
                        .into_iter()
                        .map(|(id, _)| id as i32)
                        .collect()
                })
                .await
                .context("Acoustic progressive roaming worker panicked")
            }
        }
    }
}

/// Run anchored similarity roaming from `seed_file_ids` using `options` with
/// progressive Top-K ranking so large libraries avoid full-library sorts when
/// the top prefix satisfies `limit` and `artist_spacing`.
pub async fn roam_from_anchor(
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
    seed_file_ids: &[i32],
    recent_track_ids: &[i32],
    limit: usize,
    options: RoamingOptions,
) -> Result<RoamingResult> {
    if seed_file_ids.is_empty() || limit == 0 {
        let effective = match options.engine {
            RoamingEngine::Acoustic => RoamingEngine::Acoustic,
            _ => RoamingEngine::Semantic,
        };
        return Ok(RoamingResult {
            file_ids: Vec::new(),
            effective_engine: effective,
        });
    }

    let seed_set: HashSet<i32> = seed_file_ids.iter().copied().collect();

    let (backend, effective_engine) = match options.engine {
        RoamingEngine::Semantic => {
            let Some((seed_model, seed_dim_i32, anchor)) =
                resolve_semantic_anchor(main_db, seed_file_ids).await?
            else {
                return Ok(RoamingResult {
                    file_ids: Vec::new(),
                    effective_engine: RoamingEngine::Semantic,
                });
            };
            let knn = get_or_build_semantic_tone_knn(main_db, &seed_model, seed_dim_i32).await?;
            (
                AnchorBackend::Semantic { knn, anchor },
                RoamingEngine::Semantic,
            )
        }
        RoamingEngine::Acoustic => {
            let Some(anchor) =
                resolve_acoustic_anchor(main_db, recommend_db, seed_file_ids).await?
            else {
                return Ok(RoamingResult {
                    file_ids: Vec::new(),
                    effective_engine: RoamingEngine::Acoustic,
                });
            };
            (
                AnchorBackend::Acoustic {
                    vectors: recommend_db.vectors(),
                    anchor: Box::new(anchor),
                },
                RoamingEngine::Acoustic,
            )
        }
        RoamingEngine::Auto => {
            if let Some((seed_model, seed_dim_i32, anchor)) =
                resolve_semantic_anchor(main_db, seed_file_ids).await?
            {
                let knn =
                    get_or_build_semantic_tone_knn(main_db, &seed_model, seed_dim_i32).await?;
                let sem_backend = AnchorBackend::Semantic { knn, anchor };
                let probe_k = seed_set.len().saturating_add(1);
                let probe = sem_backend.rank_top_k(probe_k).await?;
                let has_non_seed_semantic = probe.iter().any(|id| !seed_set.contains(id));
                if has_non_seed_semantic {
                    (sem_backend, RoamingEngine::Semantic)
                } else if let Some(ac_anchor) =
                    resolve_acoustic_anchor(main_db, recommend_db, seed_file_ids).await?
                {
                    let ac_backend = AnchorBackend::Acoustic {
                        vectors: recommend_db.vectors(),
                        anchor: Box::new(ac_anchor),
                    };
                    let ac_probe = ac_backend.rank_top_k(probe_k).await?;
                    if ac_probe.iter().any(|id| !seed_set.contains(id)) {
                        (ac_backend, RoamingEngine::Acoustic)
                    } else {
                        (sem_backend, RoamingEngine::Semantic)
                    }
                } else {
                    (sem_backend, RoamingEngine::Semantic)
                }
            } else {
                let Some(anchor) =
                    resolve_acoustic_anchor(main_db, recommend_db, seed_file_ids).await?
                else {
                    return Ok(RoamingResult {
                        file_ids: Vec::new(),
                        effective_engine: RoamingEngine::Acoustic,
                    });
                };
                (
                    AnchorBackend::Acoustic {
                        vectors: recommend_db.vectors(),
                        anchor: Box::new(anchor),
                    },
                    RoamingEngine::Acoustic,
                )
            }
        }
    };

    let total = backend.total();
    if total == 0 {
        return Ok(RoamingResult {
            file_ids: Vec::new(),
            effective_engine,
        });
    }

    let recent_set: HashSet<i32> = recent_track_ids.iter().copied().collect();
    let mut window_end = limit
        .saturating_mul(4)
        .saturating_add(recent_set.len())
        .max(200)
        .min(total);

    if options.artist_spacing == 0 {
        let mut ranked = backend.rank_top_k(window_end).await?;
        let mut file_ids =
            select_roaming_candidates(&ranked, recent_track_ids, &HashMap::new(), 0, limit, false);
        if file_ids.len() < limit && window_end < total {
            ranked = backend.rank_top_k(total).await?;
            file_ids = select_roaming_candidates(
                &ranked,
                recent_track_ids,
                &HashMap::new(),
                0,
                limit,
                true,
            );
        } else if file_ids.len() < limit {
            file_ids = select_roaming_candidates(
                &ranked,
                recent_track_ids,
                &HashMap::new(),
                0,
                limit,
                true,
            );
        }
        return Ok(RoamingResult {
            file_ids,
            effective_engine,
        });
    }

    let tail_start = recent_track_ids
        .len()
        .saturating_sub(options.artist_spacing);
    let recent_tail = &recent_track_ids[tail_start..];

    let mut ranked_candidates = backend.rank_top_k(window_end).await?;
    let mut initial_ids = Vec::with_capacity(ranked_candidates.len() + recent_tail.len());
    initial_ids.extend_from_slice(&ranked_candidates);
    initial_ids.extend_from_slice(recent_tail);
    let mut artist_map = load_track_artist_map(main_db, &initial_ids).await?;

    let mut initial_last_seen: HashMap<String, usize> = HashMap::new();
    let mut initial_slot = 0usize;
    for id in recent_tail {
        if let Some(artists) = artist_map.get(id) {
            for artist in artists {
                initial_last_seen.insert(artist.clone(), initial_slot);
            }
        }
        initial_slot += 1;
    }

    loop {
        if window_end >= total {
            let file_ids = select_roaming_candidates(
                &ranked_candidates,
                recent_track_ids,
                &artist_map,
                options.artist_spacing,
                limit,
                true,
            );
            return Ok(RoamingResult {
                file_ids,
                effective_engine,
            });
        }

        if let Some(file_ids) = try_select_strict_fresh(
            &ranked_candidates,
            &recent_set,
            &initial_last_seen,
            initial_slot,
            &artist_map,
            options.artist_spacing,
            limit,
        ) {
            return Ok(RoamingResult {
                file_ids,
                effective_engine,
            });
        }

        let prev_len = ranked_candidates.len();
        window_end = window_end.saturating_mul(2).min(total);
        ranked_candidates = backend.rank_top_k(window_end).await?;
        if ranked_candidates.len() > prev_len {
            let more = load_track_artist_map(main_db, &ranked_candidates[prev_len..]).await?;
            artist_map.extend(more);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist_map(entries: &[(i32, &[&str])]) -> HashMap<i32, Vec<String>> {
        entries
            .iter()
            .map(|(id, artists)| (*id, artists.iter().map(|a| (*a).to_owned()).collect()))
            .collect()
    }

    #[test]
    fn artist_spacing_enforces_gap_between_same_artist() {
        // Ranked by similarity: 1(A), 2(A), 3(A), 4(B), 5(C), 6(D), 7(B)
        let ranked = vec![1, 2, 3, 4, 5, 6, 7];
        let artists = artist_map(&[
            (1, &["A"]),
            (2, &["A"]),
            (3, &["A"]),
            (4, &["B"]),
            (5, &["C"]),
            (6, &["D"]),
            (7, &["B"]),
        ]);

        let picked = select_roaming_candidates(&ranked, &[], &artists, 3, 6, true);
        // Slot 0: 1(A), Slot 1: 4(B), Slot 2: 5(C), Slot 3: 6(D), Slot 4: 2(A) (3 tracks since A), Slot 5: 7(B) (3 tracks since B)
        assert_eq!(picked, vec![1, 4, 5, 6, 2, 7]);
    }

    #[test]
    fn small_two_artist_library_gracefully_relaxes_spacing() {
        let ranked = vec![1, 2, 3, 4, 5, 6];
        let artists = artist_map(&[
            (1, &["A"]),
            (2, &["A"]),
            (3, &["A"]),
            (4, &["B"]),
            (5, &["B"]),
            (6, &["B"]),
        ]);

        let picked = select_roaming_candidates(&ranked, &[], &artists, 3, 6, true);
        // Alternating A and B maximizes spacing without stalling.
        assert_eq!(picked, vec![1, 4, 2, 5, 3, 6]);
    }

    #[test]
    fn single_artist_library_relaxes_to_zero_without_stalling() {
        let ranked = vec![1, 2, 3, 4];
        let artists = artist_map(&[(1, &["A"]), (2, &["A"]), (3, &["A"]), (4, &["A"])]);

        let picked = select_roaming_candidates(&ranked, &[], &artists, 3, 4, true);
        assert_eq!(picked, vec![1, 2, 3, 4]);
    }

    #[test]
    fn recent_track_history_is_deprioritized_and_relaxed_when_pool_exhausted() {
        let ranked = vec![1, 2, 3, 4];
        let artists = artist_map(&[(1, &["A"]), (2, &["B"]), (3, &["C"]), (4, &["D"])]);

        // Tracks 1 and 2 were recently played; fresh tracks 3 and 4 come first.
        let picked = select_roaming_candidates(&ranked, &[1, 2], &artists, 3, 2, true);
        assert_eq!(picked, vec![3, 4]);

        // Asking for more than fresh count gracefully falls back to history tracks.
        let picked_all = select_roaming_candidates(&ranked, &[1, 2], &artists, 3, 4, true);
        assert_eq!(picked_all, vec![3, 4, 1, 2]);
    }

    #[test]
    fn spacing_zero_preserves_exact_anchor_order() {
        let ranked = vec![1, 2, 3, 4];
        let artists = artist_map(&[(1, &["A"]), (2, &["A"]), (3, &["B"]), (4, &["A"])]);

        let picked = select_roaming_candidates(&ranked, &[], &artists, 0, 4, true);
        assert_eq!(picked, vec![1, 2, 3, 4]);
    }

    #[test]
    fn multi_artist_tracks_enforce_spacing_for_every_credited_artist() {
        let ranked = vec![1, 2, 3, 4, 5, 6];
        let artists = artist_map(&[
            (1, &["A", "B"]),
            (2, &["B"]),
            (3, &["A"]),
            (4, &["C"]),
            (5, &["D"]),
            (6, &["E"]),
        ]);

        let picked = select_roaming_candidates(&ranked, &[], &artists, 3, 6, true);
        // Track 1 credits both A and B, so both 2(B) and 3(A) must wait until 3 other tracks play.
        assert_eq!(picked, vec![1, 4, 5, 6, 2, 3]);

        // A multi-artist candidate also collides when any of its artists appeared in the window.
        let collab_ranked = vec![1, 2, 3];
        let collab_artists = artist_map(&[(1, &["A"]), (2, &["B", "A"]), (3, &["C"])]);
        let collab_picked =
            select_roaming_candidates(&collab_ranked, &[], &collab_artists, 1, 3, true);
        assert_eq!(collab_picked, vec![1, 3, 2]);
    }

    #[test]
    fn zero_artist_tracks_never_collide_and_still_advance_spacing_window() {
        // Track 2 has an explicit empty artist list; track 3 is absent from the map.
        let ranked = vec![1, 2, 3, 4, 5];
        let artists = artist_map(&[(1, &["A"]), (2, &[]), (4, &["A"]), (5, &["B"])]);

        let picked = select_roaming_candidates(&ranked, &[], &artists, 2, 5, true);
        // Tracks 2 and 3 have no artists so they never collide, and occupying two slots
        // clears Artist A from the spacing=2 window before track 4 is considered.
        assert_eq!(picked, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn duplicate_candidate_track_ids_are_deduplicated() {
        let ranked = vec![1, 1, 2, 1, 3, 2, 3];
        let artists = artist_map(&[(1, &["A"]), (2, &["B"]), (3, &["C"])]);

        let picked = select_roaming_candidates(&ranked, &[2, 2], &artists, 3, 5, true);
        // Each unique track ID is selected at most once; fresh tracks precede history fallback.
        assert_eq!(picked, vec![1, 3, 2]);
    }
}
