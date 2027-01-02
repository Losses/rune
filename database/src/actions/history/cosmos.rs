//! Cosmos semantic map SoA queries, graph routing, listening journeys, and SAE steering.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, Utc};
use sea_orm::sea_query::{Expr, Func, OnConflict};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, JoinType,
    QueryFilter, QueryOrder, QuerySelect, RelationTrait,
};

use crate::actions::history::codec::{
    CosmosSoaNode, decode_coords_blob, decode_neighbors_blob, decode_sae_concepts_blob,
    decode_sae_top_atoms_blob, encode_coords_blob, encode_cosmos_soa_20b, encode_neighbors_blob,
    encode_sae_concepts_blob, encode_sae_top_atoms_blob,
};
use crate::actions::history::queries::{
    HybridRangeParts, TrackPlayAgg, aggregate_track_plays_hybrid, split_hybrid_range,
};

use crate::actions::history::rollup::begin_rollup_read;
use crate::actions::history::types::{
    ComparableRange, CosmosInitPayload, CosmosJourney, CosmosJourneyMode, CosmosJourneyPoint,
    CosmosNodeDetail, CosmosRoute, CosmosSteerResult, DateRange, PeriodScope,
};
use crate::actions::semantic_tone::current_semantic_tone_condition;
use crate::entities::{
    audio_artists, history_monthly_track_rollups, history_rollup_meta,
    media_analysis_semantic_tone as tone, media_files, media_semantic_map_coords, music_metadata,
    playback_history_events, portable_albums, portable_artists, track_album_sources,
};

mod nearby;
mod preview;
mod projection;
pub use nearby::{CosmosNearbyIndex, CosmosNeighbor};
pub use preview::{CosmosPreviewCache, query_cosmos_preview, query_cosmos_preview_cached};
pub use projection::LOCAL_COSMOS_PIPELINE;
use projection::ensure_local_projections;
pub(super) use projection::ensure_played_projections;
pub(crate) use projection::project_tone;

/// Active semantic map pipeline coordinates filter matching `idx_msmc_pipeline`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

// Migration 49 tracks both coordinate writes and changes to the validity
// joins. A single primary-key lookup is enough on the hot path for a tap.
async fn cosmos_revision(db: &impl ConnectionTrait) -> Result<u64> {
    let row = history_rollup_meta::Entity::find_by_id("cosmos_revision")
        .one(db)
        .await?
        .context("Missing Cosmos revision")?;
    Ok(row.value.parse()?)
}

/// Upsert a track's Cosmos coordinates and SAE blobs into `media_semantic_map_coords`.
pub async fn upsert_cosmos_coords(
    db: &impl ConnectionTrait,
    input: UpsertCosmosCoordsInput,
) -> Result<()> {
    write_coordinates(db, vec![input], None).await?;
    Ok(())
}

// A new prediction may update a previously generated local point. It must
// leave points from explicitly installed external projections intact.
async fn write_coordinates(
    db: &impl ConnectionTrait,
    inputs: Vec<UpsertCosmosCoordsInput>,
    only_replace: Option<&str>,
) -> Result<u64> {
    use media_semantic_map_coords::Column as C;

    if inputs.is_empty() {
        return Ok(0);
    }
    let mut conflict = OnConflict::column(C::FileId);
    conflict.update_columns([
        C::TrackUuid,
        C::PipelineSha256,
        C::ProjectionVersion,
        C::TaxonomyVersion,
        C::SectorId,
        C::SectorConfidence,
        C::CoordsBlob,
        C::SaeTopAtomsBlob,
        C::SaeConceptsBlob,
        C::NeighborsBlob,
        C::UpdatedAt,
    ]);
    if let Some(pipeline) = only_replace {
        conflict.action_and_where(C::PipelineSha256.eq(pipeline));
    }
    let models = inputs
        .into_iter()
        .map(coordinate_model)
        .collect::<Result<Vec<_>>>()?;
    let affected = media_semantic_map_coords::Entity::insert_many(models)
        .on_conflict(conflict)
        .exec_without_returning(db)
        .await?;
    Ok(affected)
}

fn coordinate_model(
    input: UpsertCosmosCoordsInput,
) -> Result<media_semantic_map_coords::ActiveModel> {
    if !input.sector_confidence.is_finite() {
        bail!("sector_confidence must be finite");
    }
    let coords_blob = encode_coords_blob(&input.coords)?;
    let sae_top_atoms_blob = encode_sae_top_atoms_blob(&input.sae_top_atoms)?;
    let sae_concepts_blob = encode_sae_concepts_blob(&input.sae_concepts)?;
    let neighbors_blob = encode_neighbors_blob(&input.neighbors)?;
    let now = Utc::now().to_rfc3339();

    Ok(media_semantic_map_coords::ActiveModel {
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
}

// Imported projects have their own provenance. For Rune's projection, apply
// the same source/size/hash check to the calendar bands, map and steering.
pub(super) fn current_world_condition() -> sea_orm::Condition {
    use media_semantic_map_coords::{Column as C, Entity as Map};
    use sea_orm::{Condition, ExprTrait, QueryTrait};

    let valid = tone::Entity::find()
        .select_only()
        .column(tone::Column::FileId)
        .join(JoinType::InnerJoin, tone::Relation::MediaFiles.def())
        .filter(Expr::col((tone::Entity, tone::Column::FileId)).equals((Map, C::FileId)))
        .filter(
            Expr::col((media_files::Entity, media_files::Column::SourceUuid))
                .equals((Map, C::TrackUuid)),
        )
        .filter(current_semantic_tone_condition())
        .into_query();
    Condition::any()
        .add(C::PipelineSha256.ne(&LOCAL_COSMOS_PIPELINE.pipeline_sha256))
        .add(Expr::exists(valid))
}

fn active_cosmos_query(
    pipeline: &ActiveCosmosPipeline,
) -> sea_orm::Select<media_semantic_map_coords::Entity> {
    use sea_orm::ExprTrait;

    // Hits index `idx_msmc_pipeline` (pipeline_sha256, projection_version, taxonomy_version).
    let query = media_semantic_map_coords::Entity::find()
        .filter(media_semantic_map_coords::Column::PipelineSha256.eq(&pipeline.pipeline_sha256))
        .filter(
            media_semantic_map_coords::Column::ProjectionVersion.eq(pipeline.projection_version),
        )
        .filter(media_semantic_map_coords::Column::TaxonomyVersion.eq(pipeline.taxonomy_version))
        .order_by_asc(media_semantic_map_coords::Column::FileId);
    if pipeline != &*LOCAL_COSMOS_PIPELINE {
        return query;
    }
    // The audio may have been replaced since analysis. Match source identity,
    // hash and size before treating an existing point as a sound prediction.
    query
        .join(
            JoinType::InnerJoin,
            media_semantic_map_coords::Relation::MediaFiles.def(),
        )
        .join(JoinType::InnerJoin, tone::Relation::MediaFiles.def().rev())
        .filter(
            Expr::col((media_files::Entity, media_files::Column::SourceUuid)).equals((
                media_semantic_map_coords::Entity,
                media_semantic_map_coords::Column::TrackUuid,
            )),
        )
        .filter(current_semantic_tone_condition())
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

struct MapTrack {
    file_id: i32,
    track_uuid: String,
    sector: Option<u8>,
    coords: [f32; 3],
    plays: u32,
}

// An unanalysed recording still has real listening metrics. Keep these nodes
// explicitly separate from classified sound worlds. Radius encodes frequency,
// height encodes average listening time, and a stable angle separates ties.
fn listening_position(file_id: i32, stats: TrackPlayAgg) -> [f32; 3] {
    let plays = stats.plays.max(1) as f64;
    let radius = 1.15 / (1. + 0.32 * plays.ln());
    let angle = file_id as f64 * 2.399_963_229_728_653; // golden angle
    let average = stats.listened_ms.max(0) as f64 / plays;
    [
        (radius * angle.cos()) as f32,
        ((average - 120_000.) / (average + 120_000.)) as f32,
        (radius * angle.sin()) as f32,
    ]
}

// Projection backfill can take a while and must never run inside a read
// transaction. Check the rollup snapshot after it, for both maps and journeys.
async fn begin_map_read(
    db: &DatabaseConnection,
    pipeline: &ActiveCosmosPipeline,
    range: Option<&DateRange>,
) -> Result<sea_orm::DatabaseTransaction> {
    if pipeline == &*LOCAL_COSMOS_PIPELINE {
        ensure_local_projections(db).await?;
    }
    begin_rollup_read(
        db,
        range.map(|r| r.start_date.as_str()),
        range.map(|r| r.end_date.as_str()),
    )
    .await
}

async fn map_tracks_on<C: ConnectionTrait>(
    db: &C,
    pipeline: &ActiveCosmosPipeline,
    lens_id: u8,
    mut track_plays: HashMap<String, TrackPlayAgg>,
    mut nearby: Option<&mut CosmosNearbyIndex>,
) -> Result<Vec<MapTrack>> {
    if let Some(index) = nearby.as_deref_mut() {
        index.capture_revision(db, pipeline).await?;
    }
    use media_semantic_map_coords::Column as C;
    // Collect the compact neighbor index in exactly the same scan as the
    // stars. Journey-only requests and non-local maps skip the trait BLOBs.
    type MapRow = (i32, String, String, Vec<u8>, Option<Vec<u8>>);
    let query = active_cosmos_query(pipeline)
        .select_only()
        .column(C::FileId)
        .column(C::TrackUuid)
        .column(C::SectorId)
        .column(C::CoordsBlob);
    let rows: Vec<MapRow> = if nearby.is_some() {
        query.column(C::SaeConceptsBlob)
    } else {
        query.expr(Expr::val(None::<Vec<u8>>))
    }
    .into_tuple()
    .all(db)
    .await?;
    if let Some(index) = nearby.as_deref_mut() {
        index.reserve(rows.len());
    }
    let mut tracks = Vec::with_capacity(rows.len().max(track_plays.len()));
    for (file_id, track_uuid, sector, blob, traits) in rows {
        if let (Some(index), Some(traits)) = (nearby.as_deref_mut(), traits) {
            index.push(file_id, &traits);
        }
        let plays = track_plays
            .remove(&track_uuid)
            .map_or(0, |a| a.plays.clamp(0, i64::from(u32::MAX)) as u32);
        tracks.push(MapTrack {
            file_id,
            track_uuid,
            sector: Some(sector_id_to_u8(&sector)),
            coords: select_lens_coords(&blob, lens_id),
            plays,
        });
    }
    if pipeline == &*LOCAL_COSMOS_PIPELINE && !track_plays.is_empty() {
        track_plays.retain(|_, stats| stats.plays > 0);
        let keys: Vec<&str> = track_plays.keys().map(String::as_str).collect();
        for chunk in keys.chunks(400) {
            let matches: Vec<(i32, String)> = media_files::Entity::find()
                .select_only()
                .column(media_files::Column::Id)
                .column(media_files::Column::SourceUuid)
                .filter(media_files::Column::SourceUuid.is_in(chunk.iter().copied()))
                .into_tuple()
                .all(db)
                .await?;
            for (file_id, track_uuid) in matches {
                let Some(&stats) = track_plays.get(&track_uuid) else {
                    continue;
                };
                tracks.push(MapTrack {
                    file_id,
                    track_uuid,
                    sector: None,
                    coords: listening_position(file_id, stats),
                    plays: stats.plays.clamp(0, i64::from(u32::MAX)) as u32,
                });
            }
        }
        tracks.sort_unstable_by_key(|track| track.file_id);
    }
    Ok(tracks)
}

/// Build the packed 20 B/track Cosmos initialization payload for the active pipeline and scope.
pub async fn query_cosmos_init(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    pipeline: &ActiveCosmosPipeline,
    lens_id: u8,
) -> Result<CosmosInitPayload> {
    load_map(db, scope, today_local_date, pipeline, lens_id, None).await
}

/// Build a full interactive map and its matching sound-trait snapshot. Only
/// the packed map crosses the UI bridge. Navigation can rank the same rows
/// without rescanning the audio-analysis and library tables on each tap.
pub async fn query_local_cosmos_map(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    lens_id: u8,
) -> Result<(CosmosInitPayload, CosmosNearbyIndex)> {
    let mut nearby = CosmosNearbyIndex::default();
    let map = load_map(
        db,
        scope,
        today_local_date,
        &LOCAL_COSMOS_PIPELINE,
        lens_id,
        Some(&mut nearby),
    )
    .await?;
    Ok((map, nearby))
}

async fn load_map(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    pipeline: &ActiveCosmosPipeline,
    lens_id: u8,
    nearby: Option<&mut CosmosNearbyIndex>,
) -> Result<CosmosInitPayload> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    let tx = begin_map_read(db, pipeline, resolved.current.as_ref()).await?;
    let plays = aggregate_track_plays_hybrid(&tx, resolved.current.as_ref()).await?;
    let tracks = map_tracks_on(&tx, pipeline, lens_id, plays, nearby).await?;
    tx.commit().await?;
    Ok(pack_tracks(tracks))
}

fn pack_tracks(tracks: Vec<MapTrack>) -> CosmosInitPayload {
    let mut nodes = Vec::with_capacity(tracks.len());
    let mut lit_tracks = 0;
    let mut max_plays = 0;
    let mut brightest_track_key = None;
    let mut brightest_file_id = None;
    for track in tracks {
        if track.plays > 0 {
            lit_tracks += 1;
            if track.plays > max_plays {
                max_plays = track.plays;
                brightest_track_key = Some(track.track_uuid);
                brightest_file_id = Some(track.file_id);
            }
        }
        nodes.push(CosmosSoaNode {
            file_id: track.file_id.max(0) as u32,
            sector_id: track.sector.unwrap_or(u8::MAX),
            coords: track.coords,
            // Bit 0 = played in scope; bit 1 = listening-only projection.
            flags: u8::from(track.plays > 0) | (u8::from(track.sector.is_none()) << 1),
            play_weight: u16::try_from(track.plays).unwrap_or(u16::MAX),
        });
    }
    CosmosInitPayload {
        packed_soa_20b: encode_cosmos_soa_20b(&nodes),
        total_tracks: nodes.len(),
        lit_tracks,
        brightest_track_key,
        brightest_file_id,
        max_plays,
    }
}

/// Fetch full Cosmos node metadata and decoded blobs for a single track.
pub async fn query_cosmos_node_detail(
    db: &DatabaseConnection,
    file_id: i32,
    pipeline: &ActiveCosmosPipeline,
) -> Result<Option<CosmosNodeDetail>> {
    let Some(row) = active_cosmos_query(pipeline)
        .filter(media_semantic_map_coords::Column::FileId.eq(file_id))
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
    let tx = begin_map_read(db, pipeline, resolved.current.as_ref()).await?;
    let mut plays: HashMap<String, TrackPlayAgg> = HashMap::new();
    let mut grouped_rows: Vec<(String, String, i64)> = Vec::new();
    let mut record_row = |label: String, key: String, count: i64, listened_ms: i64| {
        if count <= 0 {
            return;
        }
        let entry = plays.entry(key.clone()).or_insert(TrackPlayAgg {
            plays: 0,
            listened_ms: 0,
        });
        entry.plays += count;
        entry.listened_ms += listened_ms;
        grouped_rows.push((label, key, count));
    };

    if mode == CosmosJourneyMode::ByMonth {
        // Each boundary is a partial month. Group before collecting so a
        // repeated track counts as one candidate for the representative.
        let mut monthly = history_monthly_track_rollups::Entity::find()
            .select_only()
            .column(history_monthly_track_rollups::Column::YearMonth)
            .column(history_monthly_track_rollups::Column::TrackKey)
            .column(history_monthly_track_rollups::Column::Plays)
            .column(history_monthly_track_rollups::Column::ListenedMs);
        let mut include_monthly = true;
        if let Some(range) = resolved.current.as_ref() {
            let HybridRangeParts {
                interior,
                boundaries,
            } = split_hybrid_range(range)?;
            if let Some((start, end)) = interior {
                monthly = monthly
                    .filter(history_monthly_track_rollups::Column::YearMonth.gte(start))
                    .filter(history_monthly_track_rollups::Column::YearMonth.lte(end));
            } else {
                include_monthly = false;
            }
            for boundary in boundaries {
                let rows = aggregate_track_plays_hybrid(&tx, Some(&boundary)).await?;
                for (key, stats) in rows {
                    record_row(
                        boundary.start_date[..7].to_owned(),
                        key,
                        stats.plays,
                        stats.listened_ms,
                    );
                }
            }
        }
        if include_monthly {
            let rows: Vec<(String, String, i32, i64)> = monthly.into_tuple().all(&tx).await?;
            for (month, key, count, listened_ms) in rows {
                record_row(month, key, i64::from(count), listened_ms);
            }
        }
    } else {
        let label = if mode == CosmosJourneyMode::BySession {
            playback_history_events::Column::SessionId
        } else {
            playback_history_events::Column::LocalDate
        };
        let mut q = playback_history_events::Entity::find()
            .select_only()
            .column(label)
            .column(playback_history_events::Column::TrackKey)
            .expr_as(
                Func::count(Expr::col(playback_history_events::Column::Id)),
                "plays",
            )
            .expr_as(
                Func::sum(Expr::col(playback_history_events::Column::ListenedMs)),
                "listened_ms",
            )
            .group_by(label)
            .group_by(playback_history_events::Column::TrackKey);
        if let Some(cur) = resolved.current.as_ref() {
            q = q
                .filter(playback_history_events::Column::LocalDate.gte(&cur.start_date))
                .filter(playback_history_events::Column::LocalDate.lte(&cur.end_date));
        }
        let rows: Vec<(String, String, i64, i64)> = q.into_tuple().all(&tx).await?;
        for (label, key, count, listened_ms) in rows {
            record_row(label, key, count, listened_ms);
        }
    }

    let tracks: HashMap<_, _> = map_tracks_on(&tx, pipeline, lens_id, plays, None)
        .await?
        .into_iter()
        .filter(|track| track.plays > 0)
        .map(|track| {
            (
                track.track_uuid,
                (track.file_id, track.sector.is_some(), track.coords),
            )
        })
        .collect();
    tx.commit().await?;

    #[derive(Default)]
    struct Bucket {
        sum: [f64; 3],
        analyzed_plays: i64,
        plays: i64,
        analyzed_top_plays: i64,
        analyzed_file_id: i32,
        top_plays: i64,
        file_id: i32,
    }
    let mut buckets: BTreeMap<String, Bucket> = BTreeMap::new();
    for (label, key, count) in grouped_rows {
        let Some(&(id, analyzed, xyz)) = tracks.get(&key) else {
            continue;
        };
        if id <= 0 {
            continue;
        }
        let bucket = buckets.entry(label).or_default();
        bucket.plays += count;
        if count > bucket.top_plays || (count == bucket.top_plays && id < bucket.file_id) {
            bucket.top_plays = count;
            bucket.file_id = id;
        }
        if analyzed {
            for (axis, value) in bucket.sum.iter_mut().zip(xyz) {
                *axis += f64::from(value) * count as f64;
            }
            bucket.analyzed_plays += count;
            if count > bucket.analyzed_top_plays
                || (count == bucket.analyzed_top_plays && id < bucket.analyzed_file_id)
            {
                bucket.analyzed_top_plays = count;
                bucket.analyzed_file_id = id;
            }
        }
    }

    let points = buckets
        .into_iter()
        .map(|(label, bucket)| {
            if bucket.analyzed_plays > 0 {
                CosmosJourneyPoint {
                    label,
                    centroid: bucket
                        .sum
                        .map(|value| (value / bucket.analyzed_plays as f64) as f32),
                    plays: bucket.plays,
                    representative_file_id: bucket.analyzed_file_id,
                }
            } else {
                CosmosJourneyPoint {
                    label,
                    centroid: [f32::NAN, f32::NAN, f32::NAN],
                    plays: bucket.plays,
                    representative_file_id: bucket.file_id,
                }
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

#[derive(Debug, Clone)]
struct CosmosConceptMeta {
    file_id: i32,
    track_uuid: String,
    sector_id: String,
}

#[derive(Copy, Clone, Debug)]
struct CosmosHeapCandidate {
    score: f32,
    file_id: i32,
    idx: usize,
}

impl PartialEq for CosmosHeapCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.score.total_cmp(&other.score).is_eq() && self.file_id == other.file_id
    }
}

impl Eq for CosmosHeapCandidate {}

impl PartialOrd for CosmosHeapCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

// Reversed order so std::collections::BinaryHeap acts as a min-heap over the top-K
// highest scores (worst kept item at the root, ties broken by largest file_id evicted first).
impl Ord for CosmosHeapCandidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.file_id.cmp(&other.file_id))
    }
}

/// In-memory Cosmos index supporting interactive SAE concept steering,
/// backed by a cache-contiguous flat `[n * dim]` `f32` buffer for SIMD dot scans.
#[derive(Debug, Clone, Default)]
pub struct CosmosMemoryIndex {
    meta: Vec<CosmosConceptMeta>,
    vectors: Vec<f32>,
    dim: usize,
}

impl CosmosMemoryIndex {
    /// Lightweight fingerprint `(row_count, max_file_id, max_updated_at, revision)` for
    /// cache validation. Uses `idx_msmc_pipeline` without decoding BLOBs and invalidates on
    /// inserts, deletes, in-place coordinate/concept/sector upserts, and DB reopens.
    pub async fn pipeline_fingerprint(
        db: &DatabaseConnection,
        pipeline: &ActiveCosmosPipeline,
    ) -> Result<(u64, Option<i32>, Option<String>, u64)> {
        use media_semantic_map_coords::{Column as C, Entity as Map};

        if pipeline == &*LOCAL_COSMOS_PIPELINE {
            ensure_local_projections(db).await?;
        }
        let epoch = cosmos_revision(db).await?;
        let row: Option<(i64, Option<i32>, Option<String>)> = active_cosmos_query(pipeline)
            .select_only()
            .expr_as(Func::count(Expr::col((Map, C::FileId))), "cnt")
            .expr_as(Func::max(Expr::col((Map, C::FileId))), "max_fid")
            .expr_as(Func::max(Expr::col((Map, C::UpdatedAt))), "max_updated_at")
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

        for (file_id, track_uuid, sector_id, sae_concepts_blob) in rows {
            let Ok(concepts) = decode_sae_concepts_blob(&sae_concepts_blob) else {
                log::warn!(
                    "Skipping track file_id={file_id} with invalid sae_concepts_blob in CosmosMemoryIndex::load"
                );
                continue;
            };
            let normalized = l2_normalize(&concepts);
            entries.push(CosmosConceptEntry {
                file_id,
                track_uuid,
                sector_id,
                normalized_concepts: normalized,
            });
        }

        Ok(Self::from_entries(entries))
    }

    /// Construct a flat contiguous steering index from normalized concept entries.
    pub fn from_entries(entries: Vec<CosmosConceptEntry>) -> Self {
        let dim = entries
            .iter()
            .map(|e| e.normalized_concepts.len())
            .max()
            .unwrap_or(0);
        let mut meta = Vec::with_capacity(entries.len());
        let mut vectors = Vec::with_capacity(entries.len().saturating_mul(dim));
        for entry in entries {
            meta.push(CosmosConceptMeta {
                file_id: entry.file_id,
                track_uuid: entry.track_uuid,
                sector_id: entry.sector_id,
            });
            let start = vectors.len();
            vectors.resize(start + dim, 0.0);
            for (dst, &val) in vectors[start..start + dim]
                .iter_mut()
                .zip(entry.normalized_concepts.iter())
            {
                *dst = if val.is_finite() { val } else { 0.0 };
            }
        }
        Self { meta, vectors, dim }
    }

    pub fn len(&self) -> usize {
        self.meta.len()
    }

    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
    }

    /// Re-rank indexed tracks using `+1 / 0 / -1` concept weights via cosine similarity.
    pub fn steer(&self, weights: &[(usize, i8)], limit: usize) -> Vec<CosmosSteerResult> {
        if self.meta.is_empty() || self.dim == 0 || limit == 0 {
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

        let kernels = semantic_tone::global_kernels();
        let cap = limit.min(self.meta.len());
        let mut heap = std::collections::BinaryHeap::with_capacity(cap);
        for (idx, meta) in self.meta.iter().enumerate() {
            let row = &self.vectors[idx * self.dim..(idx + 1) * self.dim];
            let raw_score = kernels.dot_f32(row, &q_norm);
            let score = if raw_score.is_finite() {
                raw_score
            } else {
                0.0
            };
            let cand = CosmosHeapCandidate {
                score,
                file_id: meta.file_id,
                idx,
            };
            if heap.len() < cap {
                heap.push(cand);
            } else if let Some(mut top) = heap.peek_mut()
                && cand < *top
            {
                *top = cand;
            }
        }

        let mut ranked = heap.into_vec();
        ranked.sort_unstable_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.file_id.cmp(&b.file_id))
        });

        ranked
            .into_iter()
            .map(|cand| {
                let meta = &self.meta[cand.idx];
                CosmosSteerResult {
                    file_id: meta.file_id,
                    track_uuid: meta.track_uuid.clone(),
                    sector_id: meta.sector_id.clone(),
                    score: cand.score,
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

    #[test]
    fn cosmos_flat_index_steer_matches_naive_dot_and_handles_limit_edges() {
        let entries = vec![
            CosmosConceptEntry {
                file_id: 20,
                track_uuid: "u20".into(),
                sector_id: "electronic".into(),
                normalized_concepts: vec![0.6, 0.8],
            },
            CosmosConceptEntry {
                file_id: 5,
                track_uuid: "u5".into(),
                sector_id: "ambient".into(),
                normalized_concepts: vec![0.6, 0.8, 0.0, 0.0],
            },
            CosmosConceptEntry {
                file_id: 12,
                track_uuid: "u12".into(),
                sector_id: "rock".into(),
                normalized_concepts: vec![0.0, 0.0, 1.0, 0.0],
            },
            CosmosConceptEntry {
                file_id: 8,
                track_uuid: "u8".into(),
                sector_id: "jazz".into(),
                normalized_concepts: vec![-0.8, 0.6, 0.0, 0.0],
            },
        ];
        let idx = CosmosMemoryIndex::from_entries(entries);
        assert_eq!(idx.dim, 4);
        assert_eq!(idx.vectors.len(), 16);

        // limit == 0 returns empty without underflow.
        assert!(idx.steer(&[(0, 1), (1, 1)], 0).is_empty());

        // Tie between file_id=5 and file_id=20 breaks strictly by ascending file_id.
        let top1 = idx.steer(&[(0, 1), (1, 1)], 1);
        assert_eq!(top1.len(), 1);
        assert_eq!(top1[0].file_id, 5);

        let top2 = idx.steer(&[(0, 1), (1, 1)], 2);
        assert_eq!(
            top2.iter().map(|r| r.file_id).collect::<Vec<_>>(),
            vec![5, 20]
        );

        let all = idx.steer(&[(0, 1), (1, 1)], 10);
        assert_eq!(
            all.iter().map(|r| r.file_id).collect::<Vec<_>>(),
            vec![5, 20, 12, 8]
        );
    }
}
