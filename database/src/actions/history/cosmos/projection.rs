//! Rune's deterministic on-device projection of persisted Semantic Tone heads.
//!
//! This pipeline uses only the scores also available to mixes and stations. It
//! needs neither a second audio decode nor a CLAP/SAE model. Its concept vector
//! is versioned separately, so a different projector's weights never mix in.
use std::{collections::HashMap, f32::consts::TAU, sync::LazyLock};

use anyhow::Result;
use futures::TryStreamExt;
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, EntityTrait, ExprTrait, JoinType,
    QueryFilter, QueryOrder, QuerySelect, QueryTrait, RelationTrait, Select, StreamTrait,
    sea_query::{Expr, OnConflict, SelectStatement, UnionType},
};

use super::{ActiveCosmosPipeline, UpsertCosmosCoordsInput, cosmos_revision, write_coordinates};
use crate::actions::history::compute_pipeline_sha256;
use crate::actions::history::queries::HybridRangeParts;
use crate::actions::history::rollup::begin_immediate;
use crate::actions::semantic_tone::current_semantic_tone_condition;
use crate::entities::{
    history_monthly_track_rollups as monthly, history_rollup_meta as meta,
    media_analysis_semantic_tone as tone, media_files, media_semantic_map_coords as map,
    playback_history_events as events,
};
use tokio::sync::Mutex;

/// Projection shared by the analyzer, History charts and Cosmos requests.
pub static LOCAL_COSMOS_PIPELINE: LazyLock<ActiveCosmosPipeline> =
    LazyLock::new(|| ActiveCosmosPipeline {
        pipeline_sha256: compute_pipeline_sha256(
            &format!("semantic-tone-{}", semantic_tone::CURRENT_ANALYSIS_VERSION),
            "rune-tone-lenses-v1",
            "",
            "rune-traits-8-v1",
            "rune-worlds-6-v1",
        ),
        projection_version: 1,
        taxonomy_version: 1,
    });

type Scores = HashMap<String, f64>;

fn score(scores: &Scores, term: &str) -> f32 {
    scores
        .get(term)
        .filter(|value| value.is_finite())
        .copied()
        .unwrap_or_default()
        .clamp(0., 1.) as f32
}

/// Write only after the analysis transaction has accepted the source hash,
/// size and version.
pub(crate) async fn project_tone(
    db: &impl ConnectionTrait,
    file_id: i32,
    track_uuid: &str,
    tones: &Scores,
    channels: &Scores,
    tags: &Scores,
) -> Result<()> {
    let Some(point) = project(file_id, track_uuid, tones, channels, tags) else {
        map::Entity::delete_many()
            .filter(map::Column::FileId.eq(file_id))
            .filter(map::Column::PipelineSha256.eq(&LOCAL_COSMOS_PIPELINE.pipeline_sha256))
            .exec(db)
            .await?;
        return Ok(());
    };
    // Analysis can precede the first History visit. Record ownership inside
    // the analysis write transaction even if the map has never been opened.
    prepare_generation(db).await?;
    write_coordinates(
        db,
        vec![point],
        Some(&LOCAL_COSMOS_PIPELINE.pipeline_sha256),
    )
    .await?;
    Ok(())
}

fn project(
    file_id: i32,
    track_uuid: &str,
    tones: &Scores,
    channels: &Scores,
    tags: &Scores,
) -> Option<UpsertCosmosCoordsInput> {
    if tones.is_empty() || track_uuid.is_empty() {
        return None;
    }
    let tag = |name| score(tags, name);
    let station = |name| score(channels, name);
    let energy = score(tones, "energy");
    let valence = score(tones, "valence");
    let arousal = score(tones, "arousal");
    let dance = score(tones, "danceability");
    let instrumental = score(tones, "instrumentalness");
    let acoustic = score(tones, "acousticness").max(tag("mood:acoustic"));
    let ambient = tag("genre:ambient").max(tag("mood:atmospheric"));
    let piano = tag("instrument:piano");
    let synth = tag("instrument:synthesizer");
    let strings = tag("instrument:strings").max(tag("instrument:violin"));
    let melancholic = tag("mood:melancholic").max(tag("mood:sad"));
    let electronic = tag("genre:electronic").max(synth);
    let worlds = [
        ("acoustic", acoustic),
        ("electronic", electronic),
        ("ambient", ambient.max(instrumental * (1. - energy))),
        ("energetic", station("energetic").max(energy * arousal)),
        (
            "melancholic",
            melancholic.max((1. - valence) * (1. - arousal)),
        ),
        ("eclectic", tag("genre:experimental").max(0.35)),
    ];
    let (world, &(slug, confidence)) = worlds
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
        .expect("six sound worlds");
    // A world anchors each semantic cluster. The tone differences preserve
    // variation inside the cluster. The other three lenses are continuous.
    let angle = TAU * world as f32 / worlds.len() as f32;
    let radial = 0.35 + 0.35 * confidence;
    let semantic = [
        angle.cos() * radial + (valence - 0.5) * 0.55,
        (energy + dance - 1.) * 0.6,
        angle.sin() * radial + (instrumental - 0.5) * 0.55,
    ];
    let instruments = [
        0.7 * (synth - piano) + 0.3 * (1. - 2. * acoustic),
        0.7 * (strings - tag("instrument:guitar")) + 0.3 * (2. * instrumental - 1.),
        0.6 * (tag("instrument:drums") - tag("instrument:vocals")) + 0.4 * (2. * dance - 1.),
    ];
    let mood = [2. * valence - 1., 2. * arousal - 1., 2. * energy - 1.];
    let time = [
        station("morning") - station("evening"),
        station("daytime") - station("night"),
        station("midnight") - station("daytime") + (arousal - 0.5) * 0.35,
    ];
    Some(UpsertCosmosCoordsInput {
        file_id,
        track_uuid: track_uuid.to_owned(),
        pipeline: LOCAL_COSMOS_PIPELINE.clone(),
        sector_id: slug.to_owned(),
        sector_confidence: confidence.into(),
        coords: vec![(0, semantic), (1, instruments), (2, mood), (3, time)],
        // Same order as CosmosTrait in the client. No synthetic atoms or edges.
        sae_concepts: vec![
            ambient,
            piano,
            synth,
            strings,
            melancholic,
            tag("genre:lo_fi"),
            acoustic,
            tag("mood:epic"),
        ],
        sae_top_atoms: Vec::new(),
        neighbors: Vec::new(),
    })
}

const PROJECTION_KEY: &str = "cosmos_projection";
const PARTIAL: &str = "partial:";
const BATCH: usize = 64;
static PROJECTION_LOCK: Mutex<()> = Mutex::const_new(());

// A bare digest (including the original complete-library marker) means that
// all older predictions have been considered. A partial marker only records
// ownership, so a later visit or a cancelled upgrade can fill the remaining
// holes without mistaking a local generation for an imported projection.
pub(super) enum Coverage {
    Missing,
    Partial,
    Complete,
    Obsolete(String),
}

pub(super) async fn coverage(db: &impl ConnectionTrait) -> Result<Coverage> {
    let Some(row) = meta::Entity::find_by_id(PROJECTION_KEY.to_owned())
        .one(db)
        .await?
    else {
        return Ok(Coverage::Missing);
    };
    let previous = row.value.strip_prefix(PARTIAL).unwrap_or(&row.value);
    Ok(if previous != LOCAL_COSMOS_PIPELINE.pipeline_sha256 {
        Coverage::Obsolete(previous.to_owned())
    } else if previous == row.value {
        Coverage::Complete
    } else {
        Coverage::Partial
    })
}

pub(super) async fn is_complete(db: &impl ConnectionTrait) -> Result<bool> {
    Ok(matches!(coverage(db).await?, Coverage::Complete))
}

async fn set_marker(tx: &impl ConnectionTrait, marker: String) -> Result<()> {
    meta::Entity::insert(meta::ActiveModel {
        key: Set(PROJECTION_KEY.to_owned()),
        value: Set(marker),
    })
    .on_conflict(
        OnConflict::column(meta::Column::Key)
            .update_column(meta::Column::Value)
            .to_owned(),
    )
    .exec_without_returning(tx)
    .await?;
    Ok(())
}

// Caller holds the SQLite write transaction. Delete only the old local
// digest, including points whose input is now obsolete or absent. Otherwise
// those points would look like imports and block future analysis indefinitely.
async fn prepare_generation(tx: &impl ConnectionTrait) -> Result<bool> {
    match coverage(tx).await? {
        Coverage::Complete => return Ok(true),
        Coverage::Partial => return Ok(false),
        Coverage::Missing => {}
        Coverage::Obsolete(digest) => {
            map::Entity::delete_many()
                .filter(map::Column::PipelineSha256.eq(digest))
                .exec(tx)
                .await?;
        }
    }
    let digest = &LOCAL_COSMOS_PIPELINE.pipeline_sha256;
    set_marker(tx, format!("{PARTIAL}{digest}")).await?;
    Ok(false)
}

// Keep the validity and ownership tests identical for the candidate query
// and the recheck under the write lock. Never read the embedding blobs.
pub(super) fn missing_predictions(obsolete: Option<&str>) -> Select<tone::Entity> {
    let mut missing = Condition::any().add(map::Column::FileId.is_null()).add(
        Condition::all()
            .add(map::Column::PipelineSha256.eq(&LOCAL_COSMOS_PIPELINE.pipeline_sha256))
            .add(
                Expr::col((map::Entity, map::Column::TrackUuid)).ne(Expr::col((
                    media_files::Entity,
                    media_files::Column::SourceUuid,
                ))),
            ),
    );
    if let Some(digest) = obsolete {
        missing = missing.add(map::Column::PipelineSha256.eq(digest));
    }
    tone::Entity::find()
        .join(JoinType::InnerJoin, tone::Relation::MediaFiles.def())
        .join(JoinType::LeftJoin, map::Relation::MediaFiles.def().rev())
        .filter(current_semantic_tone_condition())
        .filter(media_files::Column::SourceUuid.ne(""))
        .filter(missing)
}

// An invalid or empty tone head has no position. Check before taking the
// writer, and use the same rule for the read-only preview's population.
// Stream only the small tone head and retain just IDs, never embeddings.
pub(super) async fn projectable_ids(
    db: &(impl ConnectionTrait + StreamTrait),
    query: Select<tone::Entity>,
) -> Result<Vec<i32>> {
    let mut rows = query
        .select_only()
        .column(tone::Column::FileId)
        .column(tone::Column::TonesJson)
        .into_tuple::<(i32, String)>()
        .stream(db)
        .await?;
    let mut ids = Vec::new();
    while let Some((id, json)) = rows.try_next().await? {
        if serde_json::from_str::<Scores>(&json).is_ok_and(|tones| !tones.is_empty()) {
            ids.push(id);
        }
    }
    Ok(ids)
}

pub(super) async fn read_points(
    tx: &impl ConnectionTrait,
    query: Select<tone::Entity>,
) -> Result<Vec<UpsertCosmosCoordsInput>> {
    let rows: Vec<(i32, String, String, String, String)> = query
        .select_only()
        .column(tone::Column::FileId)
        .column_as(media_files::Column::SourceUuid, "track_uuid")
        .column(tone::Column::TonesJson)
        .column(tone::Column::ChannelsJson)
        .column(tone::Column::TagsJson)
        .into_tuple()
        .all(tx)
        .await?;
    let mut points = Vec::with_capacity(rows.len());
    for (file_id, uuid, tones, channels, tags) in rows {
        let Ok(tones) = serde_json::from_str(&tones) else {
            continue;
        };
        let channels = serde_json::from_str(&channels).unwrap_or_default();
        let tags = serde_json::from_str(&tags).unwrap_or_default();
        if let Some(point) = project(file_id, &uuid, &tones, &channels, &tags) {
            points.push(point);
        }
    }
    Ok(points)
}

// SQLite resolves this IN subquery through the catalog's source UUID index.
// UNION ALL avoids a separate de-duplication pass: IN already has set semantics.
fn played_keys(period: Option<&HybridRangeParts>) -> SelectStatement {
    let months = monthly::Entity::find()
        .select_only()
        .column(monthly::Column::TrackKey);
    let Some(period) = period else {
        return months.into_query();
    };
    let mut keys = period.interior.as_ref().map(|(start, end)| {
        months
            .filter(monthly::Column::YearMonth.between(start, end))
            .into_query()
    });
    for days in &period.boundaries {
        let daily = events::Entity::find()
            .select_only()
            .column(events::Column::TrackKey)
            .filter(events::Column::LocalDate.between(&days.start_date, &days.end_date))
            .into_query();
        if let Some(keys) = &mut keys {
            keys.union(UnionType::All, daily);
        } else {
            keys = Some(daily);
        }
    }
    keys.expect("a non-empty period has full months or boundary days")
}

/// Only played tracks can contribute to a sound world. Discover missing IDs
/// without a write lock. An empty or already covered period stays read-only.
pub(in crate::actions::history) async fn ensure_played_projections(
    db: &DatabaseConnection,
    period: Option<&HybridRangeParts>,
) -> Result<()> {
    let files = media_files::Entity::find()
        .select_only()
        .column(media_files::Column::Id)
        .filter(media_files::Column::SourceUuid.in_subquery(played_keys(period)))
        .into_query();
    ensure_projections(db, Some(files)).await
}

/// Only the interactive map needs every prediction. A cancelled request
/// leaves a partial marker and skips committed rows on retry.
pub(super) async fn ensure_local_projections(db: &DatabaseConnection) -> Result<()> {
    ensure_projections(db, None).await
}

async fn ensure_projections(db: &DatabaseConnection, files: Option<SelectStatement>) -> Result<()> {
    match coverage(db).await? {
        Coverage::Complete => return Ok(()),
        Coverage::Obsolete(_) => {
            let _guard = PROJECTION_LOCK.lock().await;
            let tx = begin_immediate(db).await?;
            let complete = prepare_generation(&tx).await?;
            tx.commit().await?;
            if complete {
                return Ok(());
            }
        }
        Coverage::Missing | Coverage::Partial => {}
    }

    // Collect only IDs once (400 KB for 100k tracks). Seeking with LIMIT and
    // ORDER BY on each batch can make SQLite rescan and sort the entire
    // analysis-version index for every 64 tracks. IN probes the unique
    // (file_id, analysis_version) index and rechecks validity under the lock.
    let mut expected_revision = if files.is_none() {
        Some(cosmos_revision(db).await?)
    } else {
        None
    };
    let mut query = missing_predictions(None);
    if let Some(files) = files {
        query = query.filter(tone::Column::FileId.in_subquery(files));
    } else {
        query = query.order_by_asc(tone::Column::FileId);
    }
    let ids = projectable_ids(db, query).await?;
    let digest = &LOCAL_COSMOS_PIPELINE.pipeline_sha256;
    for batch in ids.chunks(BATCH) {
        // Release the writer between batches so short History requests and
        // new analysis results can make progress during the initial backfill.
        let _guard = PROJECTION_LOCK.lock().await;
        let tx = begin_immediate(db).await?;
        if prepare_generation(&tx).await? {
            tx.commit().await?;
            return Ok(());
        }
        let query =
            missing_predictions(None).filter(tone::Column::FileId.is_in(batch.iter().copied()));
        let points = read_points(&tx, query).await?;
        let written = write_coordinates(&tx, points, Some(digest)).await?;
        tx.commit().await?;
        if let Some(revision) = &mut expected_revision {
            *revision += written;
        }
    }
    if let Some(expected) = expected_revision {
        let _guard = PROJECTION_LOCK.lock().await;
        let tx = begin_immediate(db).await?;
        // Each committed point advances the revision once. If another writer
        // changed membership during discovery, it may have invalidated an ID
        // outside our batch. Leave coverage partial for a fresh pass.
        if !prepare_generation(&tx).await? && cosmos_revision(&tx).await? == expected {
            set_marker(&tx, digest.clone()).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}
