//! A read-only sample for the History panorama. Full projection and interaction
//! indexes belong to the Cosmos page, even when that pane is visible on entry.

use std::collections::HashMap;

use anyhow::Result;
use chrono::NaiveDate;
use sea_orm::{
    ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect,
    TransactionTrait,
};
use tokio::sync::Mutex;

use super::{
    ComparableRange, CosmosInitPayload, CosmosNearbyIndex, LOCAL_COSMOS_PIPELINE, MapTrack,
    PeriodScope, TrackPlayAgg, active_cosmos_query, aggregate_track_plays_hybrid, cosmos_revision,
    drain_dirty_dates_for_range, listening_position, media_files, media_semantic_map_coords as map,
    pack_tracks, projection, sector_id_to_u8, select_lens_coords, tone,
};

const MAX_POINTS: usize = 1000;

/// Per-open-library fallback for a preview before the first interactive map.
/// Keep only file IDs (four bytes per track), never period-specific activity.
#[derive(Default)]
pub struct CosmosPreviewCache {
    mapped: Mutex<Option<(u64, Vec<i32>)>>,
}

impl CosmosPreviewCache {
    async fn ids(
        &self,
        tx: &DatabaseTransaction,
        snapshot: Option<&CosmosNearbyIndex>,
    ) -> Result<Vec<i32>> {
        let revision = cosmos_revision(tx).await?;
        if let Some(ids) = snapshot.and_then(|index| index.local_ids(revision)) {
            return Ok(ids);
        }
        // Coalesce concurrent first previews. The query uses this transaction's
        // own connection, and the ranking index has an independent lock.
        let mut slot = self.mapped.lock().await;
        if let Some((version, ids)) = slot.as_ref()
            && *version == revision
        {
            return Ok(ids.clone());
        }
        let ids = mapped_ids(tx).await?;
        if slot.as_ref().is_none_or(|(version, _)| *version < revision) {
            *slot = Some((revision, ids.clone()));
        }
        Ok(ids)
    }
}

async fn mapped_ids(tx: &DatabaseTransaction) -> Result<Vec<i32>> {
    Ok(active_cosmos_query(&LOCAL_COSMOS_PIPELINE)
        .select_only()
        .column(map::Column::FileId)
        .into_tuple()
        .all(tx)
        .await?)
}

/// The overview shows at most 20 KB of stars. Counts refer to the full map,
/// including valid legacy predictions not yet projected. The most played
/// track is always included, even for a very large listening history.
pub async fn query_cosmos_preview(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today: NaiveDate,
) -> Result<CosmosInitPayload> {
    query_cosmos_preview_cached(db, scope, today, &CosmosPreviewCache::default(), None).await
}

/// Reuse an interactive map from the same library when its rows are still
/// current. A cold preview never needs to build or wait for a ranking index.
pub async fn query_cosmos_preview_cached(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today: NaiveDate,
    cache: &CosmosPreviewCache,
    snapshot: Option<&CosmosNearbyIndex>,
) -> Result<CosmosInitPayload> {
    let range = ComparableRange::resolve(scope, today)?.current;
    drain_dirty_dates_for_range(
        db,
        range.as_ref().map(|r| r.start_date.as_str()),
        range.as_ref().map(|r| r.end_date.as_str()),
    )
    .await?;
    let stats = aggregate_track_plays_hybrid(db, range.as_ref()).await?;
    let keys: Vec<_> = stats.keys().map(String::as_str).collect();
    let mut played = HashMap::with_capacity(keys.len());
    // Keep the list of ids and their sampled positions in one read snapshot.
    let tx = db.begin().await?;
    for chunk in keys.chunks(400) {
        let files: Vec<(i32, String)> = media_files::Entity::find()
            .select_only()
            .column(media_files::Column::Id)
            .column(media_files::Column::SourceUuid)
            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().copied()))
            .into_tuple()
            .all(&tx)
            .await?;
        for (id, uuid) in files {
            if let Some(&counts) = stats.get(&uuid)
                && counts.plays > 0
            {
                played.insert(id, (uuid, counts));
            }
        }
    }
    let coverage = projection::coverage(&tx).await?;
    let complete = matches!(coverage, projection::Coverage::Complete);
    let obsolete = match &coverage {
        projection::Coverage::Obsolete(digest) => Some(digest.as_str()),
        _ => None,
    };
    let mut unplayed = if complete {
        cache.ids(&tx, snapshot).await?
    } else {
        mapped_ids(&tx).await?
    };
    let legacy = if complete {
        Vec::new()
    } else {
        projection::projectable_ids(&tx, projection::missing_predictions(obsolete)).await?
    };
    let pending = !legacy.is_empty();
    unplayed.extend(legacy);
    unplayed.retain(|id| !played.contains_key(id));
    let total = unplayed.len() + played.len();
    let lit = played.len();
    let ids = sample_ids(&played, unplayed);
    let mut positions = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(400) {
        let rows: Vec<(i32, String, Vec<u8>)> = active_cosmos_query(&LOCAL_COSMOS_PIPELINE)
            .select_only()
            .column(map::Column::FileId)
            .column(map::Column::SectorId)
            .column(map::Column::CoordsBlob)
            .filter(map::Column::FileId.is_in(chunk.iter().copied()))
            .into_tuple()
            .all(&tx)
            .await?;
        for (id, sector, bytes) in rows {
            positions.insert(
                id,
                (sector_id_to_u8(&sector), select_lens_coords(&bytes, 0)),
            );
        }
        if pending {
            // Compute only visible legacy points, without writing them or
            // decoding audio or embeddings.
            let missing = projection::missing_predictions(obsolete)
                .filter(tone::Column::FileId.is_in(chunk.iter().copied()));
            let points = projection::read_points(&tx, missing).await?;
            for point in points {
                positions.insert(
                    point.file_id,
                    (sector_id_to_u8(&point.sector_id), point.coords[0].1),
                );
            }
        }
    }
    tx.commit().await?;
    let mut tracks = Vec::with_capacity(ids.len());
    for file_id in ids {
        let entry = played.remove(&file_id);
        let (sector, coords) = match positions.remove(&file_id) {
            Some((sector, coords)) => (Some(sector), coords),
            None => {
                let Some((_, counts)) = &entry else { continue };
                (None, listening_position(file_id, *counts))
            }
        };
        let (track_uuid, plays) = entry
            .map(|(uuid, counts)| (uuid, counts.plays.clamp(0, i64::from(u32::MAX)) as u32))
            .unwrap_or_default();
        tracks.push(MapTrack {
            file_id,
            track_uuid,
            sector,
            coords,
            plays,
        });
    }
    let mut result = pack_tracks(tracks);
    result.total_tracks = total;
    result.lit_tracks = lit;
    Ok(result)
}

// Preserve both played and unplayed populations, reassigning the unused
// quota of a small population. Stable ordering prevents flicker on refresh.
fn sample_ids(played: &HashMap<i32, (String, TrackPlayAgg)>, mut unplayed: Vec<i32>) -> Vec<i32> {
    let mut lit: Vec<i32> = played.keys().copied().collect();
    lit.sort_by_cached_key(|id| (std::cmp::Reverse(played[id].1.plays), *id));
    unplayed.sort_unstable();
    let keep = lit
        .len()
        .min((MAX_POINTS / 2).max(MAX_POINTS.saturating_sub(unplayed.len())));
    let mut sample = Vec::with_capacity(MAX_POINTS);
    for (ids, n) in [
        (&lit, keep),
        (&unplayed, unplayed.len().min(MAX_POINTS - keep)),
    ] {
        sample.extend((0..n).map(|i| ids[i * ids.len() / n]));
    }
    sample.sort_unstable();
    sample
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_limits_both_populations_and_preserves_the_brightest() {
        let played = (1..=10_000)
            .map(|id| {
                (
                    id,
                    (
                        String::new(),
                        TrackPlayAgg {
                            plays: i64::from(id),
                            listened_ms: 0,
                        },
                    ),
                )
            })
            .collect();
        let ids = sample_ids(&played, (10_001..=30_000).collect());
        assert_eq!(ids.len(), MAX_POINTS);
        assert_eq!(
            ids.iter().filter(|&&id| id <= 10_000).count(),
            MAX_POINTS / 2
        );
        assert!(ids.contains(&10_000));
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(sample_ids(&played, Vec::new()).len(), MAX_POINTS);
        assert_eq!(sample_ids(&HashMap::new(), vec![8, 2]), [2, 8]);
    }
}
