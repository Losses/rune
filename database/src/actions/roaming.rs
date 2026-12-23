//! Anchored similarity roaming engine with track-history and artist-spacing deduplication.
//!
//! Roaming stays anchored to the initial seed track(s) rather than iteratively chaining
//! track N as the new seed for track N+1, preventing gradual topic/mood drift.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use sea_orm::{
    ColumnTrait, EntityTrait, JoinType, QueryFilter, QueryOrder, QuerySelect, RelationTrait,
};
use semantic_tone::{CalibratedKnn, l2_normalize, unpack_f32_blob};

use crate::actions::analysis::{current_analysis_condition, get_centralized_analysis_result};
use crate::actions::recommendation::get_recommendation_by_parameter;
use crate::actions::semantic_tone::current_semantic_tone_condition;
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

/// Compute an anchored Semantic 64-D ranking over all verified tracks matching the
/// seed's `model_sha256` and embedding dimension.
///
/// The anchor is computed once from `seed_file_ids` (single seed embedding or
/// L2-normalized centroid of multiple seeds) and never updated during selection.
pub async fn semantic_anchored_ranking(
    main_db: &MainDbConnection,
    seed_file_ids: &[i32],
) -> Result<Option<Vec<i32>>> {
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
    let Some((seed_model, seed_dim_i32, seed_dim, anchor)) =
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

            Some((
                seed_model,
                seed_dim_i32,
                seed_dim,
                l2_normalize(&anchor_sum),
            ))
        })
        .await
        .context("Roaming seed anchor worker panicked")?
    else {
        return Ok(None);
    };

    let candidate_rows: Vec<(i32, i32, Vec<u8>)> = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::ModelSha256.eq(&seed_model))
        .filter(media_analysis_semantic_tone::Column::EmbeddingDim.eq(seed_dim_i32))
        .order_by_asc(media_analysis_semantic_tone::Column::FileId)
        .select_only()
        .columns([
            media_analysis_semantic_tone::Column::FileId,
            media_analysis_semantic_tone::Column::EmbeddingDim,
            media_analysis_semantic_tone::Column::EmbeddingBlob,
        ])
        .into_tuple::<(i32, i32, Vec<u8>)>()
        .all(main_db)
        .await?;

    tokio::task::spawn_blocking(move || {
        let mut ids: Vec<u32> = Vec::with_capacity(candidate_rows.len());
        let mut vectors: Vec<f32> = Vec::with_capacity(candidate_rows.len() * seed_dim);
        for (file_id, embedding_dim, embedding_blob) in candidate_rows {
            let Ok(id) = u32::try_from(file_id) else {
                continue;
            };
            let Ok(dim) = usize::try_from(embedding_dim) else {
                continue;
            };
            if dim != seed_dim || embedding_blob.len() != seed_dim * 4 {
                continue;
            }
            let start = vectors.len();
            let mut valid = true;
            for &chunk in embedding_blob.as_chunks::<4>().0 {
                let v = f32::from_le_bytes(chunk);
                if !v.is_finite() {
                    valid = false;
                    break;
                }
                vectors.push(v);
            }
            if !valid {
                vectors.truncate(start);
                continue;
            }
            ids.push(id);
        }

        let knn = CalibratedKnn::from_flat(seed_dim, ids, vectors);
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

/// Compute an anchored legacy 61-D Acoustic ranking over all vectors in `recommend_db`.
pub async fn acoustic_anchored_ranking(
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
    seed_file_ids: &[i32],
) -> Result<Vec<i32>> {
    if seed_file_ids.is_empty() {
        return Ok(Vec::new());
    }
    let total = recommend_db.vectors().len();
    if total == 0 {
        return Ok(Vec::new());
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
        return Ok(Vec::new());
    }
    let virtual_point: [f32; 61] = get_centralized_analysis_result(main_db, seed_file_ids.to_vec())
        .await
        .context("Failed to query centralized acoustic analysis for roaming")?
        .into();
    let ranked = get_recommendation_by_parameter(recommend_db, virtual_point, total)
        .context("Failed to compute acoustic roaming recommendations")?;
    Ok(ranked.into_iter().map(|(id, _)| id as i32).collect())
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

fn artists_collide(candidate_artists: &[String], window: &[&[String]]) -> bool {
    if candidate_artists.is_empty() || window.is_empty() {
        return false;
    }
    window.iter().any(|prev| {
        prev.iter()
            .any(|prev_artist| candidate_artists.iter().any(|a| a == prev_artist))
    })
}

fn pick_from_pool(
    pool: &[i32],
    selected: &mut Vec<i32>,
    artist_history: &mut Vec<Vec<String>>,
    artist_map: &HashMap<i32, Vec<String>>,
    artist_spacing: usize,
    limit: usize,
) {
    let mut used = vec![false; pool.len()];
    let empty: Vec<String> = Vec::new();

    while selected.len() < limit {
        let mut chosen_idx: Option<usize> = None;

        for spacing in (0..=artist_spacing).rev() {
            let window_start = artist_history.len().saturating_sub(spacing);
            let window: Vec<&[String]> = artist_history[window_start..]
                .iter()
                .map(Vec::as_slice)
                .collect();

            if let Some((idx, _)) = pool.iter().enumerate().find(|(idx, file_id)| {
                if used[*idx] {
                    return false;
                }
                if spacing == 0 {
                    return true;
                }
                let artists = artist_map.get(file_id).unwrap_or(&empty);
                !artists_collide(artists, &window)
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
        artist_history.push(artist_map.get(&file_id).cloned().unwrap_or_default());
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
    let mut artist_history: Vec<Vec<String>> = recent_track_ids[tail_start..]
        .iter()
        .map(|id| artist_map.get(id).cloned().unwrap_or_default())
        .collect();

    let mut selected = Vec::with_capacity(limit.min(fresh.len() + history.len()));
    pick_from_pool(
        &fresh,
        &mut selected,
        &mut artist_history,
        artist_map,
        artist_spacing,
        limit,
    );

    if allow_history_fallback && selected.len() < limit && !history.is_empty() {
        pick_from_pool(
            &history,
            &mut selected,
            &mut artist_history,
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
    initial_artist_history: &[Vec<String>],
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
    let mut artist_history = initial_artist_history.to_vec();
    let mut selected = Vec::with_capacity(limit);
    let empty: Vec<String> = Vec::new();

    while selected.len() < limit {
        let window_start = artist_history.len().saturating_sub(artist_spacing);
        let window: Vec<&[String]> = artist_history[window_start..]
            .iter()
            .map(Vec::as_slice)
            .collect();

        let (idx, &file_id) = fresh.iter().enumerate().find(|(idx, file_id)| {
            if used[*idx] {
                return false;
            }
            let artists = artist_map.get(file_id).unwrap_or(&empty);
            !artists_collide(artists, &window)
        })?;

        used[idx] = true;
        selected.push(file_id);
        artist_history.push(artist_map.get(&file_id).cloned().unwrap_or_default());
    }

    Some(selected)
}

/// Run anchored similarity roaming from `seed_file_ids` using `options`.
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

    let (ranked_candidates, effective_engine) = match options.engine {
        RoamingEngine::Semantic => {
            let ranked = semantic_anchored_ranking(main_db, seed_file_ids)
                .await?
                .unwrap_or_default();
            (ranked, RoamingEngine::Semantic)
        }
        RoamingEngine::Acoustic => {
            let ranked = acoustic_anchored_ranking(main_db, recommend_db, seed_file_ids).await?;
            (ranked, RoamingEngine::Acoustic)
        }
        RoamingEngine::Auto => {
            let semantic = semantic_anchored_ranking(main_db, seed_file_ids).await?;
            if let Some(sem_ranked) = semantic {
                let has_non_seed_semantic = sem_ranked.iter().any(|id| !seed_set.contains(id));
                if has_non_seed_semantic {
                    (sem_ranked, RoamingEngine::Semantic)
                } else {
                    match acoustic_anchored_ranking(main_db, recommend_db, seed_file_ids).await {
                        Ok(ac_ranked) if ac_ranked.iter().any(|id| !seed_set.contains(id)) => {
                            (ac_ranked, RoamingEngine::Acoustic)
                        }
                        _ => (sem_ranked, RoamingEngine::Semantic),
                    }
                }
            } else {
                let ranked =
                    acoustic_anchored_ranking(main_db, recommend_db, seed_file_ids).await?;
                (ranked, RoamingEngine::Acoustic)
            }
        }
    };

    if ranked_candidates.is_empty() {
        return Ok(RoamingResult {
            file_ids: Vec::new(),
            effective_engine,
        });
    }

    if options.artist_spacing == 0 {
        let file_ids = select_roaming_candidates(
            &ranked_candidates,
            recent_track_ids,
            &HashMap::new(),
            0,
            limit,
            true,
        );
        return Ok(RoamingResult {
            file_ids,
            effective_engine,
        });
    }

    let recent_set: HashSet<i32> = recent_track_ids.iter().copied().collect();
    let tail_start = recent_track_ids
        .len()
        .saturating_sub(options.artist_spacing);
    let recent_tail = &recent_track_ids[tail_start..];

    let mut window_end = limit
        .saturating_mul(4)
        .max(200)
        .min(ranked_candidates.len());

    let mut initial_ids = Vec::with_capacity(window_end + recent_tail.len());
    initial_ids.extend_from_slice(&ranked_candidates[..window_end]);
    initial_ids.extend_from_slice(recent_tail);
    let mut artist_map = load_track_artist_map(main_db, &initial_ids).await?;

    let initial_artist_history: Vec<Vec<String>> = recent_tail
        .iter()
        .map(|id| artist_map.get(id).cloned().unwrap_or_default())
        .collect();

    loop {
        if window_end == ranked_candidates.len() {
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
            &ranked_candidates[..window_end],
            &recent_set,
            &initial_artist_history,
            &artist_map,
            options.artist_spacing,
            limit,
        ) {
            return Ok(RoamingResult {
                file_ids,
                effective_engine,
            });
        }

        let prev_end = window_end;
        window_end = window_end.saturating_mul(2).min(ranked_candidates.len());
        let more = load_track_artist_map(main_db, &ranked_candidates[prev_end..window_end]).await?;
        artist_map.extend(more);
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
