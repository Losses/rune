//! Cosmos semantic map SoA queries, graph routing, listening journeys, and SAE steering.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use anyhow::{Result, bail};
use chrono::{NaiveDate, Utc};
use sea_orm::sea_query::{Expr, Func, OnConflict};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect,
};

use crate::actions::history::codec::{
    CosmosSoaNode, decode_coords_blob, decode_neighbors_blob, decode_sae_concepts_blob,
    decode_sae_top_atoms_blob, encode_coords_blob, encode_cosmos_soa_20b, encode_neighbors_blob,
    encode_sae_concepts_blob, encode_sae_top_atoms_blob,
};
use crate::actions::history::queries::{
    HybridRangeParts, aggregate_track_plays_hybrid, split_hybrid_range,
};
use crate::actions::history::rollup::drain_dirty_dates_for_range;
use crate::actions::history::types::{
    ComparableRange, CosmosInitPayload, CosmosJourney, CosmosJourneyMode, CosmosJourneyPoint,
    CosmosNodeDetail, CosmosRoute, CosmosSteerResult, PeriodScope,
};
use crate::entities::{
    audio_artists, history_monthly_track_rollups, media_files, media_semantic_map_coords,
    music_metadata, playback_history_events, portable_albums, portable_artists,
    track_album_sources,
};

/// Active semantic map pipeline coordinates filter matching `idx_msmc_pipeline`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCosmosPipeline {
    pub pipeline_sha256: String,
    pub projection_version: i32,
    pub taxonomy_version: i32,
}

/// Input payload to upsert a track's semantic map coordinates and SAE features.
#[derive(Debug, Clone)]
pub struct UpsertCosmosCoordsInput {
    pub file_id: i32,
    pub track_uuid: String,
    pub pipeline: ActiveCosmosPipeline,
    pub sector_id: String,
    pub sector_confidence: f64,
    pub coords: Vec<(u8, [f32; 3])>,
    pub sae_top_atoms: Vec<(u16, f32)>,
    pub sae_concepts: Vec<f32>,
    pub neighbors: Vec<(u32, u16)>,
}

/// Map a sector slug to a compact `u8` index for the 20-byte packed SoA payload.
pub fn sector_id_to_u8(sector_id: &str) -> u8 {
    match sector_id {
        "acoustic" | "organic" | "world_0" => 0,
        "electronic" | "synthetic" | "world_1" => 1,
        "ambient" | "atmospheric" | "world_2" => 2,
        "energetic" | "driving" | "world_3" => 3,
        "melancholic" | "intimate" | "world_4" => 4,
        "eclectic" | "experimental" | "world_5" => 5,
        other => {
            let mut hash = 0_u8;
            for b in other.bytes() {
                hash = hash.wrapping_mul(31).wrapping_add(b);
            }
            hash % 6
        }
    }
}

/// Process-local monotonic counter incremented on every `upsert_cosmos_coords` call
/// so in-place coordinate/concept/sector updates always invalidate cached indexes even
/// when they occur within the same timestamp tick.
static COSMOS_COORDS_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Upsert a track's Cosmos coordinates and SAE blobs into `media_semantic_map_coords`.
pub async fn upsert_cosmos_coords(
    db: &DatabaseConnection,
    input: UpsertCosmosCoordsInput,
) -> Result<()> {
    if !input.sector_confidence.is_finite() {
        bail!("sector_confidence must be finite");
    }
    let coords_blob = encode_coords_blob(&input.coords)?;
    let sae_top_atoms_blob = encode_sae_top_atoms_blob(&input.sae_top_atoms)?;
    let sae_concepts_blob = encode_sae_concepts_blob(&input.sae_concepts)?;
    let neighbors_blob = encode_neighbors_blob(&input.neighbors)?;
    let now = Utc::now().to_rfc3339();

    media_semantic_map_coords::Entity::insert(media_semantic_map_coords::ActiveModel {
        file_id: Set(input.file_id),
        track_uuid: Set(input.track_uuid),
        pipeline_sha256: Set(input.pipeline.pipeline_sha256),
        projection_version: Set(input.pipeline.projection_version),
        taxonomy_version: Set(input.pipeline.taxonomy_version),
        sector_id: Set(input.sector_id),
        sector_confidence: Set(input.sector_confidence),
        coords_blob: Set(coords_blob),
        sae_top_atoms_blob: Set(sae_top_atoms_blob),
        sae_concepts_blob: Set(sae_concepts_blob),
        neighbors_blob: Set(neighbors_blob),
        updated_at: Set(now),
    })
    .on_conflict(
        OnConflict::column(media_semantic_map_coords::Column::FileId)
            .update_columns([
                media_semantic_map_coords::Column::TrackUuid,
                media_semantic_map_coords::Column::PipelineSha256,
                media_semantic_map_coords::Column::ProjectionVersion,
                media_semantic_map_coords::Column::TaxonomyVersion,
                media_semantic_map_coords::Column::SectorId,
                media_semantic_map_coords::Column::SectorConfidence,
                media_semantic_map_coords::Column::CoordsBlob,
                media_semantic_map_coords::Column::SaeTopAtomsBlob,
                media_semantic_map_coords::Column::SaeConceptsBlob,
                media_semantic_map_coords::Column::NeighborsBlob,
                media_semantic_map_coords::Column::UpdatedAt,
            ])
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;

    COSMOS_COORDS_EPOCH.fetch_add(1, AtomicOrdering::Release);
    Ok(())
}

fn active_cosmos_query(
    pipeline: &ActiveCosmosPipeline,
) -> sea_orm::Select<media_semantic_map_coords::Entity> {
    // Hits index `idx_msmc_pipeline` (pipeline_sha256, projection_version, taxonomy_version).
    media_semantic_map_coords::Entity::find()
        .filter(media_semantic_map_coords::Column::PipelineSha256.eq(&pipeline.pipeline_sha256))
        .filter(
            media_semantic_map_coords::Column::ProjectionVersion.eq(pipeline.projection_version),
        )
        .filter(media_semantic_map_coords::Column::TaxonomyVersion.eq(pipeline.taxonomy_version))
        .order_by_asc(media_semantic_map_coords::Column::FileId)
}

fn select_lens_coords(blob: &[u8], lens_id: u8) -> [f32; 3] {
    let Ok(lenses) = decode_coords_blob(blob) else {
        return [0.0, 0.0, 0.0];
    };
    lenses
        .iter()
        .find(|(id, _)| *id == lens_id)
        .or_else(|| lenses.first())
        .map(|(_, xyz)| *xyz)
        .unwrap_or([0.0, 0.0, 0.0])
}

/// Build the packed 20 B/track Cosmos initialization payload for the active pipeline and scope.
pub async fn query_cosmos_init(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    pipeline: &ActiveCosmosPipeline,
    lens_id: u8,
) -> Result<CosmosInitPayload> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    if let Some(cur) = resolved.current.as_ref() {
        drain_dirty_dates_for_range(db, Some(&cur.start_date), Some(&cur.end_date)).await?;
    } else {
        drain_dirty_dates_for_range(db, None, None).await?;
    }

    let rows: Vec<(i32, String, String, Vec<u8>)> = active_cosmos_query(pipeline)
        .select_only()
        .column(media_semantic_map_coords::Column::FileId)
        .column(media_semantic_map_coords::Column::TrackUuid)
        .column(media_semantic_map_coords::Column::SectorId)
        .column(media_semantic_map_coords::Column::CoordsBlob)
        .into_tuple()
        .all(db)
        .await?;
    let track_plays = aggregate_track_plays_hybrid(db, resolved.current.as_ref()).await?;

    let mut nodes = Vec::with_capacity(rows.len());
    let mut lit_tracks = 0_usize;
    let mut max_plays = 0_u32;
    let mut brightest_track_key: Option<String> = None;
    let mut brightest_file_id: Option<i32> = None;

    for (file_id, track_uuid, sector_id, coords_blob) in &rows {
        let plays = track_plays
            .get(track_uuid)
            .map(|a| a.plays.max(0) as u32)
            .unwrap_or(0);
        if plays > 0 {
            lit_tracks += 1;
            if plays > max_plays {
                max_plays = plays;
                brightest_track_key = Some(track_uuid.clone());
                brightest_file_id = Some(*file_id);
            }
        }
        let coords = select_lens_coords(coords_blob, lens_id);
        let flags = u8::from(plays > 0);
        let play_weight = u16::try_from(plays).unwrap_or(u16::MAX);
        nodes.push(CosmosSoaNode {
            file_id: (*file_id).max(0) as u32,
            sector_id: sector_id_to_u8(sector_id),
            coords,
            flags,
            play_weight,
        });
    }

    let packed_soa_20b = encode_cosmos_soa_20b(&nodes);
    Ok(CosmosInitPayload {
        packed_soa_20b,
        total_tracks: rows.len(),
        lit_tracks,
        brightest_track_key,
        brightest_file_id,
        max_plays,
    })
}

/// Fetch full Cosmos node metadata and decoded blobs for a single track.
pub async fn query_cosmos_node_detail(
    db: &DatabaseConnection,
    file_id: i32,
    pipeline: &ActiveCosmosPipeline,
) -> Result<Option<CosmosNodeDetail>> {
    let Some(row) = media_semantic_map_coords::Entity::find_by_id(file_id)
        .filter(media_semantic_map_coords::Column::PipelineSha256.eq(&pipeline.pipeline_sha256))
        .filter(
            media_semantic_map_coords::Column::ProjectionVersion.eq(pipeline.projection_version),
        )
        .filter(media_semantic_map_coords::Column::TaxonomyVersion.eq(pipeline.taxonomy_version))
        .one(db)
        .await?
    else {
        return Ok(None);
    };

    let coords = decode_coords_blob(&row.coords_blob)?;
    let top_atoms = decode_sae_top_atoms_blob(&row.sae_top_atoms_blob)?;
    let neighbors = decode_neighbors_blob(&row.neighbors_blob)?;

    let title = music_metadata::audio::Entity::find_by_id(file_id)
        .one(db)
        .await?
        .map(|a| a.title)
        .filter(|t| !t.is_empty());
    let title = match title {
        Some(t) => t,
        None => media_files::Entity::find_by_id(file_id)
            .one(db)
            .await?
            .map(|f| f.file_name)
            .unwrap_or_else(|| row.track_uuid.clone()),
    };

    let artist = audio_artists::Entity::find()
        .filter(audio_artists::Column::TrackUuid.eq(&row.track_uuid))
        .find_also_related(portable_artists::Entity)
        .one(db)
        .await?
        .and_then(|(_, a)| a.map(|x| x.name))
        .unwrap_or_default();

    let album = track_album_sources::Entity::find()
        .filter(track_album_sources::Column::TrackUuid.eq(&row.track_uuid))
        .find_also_related(portable_albums::Entity)
        .one(db)
        .await?
        .and_then(|(_, a)| a.map(|x| x.name))
        .unwrap_or_default();

    Ok(Some(CosmosNodeDetail {
        file_id: row.file_id,
        track_uuid: row.track_uuid,
        title,
        artist,
        album,
        sector_id: row.sector_id,
        sector_confidence: if row.sector_confidence.is_finite() {
            row.sector_confidence
        } else {
            0.0
        },
        coords,
        top_atoms,
        neighbors,
    }))
}

#[derive(Copy, Clone, PartialEq)]
struct RouteState {
    cost: f64,
    hops: usize,
    node: i32,
}

impl Eq for RouteState {}

impl Ord for RouteState {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| other.hops.cmp(&self.hops))
            .then_with(|| other.node.cmp(&self.node))
    }
}

impl PartialOrd for RouteState {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Find a highest-similarity semantic route between two tracks in the active Cosmos graph.
pub async fn query_cosmos_routes(
    db: &DatabaseConnection,
    start_file_id: i32,
    target_file_id: i32,
    pipeline: &ActiveCosmosPipeline,
    max_hops: usize,
) -> Result<Option<CosmosRoute>> {
    if start_file_id == target_file_id {
        return Ok(Some(CosmosRoute {
            hops: vec![start_file_id],
            total_similarity: 1.0,
        }));
    }

    let rows: Vec<(i32, Vec<u8>)> = active_cosmos_query(pipeline)
        .select_only()
        .column(media_semantic_map_coords::Column::FileId)
        .column(media_semantic_map_coords::Column::NeighborsBlob)
        .into_tuple()
        .all(db)
        .await?;
    let mut adj: HashMap<i32, Vec<(i32, f64)>> = HashMap::with_capacity(rows.len());
    for (file_id, neighbors_blob) in rows {
        if let Ok(neighbors) = decode_neighbors_blob(&neighbors_blob) {
            let edges = neighbors
                .into_iter()
                .filter_map(|(nid, sim_q16)| {
                    let target = i32::try_from(nid).ok()?;
                    Some((target, f64::from(sim_q16) / f64::from(u16::MAX)))
                })
                .collect();
            adj.insert(file_id, edges);
        }
    }

    if !adj.contains_key(&start_file_id) || !adj.contains_key(&target_file_id) {
        return Ok(None);
    }

    let mut dist: HashMap<i32, f64> = HashMap::new();
    let mut prev: HashMap<i32, (i32, f64)> = HashMap::new();
    let mut heap = BinaryHeap::new();
    dist.insert(start_file_id, 0.0);
    heap.push(RouteState {
        cost: 0.0,
        hops: 0,
        node: start_file_id,
    });

    let limit_hops = max_hops.max(1);
    while let Some(state) = heap.pop() {
        if state.node == target_file_id {
            let mut hops = vec![target_file_id];
            let mut sim_sum = 0.0;
            let mut cur = target_file_id;
            while let Some(&(parent, edge_sim)) = prev.get(&cur) {
                hops.push(parent);
                sim_sum += edge_sim;
                cur = parent;
            }
            hops.reverse();
            return Ok(Some(CosmosRoute {
                hops,
                total_similarity: sim_sum,
            }));
        }
        if state.hops >= limit_hops {
            continue;
        }
        if let Some(&best) = dist.get(&state.node)
            && state.cost > best + 1e-12
        {
            continue;
        }
        if let Some(neighbors) = adj.get(&state.node) {
            for &(next, sim) in neighbors {
                let edge_cost = (1.0 - sim.clamp(0.0, 1.0)).max(1e-6);
                let next_cost = state.cost + edge_cost;
                if dist.get(&next).is_none_or(|&d| next_cost < d) {
                    dist.insert(next, next_cost);
                    prev.insert(next, (state.node, sim));
                    heap.push(RouteState {
                        cost: next_cost,
                        hops: state.hops + 1,
                        node: next,
                    });
                }
            }
        }
    }

    Ok(None)
}

/// Build a 3D Cosmos listening journey grouped by month, session, or date.
pub async fn query_cosmos_journeys(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    mode: CosmosJourneyMode,
    pipeline: &ActiveCosmosPipeline,
    lens_id: u8,
) -> Result<CosmosJourney> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    if let Some(cur) = resolved.current.as_ref() {
        drain_dirty_dates_for_range(db, Some(&cur.start_date), Some(&cur.end_date)).await?;
    } else {
        drain_dirty_dates_for_range(db, None, None).await?;
    }

    let rows: Vec<(String, Vec<u8>)> = active_cosmos_query(pipeline)
        .select_only()
        .column(media_semantic_map_coords::Column::TrackUuid)
        .column(media_semantic_map_coords::Column::CoordsBlob)
        .into_tuple()
        .all(db)
        .await?;
    let coord_by_uuid: HashMap<String, [f32; 3]> = rows
        .into_iter()
        .map(|(track_uuid, coords_blob)| {
            let xyz = select_lens_coords(&coords_blob, lens_id);
            (track_uuid, xyz)
        })
        .collect();

    let mut buckets: BTreeMap<String, ([f64; 3], i64)> = BTreeMap::new();
    if mode == CosmosJourneyMode::ByMonth {
        match resolved.current.as_ref() {
            None => {
                let m_rows: Vec<(String, String, i32)> =
                    history_monthly_track_rollups::Entity::find()
                        .select_only()
                        .column(history_monthly_track_rollups::Column::YearMonth)
                        .column(history_monthly_track_rollups::Column::TrackKey)
                        .column(history_monthly_track_rollups::Column::Plays)
                        .into_tuple()
                        .all(db)
                        .await?;
                for (year_month, track_key, plays) in m_rows {
                    let Some(&xyz) = coord_by_uuid.get(&track_key) else {
                        continue;
                    };
                    let p = i64::from(plays);
                    let pf = p as f64;
                    let entry = buckets.entry(year_month).or_insert(([0.0, 0.0, 0.0], 0));
                    entry.0[0] += f64::from(xyz[0]) * pf;
                    entry.0[1] += f64::from(xyz[1]) * pf;
                    entry.0[2] += f64::from(xyz[2]) * pf;
                    entry.1 += p;
                }
            }
            Some(cur) => {
                let HybridRangeParts {
                    interior,
                    boundaries,
                } = split_hybrid_range(cur)?;
                if let Some((ym_start, ym_end)) = interior {
                    let m_rows: Vec<(String, String, i32)> =
                        history_monthly_track_rollups::Entity::find()
                            .select_only()
                            .column(history_monthly_track_rollups::Column::YearMonth)
                            .column(history_monthly_track_rollups::Column::TrackKey)
                            .column(history_monthly_track_rollups::Column::Plays)
                            .filter(history_monthly_track_rollups::Column::YearMonth.gte(&ym_start))
                            .filter(history_monthly_track_rollups::Column::YearMonth.lte(&ym_end))
                            .into_tuple()
                            .all(db)
                            .await?;
                    for (year_month, track_key, plays) in m_rows {
                        let Some(&xyz) = coord_by_uuid.get(&track_key) else {
                            continue;
                        };
                        let p = i64::from(plays);
                        let pf = p as f64;
                        let entry = buckets.entry(year_month).or_insert(([0.0, 0.0, 0.0], 0));
                        entry.0[0] += f64::from(xyz[0]) * pf;
                        entry.0[1] += f64::from(xyz[1]) * pf;
                        entry.0[2] += f64::from(xyz[2]) * pf;
                        entry.1 += p;
                    }
                }
                for b in boundaries {
                    let events: Vec<(String, String)> = playback_history_events::Entity::find()
                        .select_only()
                        .column(playback_history_events::Column::TrackKey)
                        .column(playback_history_events::Column::LocalDate)
                        .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                        .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                        .into_tuple()
                        .all(db)
                        .await?;
                    for (track_key, local_date) in events {
                        let Some(&xyz) = coord_by_uuid.get(&track_key) else {
                            continue;
                        };
                        let Some(ym) = local_date.get(..7) else {
                            continue;
                        };
                        let entry = buckets.entry(ym.to_owned()).or_insert(([0.0, 0.0, 0.0], 0));
                        entry.0[0] += f64::from(xyz[0]);
                        entry.0[1] += f64::from(xyz[1]);
                        entry.0[2] += f64::from(xyz[2]);
                        entry.1 += 1;
                    }
                }
            }
        }
    } else {
        let mut q = playback_history_events::Entity::find()
            .select_only()
            .column(playback_history_events::Column::TrackKey)
            .column(playback_history_events::Column::LocalDate)
            .column(playback_history_events::Column::SessionId);
        if let Some(cur) = resolved.current.as_ref() {
            q = q
                .filter(playback_history_events::Column::LocalDate.gte(&cur.start_date))
                .filter(playback_history_events::Column::LocalDate.lte(&cur.end_date));
        }
        // No ORDER BY needed: aggregation into `BTreeMap` is commutative and avoids a huge temp B-tree.
        let events: Vec<(String, String, String)> = q.into_tuple().all(db).await?;

        for (track_key, local_date, session_id) in events {
            let Some(&xyz) = coord_by_uuid.get(&track_key) else {
                continue;
            };
            let label = match mode {
                CosmosJourneyMode::ByMonth => {
                    let Some(ym) = local_date.get(..7) else {
                        continue;
                    };
                    ym.to_owned()
                }
                CosmosJourneyMode::BySession => session_id,
                CosmosJourneyMode::ByDate => local_date,
            };
            let entry = buckets.entry(label).or_insert(([0.0, 0.0, 0.0], 0));
            entry.0[0] += f64::from(xyz[0]);
            entry.0[1] += f64::from(xyz[1]);
            entry.0[2] += f64::from(xyz[2]);
            entry.1 += 1;
        }
    }

    let points = buckets
        .into_iter()
        .map(|(label, (sum, plays))| {
            let denom = plays.max(1) as f64;
            CosmosJourneyPoint {
                label,
                centroid: [
                    (sum[0] / denom) as f32,
                    (sum[1] / denom) as f32,
                    (sum[2] / denom) as f32,
                ],
                plays,
            }
        })
        .collect();

    Ok(CosmosJourney { mode, points })
}

/// Pre-decoded in-memory SAE concept entry for fast `+1 / 0 / -1` cosine steering.
#[derive(Debug, Clone)]
pub struct CosmosConceptEntry {
    pub file_id: i32,
    pub track_uuid: String,
    pub sector_id: String,
    pub normalized_concepts: Vec<f32>,
}

/// In-memory Cosmos index supporting interactive SAE concept steering.
#[derive(Debug, Clone, Default)]
pub struct CosmosMemoryIndex {
    entries: Vec<CosmosConceptEntry>,
    dim: usize,
}

impl CosmosMemoryIndex {
    /// Lightweight fingerprint `(row_count, max_file_id, max_updated_at, coords_epoch)` for
    /// cache validation. Uses `idx_msmc_pipeline` without decoding BLOBs and invalidates on
    /// inserts, deletes, in-place coordinate/concept/sector upserts, and DB reopens.
    pub async fn pipeline_fingerprint(
        db: &DatabaseConnection,
        pipeline: &ActiveCosmosPipeline,
    ) -> Result<(u64, Option<i32>, Option<String>, u64)> {
        let epoch = COSMOS_COORDS_EPOCH.load(AtomicOrdering::Acquire);
        let row: Option<(i64, Option<i32>, Option<String>)> =
            media_semantic_map_coords::Entity::find()
                .select_only()
                .expr_as(
                    Func::count(Expr::col(media_semantic_map_coords::Column::FileId)),
                    "cnt",
                )
                .expr_as(
                    Func::max(Expr::col(media_semantic_map_coords::Column::FileId)),
                    "max_fid",
                )
                .expr_as(
                    Func::max(Expr::col(media_semantic_map_coords::Column::UpdatedAt)),
                    "max_updated_at",
                )
                .filter(
                    media_semantic_map_coords::Column::PipelineSha256.eq(&pipeline.pipeline_sha256),
                )
                .filter(
                    media_semantic_map_coords::Column::ProjectionVersion
                        .eq(pipeline.projection_version),
                )
                .filter(
                    media_semantic_map_coords::Column::TaxonomyVersion
                        .eq(pipeline.taxonomy_version),
                )
                .into_tuple()
                .one(db)
                .await?;
        let (cnt, max_fid, max_updated_at) = row.unwrap_or((0, None, None));
        Ok((cnt.max(0) as u64, max_fid, max_updated_at, epoch))
    }

    /// Load and pre-normalize all `f16` concept vectors for the active Cosmos pipeline.
    pub async fn load(db: &DatabaseConnection, pipeline: &ActiveCosmosPipeline) -> Result<Self> {
        let rows: Vec<(i32, String, String, Vec<u8>)> = active_cosmos_query(pipeline)
            .select_only()
            .column(media_semantic_map_coords::Column::FileId)
            .column(media_semantic_map_coords::Column::TrackUuid)
            .column(media_semantic_map_coords::Column::SectorId)
            .column(media_semantic_map_coords::Column::SaeConceptsBlob)
            .into_tuple()
            .all(db)
            .await?;
        let mut entries = Vec::with_capacity(rows.len());
        let mut dim = 0_usize;

        for (file_id, track_uuid, sector_id, sae_concepts_blob) in rows {
            let Ok(concepts) = decode_sae_concepts_blob(&sae_concepts_blob) else {
                log::warn!(
                    "Skipping track file_id={file_id} with invalid sae_concepts_blob in CosmosMemoryIndex::load"
                );
                continue;
            };
            if concepts.len() > dim {
                dim = concepts.len();
            }
            let normalized = l2_normalize(&concepts);
            entries.push(CosmosConceptEntry {
                file_id,
                track_uuid,
                sector_id,
                normalized_concepts: normalized,
            });
        }

        Ok(Self { entries, dim })
    }

    pub fn from_entries(mut entries: Vec<CosmosConceptEntry>) -> Self {
        for entry in &mut entries {
            for val in &mut entry.normalized_concepts {
                if !val.is_finite() {
                    *val = 0.0;
                }
            }
        }
        let dim = entries
            .iter()
            .map(|e| e.normalized_concepts.len())
            .max()
            .unwrap_or(0);
        Self { entries, dim }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Re-rank indexed tracks using `+1 / 0 / -1` concept weights via cosine similarity.
    pub fn steer(&self, weights: &[(usize, i8)], limit: usize) -> Vec<CosmosSteerResult> {
        if self.entries.is_empty() || self.dim == 0 || limit == 0 {
            return Vec::new();
        }

        let mut query = vec![0.0_f32; self.dim];
        for &(idx, raw_weight) in weights {
            if idx < self.dim {
                let w = raw_weight.clamp(-1, 1);
                query[idx] = f32::from(w);
            }
        }
        let q_norm = l2_normalize(&query);
        let q_has_signal = q_norm.iter().any(|&v| v != 0.0);
        if !q_has_signal {
            return Vec::new();
        }

        let mut scored: Vec<(usize, f32)> = self
            .entries
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let raw_score: f64 = entry
                    .normalized_concepts
                    .iter()
                    .zip(&q_norm)
                    .map(|(&a, &b)| {
                        if a.is_finite() && b.is_finite() {
                            f64::from(a) * f64::from(b)
                        } else {
                            0.0
                        }
                    })
                    .sum();
                let score = if raw_score.is_finite() {
                    raw_score as f32
                } else {
                    0.0
                };
                (idx, score)
            })
            .collect();

        let cmp = |a: &(usize, f32), b: &(usize, f32)| {
            b.1.total_cmp(&a.1)
                .then_with(|| self.entries[a.0].file_id.cmp(&self.entries[b.0].file_id))
        };
        if limit < scored.len() {
            scored.select_nth_unstable_by(limit, cmp);
            scored.truncate(limit);
        }
        scored.sort_by(cmp);

        scored
            .into_iter()
            .map(|(idx, score)| {
                let entry = &self.entries[idx];
                CosmosSteerResult {
                    file_id: entry.file_id,
                    track_uuid: entry.track_uuid.clone(),
                    sector_id: entry.sector_id.clone(),
                    score,
                }
            })
            .collect()
    }
}

fn l2_normalize(vec: &[f32]) -> Vec<f32> {
    let norm_sq: f64 = vec
        .iter()
        .map(|&v| {
            if v.is_finite() {
                f64::from(v) * f64::from(v)
            } else {
                0.0
            }
        })
        .sum();
    if !norm_sq.is_finite() || norm_sq <= 1e-12 {
        return vec![0.0; vec.len()];
    }
    let inv = norm_sq.sqrt().recip();
    vec.iter()
        .map(|&v| {
            if v.is_finite() {
                let scaled = (f64::from(v) * inv) as f32;
                if scaled.is_finite() { scaled } else { 0.0 }
            } else {
                0.0
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l2_normalize_handles_zero_non_finite_and_large_f32_vectors() {
        assert_eq!(l2_normalize(&[]), Vec::<f32>::new());
        assert_eq!(l2_normalize(&[0.0, 0.0, 0.0]), vec![0.0, 0.0, 0.0]);
        assert_eq!(
            l2_normalize(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY]),
            vec![0.0, 0.0, 0.0]
        );
        // Mixed finite + NaN ignores NaN instead of poisoning all entries.
        let mixed = l2_normalize(&[3.0, f32::NAN, 4.0]);
        assert!(mixed.iter().all(|v| v.is_finite()));
        assert!((mixed[0] - 0.6).abs() < 1e-5);
        assert_eq!(mixed[1], 0.0);
        assert!((mixed[2] - 0.8).abs() < 1e-5);

        // Large finite values that overflow f32*f32 must still normalize cleanly via f64.
        let huge = l2_normalize(&[3e20_f32, 4e20_f32]);
        assert!(huge.iter().all(|v| v.is_finite()));
        assert!((huge[0] - 0.6).abs() < 1e-5);
        assert!((huge[1] - 0.8).abs() < 1e-5);
    }

    #[test]
    fn steer_handles_adversarial_entries_unknown_concepts_empty_and_huge_limits() {
        let empty = CosmosMemoryIndex::default();
        assert!(empty.steer(&[(0, 1)], 10).is_empty());

        let idx = CosmosMemoryIndex::from_entries(vec![
            CosmosConceptEntry {
                file_id: 1,
                track_uuid: "t-nan".into(),
                sector_id: "unknown_sector".into(),
                normalized_concepts: vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY],
            },
            CosmosConceptEntry {
                file_id: 2,
                track_uuid: "t-zero".into(),
                sector_id: "acoustic".into(),
                normalized_concepts: vec![0.0, 0.0, 0.0],
            },
            CosmosConceptEntry {
                file_id: 3,
                track_uuid: "t-good".into(),
                sector_id: "electronic".into(),
                normalized_concepts: vec![1.0, 0.0, 0.0],
            },
        ]);

        // Unknown concept IDs or zero weights produce empty results.
        assert!(idx.steer(&[(999, 1)], 10).is_empty());
        assert!(idx.steer(&[(0, 0)], 10).is_empty());
        assert!(idx.steer(&[(0, 1)], 0).is_empty());

        // Extreme i8 weights clamp to [-1, 1]; NaN track must NOT rank above finite track.
        let results = idx.steer(&[(0, i8::MAX)], usize::MAX);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].file_id, 3);
        assert!(results.iter().all(|r| r.score.is_finite()));
        assert!((results[0].score - 1.0).abs() < 1e-5);
        assert_eq!(results[1].score, 0.0);
        assert_eq!(results[2].score, 0.0);

        // Unknown sector_id hashes deterministically into 0..6.
        assert!(sector_id_to_u8("totally_unknown_sector") < 6);
    }
}
