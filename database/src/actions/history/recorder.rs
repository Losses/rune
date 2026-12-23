//! Playback history event recording, classification, session tracking, and deletion.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use chrono::{DateTime, FixedOffset, Timelike, Utc};
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, SqliteTransactionMode,
    TransactionOptions, TransactionTrait,
};
use uuid::Uuid;

use crate::actions::history::types::{
    MediaSourceKind, PlayOutcome, PlaybackOrigin, RecordingPolicy, format_ymd, parse_ymd,
};
use crate::entities::{
    history_dirty_dates, history_rollup_meta, history_sessions, media_file_stats, media_files,
    playback_history_events,
};
use crate::sync::SeaOrmSyncStore;
use crate::sync::model::{
    Collection, ObjectKey, PendingAuthor, author_source_on, author_sources_on,
};

const SESSION_GAP_SECONDS: i64 = 1800;
const SNAP_MAX_BYTES: usize = 256;

/// Input payload for recording a playback history event.
#[derive(Debug, Clone)]
pub struct RecordPlayInput {
    pub event_uuid: Option<Uuid>,
    pub media_source_kind: MediaSourceKind,
    pub track_key: String,
    pub content_hash: Option<String>,
    pub device_id: Uuid,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub local_tz_offset_min: i32,
    pub listened_ms: i64,
    pub track_duration_ms: i64,
    pub ended_naturally: bool,
    pub origin: PlaybackOrigin,
    pub snap_title: String,
    pub snap_artist: String,
    pub snap_album: String,
    pub ext_json: Option<String>,
    pub policy: RecordingPolicy,
}

/// Classify a playback event into `PlayedThrough`, `Skipped`, `Partial`, or drop (`None`).
///
/// Rules:
/// - Drop non-completed plays `< 5_000 ms` when `track_duration_ms == 0` or `>= 10_000`.
/// - `PlayedThrough`: natural EOF and (`duration > 0 && ratio >= 0.75` or `listened_ms >= 240_000`).
/// - `Skipped`: not natural EOF and (`duration > 0 && ratio < 0.40` or `listened_ms < 30_000`).
/// - Otherwise `Partial`.
pub fn classify_outcome(
    ended_naturally: bool,
    listened_ms: i64,
    track_duration_ms: i64,
) -> Option<PlayOutcome> {
    let listened = listened_ms.max(0);
    let duration = track_duration_ms.max(0);
    if !ended_naturally && listened < 5_000 && (duration == 0 || duration >= 10_000) {
        return None;
    }
    let ratio = if duration > 0 {
        listened as f64 / duration as f64
    } else {
        0.0
    };
    if ended_naturally && ((duration > 0 && ratio >= 0.75) || listened >= 240_000) {
        Some(PlayOutcome::PlayedThrough)
    } else if !ended_naturally && ((duration > 0 && ratio < 0.40) || listened < 30_000) {
        Some(PlayOutcome::Skipped)
    } else {
        Some(PlayOutcome::Partial)
    }
}

/// Generate an RFC 9562 UUIDv7 using `timestamp_ms` and random entropy.
pub fn new_uuid_v7(timestamp_ms: i64) -> Uuid {
    let ms = timestamp_ms.max(0) as u64;
    let mut bytes = *Uuid::new_v4().as_bytes();
    bytes[0] = ((ms >> 40) & 0xFF) as u8;
    bytes[1] = ((ms >> 32) & 0xFF) as u8;
    bytes[2] = ((ms >> 24) & 0xFF) as u8;
    bytes[3] = ((ms >> 16) & 0xFF) as u8;
    bytes[4] = ((ms >> 8) & 0xFF) as u8;
    bytes[5] = (ms & 0xFF) as u8;
    bytes[6] = (bytes[6] & 0x0F) | 0x70;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    Uuid::from_bytes(bytes)
}

/// Truncate a UTF-8 string so its byte length is at most `max_bytes` on a char boundary.
pub fn truncate_utf8_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

fn session_id_meta_key(device_id: Uuid) -> String {
    format!("last_session_id:{device_id}")
}

fn session_ended_meta_key(device_id: Uuid) -> String {
    format!("last_event_ended_at:{device_id}")
}

async fn get_meta_pair<C: ConnectionTrait>(
    db: &C,
    key_a: &str,
    key_b: &str,
) -> Result<(Option<String>, Option<String>)> {
    let rows: Vec<(String, String)> = history_rollup_meta::Entity::find()
        .select_only()
        .column(history_rollup_meta::Column::Key)
        .column(history_rollup_meta::Column::Value)
        .filter(history_rollup_meta::Column::Key.is_in([key_a.to_owned(), key_b.to_owned()]))
        .into_tuple()
        .all(db)
        .await?;
    let mut val_a = None;
    let mut val_b = None;
    for (k, v) in rows {
        if k == key_a {
            val_a = Some(v);
        } else if k == key_b {
            val_b = Some(v);
        }
    }
    Ok((val_a, val_b))
}

async fn set_meta_batch<C: ConnectionTrait>(db: &C, entries: Vec<(String, String)>) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let models = entries
        .into_iter()
        .map(|(key, value)| history_rollup_meta::ActiveModel {
            key: Set(key),
            value: Set(value),
        });
    history_rollup_meta::Entity::insert_many(models)
        .on_conflict(
            OnConflict::column(history_rollup_meta::Column::Key)
                .update_column(history_rollup_meta::Column::Value)
                .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
    Ok(())
}

const SQLITE_IN_CHUNK: usize = 400;

async fn begin_immediate(db: &DatabaseConnection) -> Result<DatabaseTransaction> {
    Ok(db
        .begin_with_options(TransactionOptions {
            sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
            ..TransactionOptions::default()
        })
        .await?)
}

async fn mark_dirty_dates_tx<C: ConnectionTrait>(db: &C, dates: &BTreeSet<String>) -> Result<()> {
    let date_list: Vec<String> = dates.iter().cloned().collect();
    for chunk in date_list.chunks(SQLITE_IN_CHUNK) {
        let models: Vec<history_dirty_dates::ActiveModel> = chunk
            .iter()
            .cloned()
            .map(|date| history_dirty_dates::ActiveModel {
                local_date: Set(date),
            })
            .collect();
        history_dirty_dates::Entity::insert_many(models)
            .on_conflict(
                OnConflict::column(history_dirty_dates::Column::LocalDate)
                    .do_nothing()
                    .to_owned(),
            )
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

async fn resolve_or_create_session<C: ConnectionTrait>(
    db: &C,
    device_id: Uuid,
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
) -> Result<String> {
    let sid_key = session_id_meta_key(device_id);
    let end_key = session_ended_meta_key(device_id);
    let (prev_sid, prev_end_raw) = get_meta_pair(db, &sid_key, &end_key).await?;

    let prev_end = prev_end_raw
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let reuse = match (prev_sid.as_deref(), prev_end) {
        (Some(sid), Some(last_end)) if !sid.is_empty() => {
            let gap = (started_at - last_end).num_seconds();
            (-SESSION_GAP_SECONDS..=SESSION_GAP_SECONDS).contains(&gap)
        }
        _ => false,
    };

    let session_id = if reuse {
        prev_sid.unwrap_or_else(|| new_uuid_v7(started_at.timestamp_millis()).to_string())
    } else {
        new_uuid_v7(started_at.timestamp_millis()).to_string()
    };

    let should_advance_end = prev_end.is_none_or(|last_end| ended_at >= last_end);
    let mut updates = Vec::with_capacity(2);
    updates.push((sid_key, session_id.clone()));
    if should_advance_end || !reuse {
        updates.push((end_key, ended_at.to_rfc3339()));
    }
    set_meta_batch(db, updates).await?;
    Ok(session_id)
}

async fn dual_write_local_stats(
    tx: &DatabaseTransaction,
    store: &SeaOrmSyncStore,
    source_uuid: String,
    device_id: Uuid,
    played_through: bool,
) -> Result<()> {
    use sea_orm::sea_query::ExprTrait;
    let Ok(track_uuid) = Uuid::parse_str(&source_uuid) else {
        return Ok(());
    };
    let device = device_id.to_string();
    let now = Utc::now().to_rfc3339();
    let stat_uuid = Uuid::new_v5(&track_uuid, device_id.as_bytes());

    let mut conflict = OnConflict::columns([
        media_file_stats::Column::TrackUuid,
        media_file_stats::Column::DeviceId,
    ]);
    conflict.value(
        media_file_stats::Column::UpdatedAt,
        Expr::value(now.clone()),
    );
    if played_through {
        conflict.value(
            media_file_stats::Column::PlayedThrough,
            Expr::col(media_file_stats::Column::PlayedThrough).add(1),
        );
    } else {
        conflict.value(
            media_file_stats::Column::Skipped,
            Expr::col(media_file_stats::Column::Skipped).add(1),
        );
    }

    media_file_stats::Entity::insert(media_file_stats::ActiveModel {
        track_uuid: Set(source_uuid),
        device_id: Set(device),
        source_uuid: Set(stat_uuid.to_string()),
        skipped: Set(i32::from(!played_through)),
        played_through: Set(i32::from(played_through)),
        updated_at: Set(now),
        ..Default::default()
    })
    .on_conflict(conflict.to_owned())
    .exec_without_returning(tx)
    .await?;

    let key = ObjectKey {
        collection: Collection::PlaybackStatistics,
        id: stat_uuid,
    };
    author_source_on(tx, store, key).await?;
    Ok(())
}

/// Record a playback history event atomically with sync authoring, dirty-date marking,
/// and optional `media_file_stats` dual-write for local tracks.
pub async fn record_playback_event(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    input: RecordPlayInput,
) -> Result<Option<playback_history_events::Model>> {
    if input.policy == RecordingPolicy::Incognito {
        return Ok(None);
    }
    let Some(outcome) = classify_outcome(
        input.ended_naturally,
        input.listened_ms,
        input.track_duration_ms,
    ) else {
        return Ok(None);
    };

    let tz_offset_min = input.local_tz_offset_min.clamp(-720, 840);
    let offset = FixedOffset::east_opt(tz_offset_min * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset"));
    let local_start = input.started_at.with_timezone(&offset);
    let local_date = format_ymd(local_start.date_naive());
    let local_hour = local_start.hour() as i32;
    let ended_at = input.ended_at.max(input.started_at);

    let event_uuid = input
        .event_uuid
        .unwrap_or_else(|| new_uuid_v7(input.started_at.timestamp_millis()));

    let tx = begin_immediate(db).await?;
    store.lock(&tx).await?;

    let session_id =
        resolve_or_create_session(&tx, input.device_id, input.started_at, ended_at).await?;

    let local_file: Option<(String, Option<String>)> =
        if input.media_source_kind == MediaSourceKind::Local {
            media_files::Entity::find()
                .select_only()
                .column(media_files::Column::SourceUuid)
                .column(media_files::Column::ContentHash)
                .filter(media_files::Column::SourceUuid.eq(&input.track_key))
                .into_tuple()
                .one(&tx)
                .await?
        } else {
            None
        };

    let content_hash = input
        .content_hash
        .or_else(|| local_file.as_ref().and_then(|(_, hash)| hash.clone()));

    let inserted = playback_history_events::ActiveModel {
        event_uuid: Set(event_uuid.to_string()),
        media_source_kind: Set(input.media_source_kind.as_str().to_owned()),
        track_key: Set(input.track_key.clone()),
        content_hash: Set(content_hash),
        device_id: Set(input.device_id.to_string()),
        started_at: Set(input.started_at.to_rfc3339()),
        ended_at: Set(ended_at.to_rfc3339()),
        local_tz_offset_min: Set(tz_offset_min),
        local_date: Set(local_date.clone()),
        local_hour: Set(local_hour),
        listened_ms: Set(input.listened_ms.max(0)),
        track_duration_ms: Set(input.track_duration_ms.max(0)),
        outcome: Set(outcome.as_str().to_owned()),
        source_context: Set(input.origin.context.as_str().to_owned()),
        source_entity_uuid: Set(input.origin.entity_uuid),
        session_id: Set(session_id),
        snap_title: Set(truncate_utf8_bytes(&input.snap_title, SNAP_MAX_BYTES)),
        snap_artist: Set(truncate_utf8_bytes(&input.snap_artist, SNAP_MAX_BYTES)),
        snap_album: Set(truncate_utf8_bytes(&input.snap_album, SNAP_MAX_BYTES)),
        ext_json: Set(input.ext_json),
        ..Default::default()
    }
    .insert(&tx)
    .await?;

    let mut dirty = BTreeSet::new();
    dirty.insert(local_date);
    mark_dirty_dates_tx(&tx, &dirty).await?;

    let key = ObjectKey {
        collection: Collection::PlaybackHistoryEvents,
        id: event_uuid,
    };
    author_source_on(&tx, store, key).await?;

    if let Some((source_uuid, _)) = local_file {
        if input.ended_naturally || outcome == PlayOutcome::PlayedThrough {
            dual_write_local_stats(&tx, store, source_uuid, input.device_id, true).await?;
        } else if outcome == PlayOutcome::Skipped {
            dual_write_local_stats(&tx, store, source_uuid, input.device_id, false).await?;
        }
    }

    tx.commit().await?;
    Ok(Some(inserted))
}

/// Delete a single playback event by UUID, authoring `PendingAuthor::Remove` and
/// marking its `local_date` dirty in the same transaction.
pub async fn delete_playback_event(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    event_uuid: Uuid,
) -> Result<bool> {
    let tx = begin_immediate(db).await?;
    store.lock(&tx).await?;

    let Some(existing) = playback_history_events::Entity::find()
        .filter(playback_history_events::Column::EventUuid.eq(event_uuid.to_string()))
        .one(&tx)
        .await?
    else {
        return Ok(false);
    };

    let mut dirty = BTreeSet::new();
    dirty.insert(existing.local_date);
    if let Some(session_date) = history_sessions::Entity::find_by_id(existing.session_id)
        .select_only()
        .column(history_sessions::Column::LocalDate)
        .into_tuple::<String>()
        .one(&tx)
        .await?
    {
        dirty.insert(session_date);
    }

    playback_history_events::Entity::delete_by_id(existing.id)
        .exec(&tx)
        .await?;

    let pending = [PendingAuthor::Remove(ObjectKey {
        collection: Collection::PlaybackHistoryEvents,
        id: event_uuid,
    })];
    author_sources_on(&tx, store, &pending).await?;
    mark_dirty_dates_tx(&tx, &dirty).await?;

    tx.commit().await?;
    Ok(true)
}

/// Delete all playback events whose `local_date` falls within `[start_date, end_date]` inclusive,
/// authoring `PendingAuthor::Remove` tombstones and marking affected dates dirty in one tx.
pub async fn delete_playback_events_in_range(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    start_date: &str,
    end_date: &str,
) -> Result<usize> {
    let start_nd = parse_ymd(start_date)?;
    let end_nd = parse_ymd(end_date)?;
    if start_nd > end_nd {
        bail!("invalid date range: {start_date} > {end_date}");
    }

    let tx = begin_immediate(db).await?;
    store.lock(&tx).await?;

    let rows: Vec<(String, String, String)> = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::LocalDate)
        .column(playback_history_events::Column::EventUuid)
        .column(playback_history_events::Column::SessionId)
        .filter(playback_history_events::Column::LocalDate.gte(start_date))
        .filter(playback_history_events::Column::LocalDate.lte(end_date))
        .into_tuple()
        .all(&tx)
        .await?;

    if rows.is_empty() {
        return Ok(0);
    }

    let mut dirty = BTreeSet::new();
    let mut session_ids = BTreeSet::new();
    let mut pending = Vec::with_capacity(rows.len());
    for (local_date, event_uuid, session_id) in &rows {
        dirty.insert(local_date.clone());
        session_ids.insert(session_id.clone());
        if let Ok(uuid) = Uuid::parse_str(event_uuid) {
            pending.push(PendingAuthor::Remove(ObjectKey {
                collection: Collection::PlaybackHistoryEvents,
                id: uuid,
            }));
        }
    }

    let sid_list: Vec<String> = session_ids.into_iter().collect();
    for chunk in sid_list.chunks(SQLITE_IN_CHUNK) {
        let session_dates: Vec<String> = history_sessions::Entity::find()
            .select_only()
            .column(history_sessions::Column::LocalDate)
            .filter(history_sessions::Column::SessionId.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(&tx)
            .await?;
        dirty.extend(session_dates);
    }

    playback_history_events::Entity::delete_many()
        .filter(playback_history_events::Column::LocalDate.gte(start_date))
        .filter(playback_history_events::Column::LocalDate.lte(end_date))
        .exec(&tx)
        .await?;

    author_sources_on(&tx, store, &pending).await?;
    mark_dirty_dates_tx(&tx, &dirty).await?;

    let count = rows.len();
    tx.commit().await?;
    Ok(count)
}
