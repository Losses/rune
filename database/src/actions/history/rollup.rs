//! Dirty-date incremental rollup engine for daily, monthly-track, and session tables.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;
use chrono::{Datelike, Utc};
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect, SqliteTransactionMode,
    Statement, TransactionOptions, TransactionTrait,
};
use tokio::sync::Mutex;

use crate::actions::history::codec::{ROLLUP_VERSION, encode_hourly_plays, encode_source_counts};
use crate::actions::history::types::{PlayOutcome, PlaySourceContext, parse_ymd};
use crate::entities::{
    history_daily_rollups, history_dirty_dates, history_monthly_track_rollups, history_rollup_meta,
    history_sessions, playback_history_events, track_album_sources,
};

const ROLLUP_VERSION_KEY: &str = "rollup_version";
const DEFAULT_CHUNK_SIZE: usize = 100;
const SQLITE_IN_CHUNK: usize = 400;
const OPTIMIZE_EVENT_THRESHOLD: usize = 500;

/// A sortable UTC instant followed by the event ID for exact ties. Local
/// calendar fields determine inclusion in the report, never playback order.
/// SQLite date functions round fractions to milliseconds. Convert only the
/// minute (RFC 3339 offsets are whole minutes), then append the seconds with
/// nine fractional digits, the precision accepted by the recorder and sync.
pub(super) fn play_order() -> Expr {
    // RAW SQL JUSTIFICATION: SeaQuery has no SQLite strftime/printf builder.
    Expr::cust(
        "coalesce(strftime('%Y%m%d%H%M', upper(substr(started_at, 1, 16)) ||
           CASE WHEN substr(started_at, -1) IN ('Z', 'z') THEN '' ELSE substr(started_at, -6) END),
           '000000000000') ||
         printf('%012.9f#%010d', cast(substr(started_at, 18, 12) AS REAL), id)",
    )
}

/// Serializes dirty-date rollup draining across concurrent history readers so
/// two tasks never rebuild the same dates simultaneously or contend on SQLite
/// write locks (critical on mobile 2-connection pools and NAS `DELETE` mode).
///
/// Lock ordering: `HISTORY_READ_SEMAPHORE` -> `DIRTY_DRAIN_MUTEX` -> SQLite write lock.
static DIRTY_DRAIN_MUTEX: Mutex<()> = Mutex::const_new(());

pub(super) async fn begin_immediate(db: &DatabaseConnection) -> Result<DatabaseTransaction> {
    Ok(db
        .begin_with_options(TransactionOptions {
            sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
            ..TransactionOptions::default()
        })
        .await?)
}

async fn rollup_version_matches(db: &impl ConnectionTrait) -> Result<bool> {
    let expected = ROLLUP_VERSION.to_string();
    let current = history_rollup_meta::Entity::find_by_id(ROLLUP_VERSION_KEY.to_owned())
        .one(db)
        .await?
        .map(|row| row.value);
    Ok(current.as_deref() == Some(expected.as_str()))
}

async fn has_dirty_dates_in_range(
    db: &impl ConnectionTrait,
    start_date: Option<&str>,
    end_date: Option<&str>,
) -> Result<bool> {
    let mut query = history_dirty_dates::Entity::find()
        .select_only()
        .column(history_dirty_dates::Column::LocalDate);
    if let Some(start) = start_date {
        query = query.filter(history_dirty_dates::Column::LocalDate.gte(start));
    }
    if let Some(end) = end_date {
        query = query.filter(history_dirty_dates::Column::LocalDate.lte(end));
    }
    let found: Option<String> = query.limit(1).into_tuple().one(db).await?;
    Ok(found.is_some())
}

/// Pin the snapshot that will serve both the rollups and the event rows.
/// A writer may invalidate a date between *any* drain and the next read.
/// Never wait for the drain mutex while holding a connection or read lock.
pub(super) async fn begin_rollup_read(
    db: &DatabaseConnection,
    start_date: Option<&str>,
    end_date: Option<&str>,
) -> Result<DatabaseTransaction> {
    const MAX_DRAINS: usize = 4;
    for attempt in 0..=MAX_DRAINS {
        let tx = db.begin().await?;
        if rollup_version_matches(&tx).await?
            && !has_dirty_dates_in_range(&tx, start_date, end_date).await?
        {
            return Ok(tx);
        }
        tx.commit().await?;
        if attempt < MAX_DRAINS {
            drain_dirty_dates_for_range(db, start_date, end_date).await?;
        }
    }
    anyhow::bail!("Playback history kept changing during refresh, please retry")
}

async fn ensure_rollup_version_locked(db: &DatabaseConnection) -> Result<bool> {
    if rollup_version_matches(db).await? {
        return Ok(false);
    }

    let expected = ROLLUP_VERSION.to_string();
    let tx = begin_immediate(db).await?;
    let current_in_tx = history_rollup_meta::Entity::find_by_id(ROLLUP_VERSION_KEY.to_owned())
        .one(&tx)
        .await?
        .map(|row| row.value);
    if current_in_tx.as_deref() == Some(expected.as_str()) {
        return Ok(false);
    }

    let event_dates: Vec<String> = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::LocalDate)
        .distinct()
        .into_tuple()
        .all(&tx)
        .await?;
    let rollup_dates: Vec<String> = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalDate)
        .distinct()
        .into_tuple()
        .all(&tx)
        .await?;

    let mut all_dates = BTreeSet::new();
    all_dates.extend(event_dates);
    all_dates.extend(rollup_dates);

    let all_dates_vec: Vec<String> = all_dates.into_iter().collect();
    for chunk in all_dates_vec.chunks(SQLITE_IN_CHUNK) {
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
            .exec_without_returning(&tx)
            .await?;
    }

    history_rollup_meta::Entity::insert(history_rollup_meta::ActiveModel {
        key: Set(ROLLUP_VERSION_KEY.to_owned()),
        value: Set(expected),
    })
    .on_conflict(
        OnConflict::column(history_rollup_meta::Column::Key)
            .update_column(history_rollup_meta::Column::Value)
            .to_owned(),
    )
    .exec_without_returning(&tx)
    .await?;

    tx.commit().await?;
    Ok(true)
}

/// Ensure `history_rollup_meta.rollup_version` matches `ROLLUP_VERSION`.
/// If missing or mismatched, marks all existing event and rollup dates dirty.
pub async fn ensure_rollup_version(db: &DatabaseConnection) -> Result<bool> {
    if rollup_version_matches(db).await? {
        return Ok(false);
    }
    let _guard = DIRTY_DRAIN_MUTEX.lock().await;
    ensure_rollup_version_locked(db).await
}

/// Drain dirty dates within an optional inclusive `[start_date, end_date]` range.
/// Returns the number of dirty dates processed.
pub async fn drain_dirty_dates_for_range(
    db: &DatabaseConnection,
    start_date: Option<&str>,
    end_date: Option<&str>,
) -> Result<usize> {
    // Fast unlocked path: avoid acquiring the drain mutex when version is current
    // and no dirty dates fall inside the requested range.
    if rollup_version_matches(db).await?
        && !has_dirty_dates_in_range(db, start_date, end_date).await?
    {
        return Ok(0);
    }

    let (processed_dates, total_events) = {
        let _guard = DIRTY_DRAIN_MUTEX.lock().await;
        ensure_rollup_version_locked(db).await?;

        let mut query = history_dirty_dates::Entity::find();
        if let Some(start) = start_date {
            query = query.filter(history_dirty_dates::Column::LocalDate.gte(start));
        }
        if let Some(end) = end_date {
            query = query.filter(history_dirty_dates::Column::LocalDate.lte(end));
        }
        let dirty_dates: Vec<String> = query
            .order_by_asc(history_dirty_dates::Column::LocalDate)
            .all(db)
            .await?
            .into_iter()
            .map(|row| row.local_date)
            .collect();

        if dirty_dates.is_empty() {
            return Ok(0);
        }

        let mut total_events = 0_usize;
        for chunk in dirty_dates.chunks(DEFAULT_CHUNK_SIZE) {
            let tx = begin_immediate(db).await?;
            total_events += rebuild_dirty_chunk_tx(&tx, chunk).await?;
            tx.commit().await?;
        }
        (dirty_dates.len(), total_events)
    };

    maybe_pragma_optimize(db, total_events).await;
    Ok(processed_dates)
}

/// Drain all pending dirty dates in bounded chunks (default 100 days/chunk).
/// Returns the total number of dirty dates processed.
pub async fn drain_all_dirty_dates_chunked(
    db: &DatabaseConnection,
    chunk_size: usize,
) -> Result<usize> {
    if rollup_version_matches(db).await? && !has_dirty_dates_in_range(db, None, None).await? {
        return Ok(0);
    }

    let limit = chunk_size.max(1) as u64;
    let (total_dates, total_events) = {
        let _guard = DIRTY_DRAIN_MUTEX.lock().await;
        ensure_rollup_version_locked(db).await?;

        let mut total_dates = 0_usize;
        let mut total_events = 0_usize;

        loop {
            let batch: Vec<String> = history_dirty_dates::Entity::find()
                .order_by_asc(history_dirty_dates::Column::LocalDate)
                .limit(limit)
                .all(db)
                .await?
                .into_iter()
                .map(|row| row.local_date)
                .collect();
            if batch.is_empty() {
                break;
            }
            let tx = begin_immediate(db).await?;
            total_events += rebuild_dirty_chunk_tx(&tx, &batch).await?;
            tx.commit().await?;
            total_dates += batch.len();
        }
        (total_dates, total_events)
    };

    maybe_pragma_optimize(db, total_events).await;
    Ok(total_dates)
}

async fn maybe_pragma_optimize(db: &DatabaseConnection, events_processed: usize) {
    if events_processed > OPTIMIZE_EVENT_THRESHOLD {
        // RAW SQL JUSTIFICATION: SQLite `PRAGMA optimize` has no SeaORM/SeaQuery builder.
        // Strictly best-effort outside any transaction so transient SQLITE_BUSY never fails a query.
        if let Err(err) = db
            .execute_raw(Statement::from_string(
                db.get_database_backend(),
                "PRAGMA optimize".to_owned(),
            ))
            .await
        {
            log::warn!("Skipping PRAGMA optimize after history rollup drain: {err:#}");
        }
    }
}

#[derive(Debug, FromQueryResult)]
struct DirtyHistoryEventRow {
    local_date: String,
    session_id: String,
    track_key: String,
    listened_ms: i64,
    outcome: String,
    local_hour: i32,
    source_context: String,
}

async fn rebuild_dirty_chunk_tx(tx: &DatabaseTransaction, dirty_dates: &[String]) -> Result<usize> {
    if dirty_dates.is_empty() {
        return Ok(0);
    }

    // 1. Load only the columns needed for daily rollup aggregation.
    let mut dirty_events: Vec<DirtyHistoryEventRow> = Vec::new();
    for chunk in dirty_dates.chunks(SQLITE_IN_CHUNK) {
        let mut rows = playback_history_events::Entity::find()
            .select_only()
            .column(playback_history_events::Column::LocalDate)
            .column(playback_history_events::Column::SessionId)
            .column(playback_history_events::Column::TrackKey)
            .column(playback_history_events::Column::ListenedMs)
            .column(playback_history_events::Column::Outcome)
            .column(playback_history_events::Column::LocalHour)
            .column(playback_history_events::Column::SourceContext)
            .filter(playback_history_events::Column::LocalDate.is_in(chunk.iter().cloned()))
            .into_model::<DirtyHistoryEventRow>()
            .all(tx)
            .await?;
        dirty_events.append(&mut rows);
    }

    // Resolve track_key -> album_uuid for daily top_album_uuid calculation.
    let unique_track_keys: Vec<String> = dirty_events
        .iter()
        .map(|ev| ev.track_key.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut track_to_album: HashMap<String, String> = HashMap::new();
    for chunk in unique_track_keys.chunks(SQLITE_IN_CHUNK) {
        let links: Vec<(String, String)> = track_album_sources::Entity::find()
            .select_only()
            .column(track_album_sources::Column::TrackUuid)
            .column(track_album_sources::Column::AlbumUuid)
            .filter(track_album_sources::Column::TrackUuid.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(tx)
            .await?;
        for (track_uuid, album_uuid) in links {
            track_to_album.insert(track_uuid, album_uuid);
        }
    }

    let mut events_by_date: HashMap<&str, Vec<&DirtyHistoryEventRow>> = HashMap::new();
    for ev in &dirty_events {
        events_by_date
            .entry(ev.local_date.as_str())
            .or_default()
            .push(ev);
    }

    let now_rfc3339 = Utc::now().to_rfc3339();

    // 2. Rebuild `history_daily_rollups`.
    let mut daily_deletes: Vec<String> = Vec::new();
    let mut daily_upserts: Vec<history_daily_rollups::ActiveModel> = Vec::new();
    for date in dirty_dates {
        let Some(day_events) = events_by_date.get(date.as_str()) else {
            daily_deletes.push(date.clone());
            continue;
        };

        let parsed = parse_ymd(date)?;
        let local_year = parsed.year();
        let local_month = parsed.month() as i32;
        let local_dow = parsed.weekday().num_days_from_monday() as i32;

        let mut plays = 0_i32;
        let mut listened_ms = 0_i64;
        let mut completed_plays = 0_i32;
        let mut skipped_plays = 0_i32;
        let mut partial_plays = 0_i32;
        let mut hourly = [0_u32; 24];
        let mut sources = [(0_u32, 0_u32); 7];
        let mut track_counts: HashMap<&str, (i32, i64)> = HashMap::new();
        let mut album_counts: HashMap<&str, (i32, i64)> = HashMap::new();

        for ev in day_events {
            plays += 1;
            listened_ms += ev.listened_ms;
            let outcome = PlayOutcome::from_str_lossy(&ev.outcome);
            match outcome {
                PlayOutcome::PlayedThrough => completed_plays += 1,
                PlayOutcome::Skipped => skipped_plays += 1,
                PlayOutcome::Partial => partial_plays += 1,
            }
            if (0..24).contains(&ev.local_hour) {
                hourly[ev.local_hour as usize] = hourly[ev.local_hour as usize].saturating_add(1);
            }
            let src_idx = PlaySourceContext::from_str_lossy(&ev.source_context).index();
            sources[src_idx].0 = sources[src_idx].0.saturating_add(1);
            if outcome == PlayOutcome::PlayedThrough {
                sources[src_idx].1 = sources[src_idx].1.saturating_add(1);
            }

            let t_entry = track_counts.entry(ev.track_key.as_str()).or_insert((0, 0));
            t_entry.0 += 1;
            t_entry.1 += ev.listened_ms;

            if let Some(album_uuid) = track_to_album.get(&ev.track_key) {
                let a_entry = album_counts.entry(album_uuid.as_str()).or_insert((0, 0));
                a_entry.0 += 1;
                a_entry.1 += ev.listened_ms;
            }
        }

        let top_track_key = pick_top_key(&track_counts);
        let top_album_uuid = pick_top_key(&album_counts);

        daily_upserts.push(history_daily_rollups::ActiveModel {
            local_date: Set(date.clone()),
            local_year: Set(local_year),
            local_month: Set(local_month),
            local_dow: Set(local_dow),
            plays: Set(plays),
            listened_ms: Set(listened_ms),
            completed_plays: Set(completed_plays),
            skipped_plays: Set(skipped_plays),
            partial_plays: Set(partial_plays),
            top_album_uuid: Set(top_album_uuid),
            top_track_key: Set(top_track_key),
            hourly_plays_blob: Set(encode_hourly_plays(&hourly)),
            source_counts_blob: Set(encode_source_counts(&sources)),
            updated_at: Set(now_rfc3339.clone()),
        });
    }

    for chunk in daily_deletes.chunks(SQLITE_IN_CHUNK) {
        history_daily_rollups::Entity::delete_many()
            .filter(history_daily_rollups::Column::LocalDate.is_in(chunk.iter().cloned()))
            .exec(tx)
            .await?;
    }
    // 14 columns per row -> 50 rows = 700 bind params (safely under SQLite's 999 limit).
    for batch in daily_upserts.chunks(50) {
        history_daily_rollups::Entity::insert_many(batch.iter().cloned())
            .on_conflict(
                OnConflict::column(history_daily_rollups::Column::LocalDate)
                    .update_columns([
                        history_daily_rollups::Column::LocalYear,
                        history_daily_rollups::Column::LocalMonth,
                        history_daily_rollups::Column::LocalDow,
                        history_daily_rollups::Column::Plays,
                        history_daily_rollups::Column::ListenedMs,
                        history_daily_rollups::Column::CompletedPlays,
                        history_daily_rollups::Column::SkippedPlays,
                        history_daily_rollups::Column::PartialPlays,
                        history_daily_rollups::Column::TopAlbumUuid,
                        history_daily_rollups::Column::TopTrackKey,
                        history_daily_rollups::Column::HourlyPlaysBlob,
                        history_daily_rollups::Column::SourceCountsBlob,
                        history_daily_rollups::Column::UpdatedAt,
                    ])
                    .to_owned(),
            )
            .exec_without_returning(tx)
            .await?;
    }

    // 3. Rebuild `history_monthly_track_rollups` for all affected year-months.
    let affected_months: BTreeSet<String> = dirty_dates
        .iter()
        .filter_map(|d| d.get(..7).map(str::to_owned))
        .collect();

    for ym in &affected_months {
        history_monthly_track_rollups::Entity::delete_many()
            .filter(history_monthly_track_rollups::Column::YearMonth.eq(ym))
            .exec(tx)
            .await?;

        let month_start = format!("{ym}-01");
        let month_end = format!("{ym}-31");
        #[derive(FromQueryResult)]
        struct MonthlyEvent {
            track_key: String,
            local_date: String,
            started_at: String,
            play_order: String,
            listened_ms: i64,
            outcome: String,
            snap_artist: String,
            snap_album: String,
        }
        use playback_history_events::Column as E;
        let month_events = playback_history_events::Entity::find()
            .select_only()
            .columns([
                E::TrackKey,
                E::LocalDate,
                E::StartedAt,
                E::ListenedMs,
                E::Outcome,
                E::SnapArtist,
                E::SnapAlbum,
            ])
            .expr_as(play_order(), "play_order")
            .filter(playback_history_events::Column::LocalDate.gte(&month_start))
            .filter(playback_history_events::Column::LocalDate.lte(&month_end))
            .into_model::<MonthlyEvent>()
            .all(tx)
            .await?;

        struct MonthlyTrackAcc {
            plays: i32,
            listened_ms: i64,
            completed_plays: i32,
            skipped_plays: i32,
            first_local_date: String,
            first_started_at: String,
            first_play_order: String,
            last_play_order: String,
            snap_artist: String,
            snap_album: String,
        }

        let mut acc_map: BTreeMap<String, MonthlyTrackAcc> = BTreeMap::new();
        for ev in month_events {
            let outcome = PlayOutcome::from_str_lossy(&ev.outcome);
            let completed = i32::from(outcome == PlayOutcome::PlayedThrough);
            let skipped = i32::from(outcome == PlayOutcome::Skipped);

            acc_map
                .entry(ev.track_key)
                .and_modify(|acc| {
                    acc.plays += 1;
                    acc.listened_ms += ev.listened_ms;
                    acc.completed_plays += completed;
                    acc.skipped_plays += skipped;
                    if ev.local_date < acc.first_local_date {
                        acc.first_local_date = ev.local_date.clone();
                    }
                    if ev.play_order < acc.first_play_order {
                        acc.first_play_order.clone_from(&ev.play_order);
                        acc.first_started_at = ev.started_at.clone();
                    }
                    if ev.play_order > acc.last_play_order {
                        acc.last_play_order.clone_from(&ev.play_order);
                        acc.snap_artist = ev.snap_artist.clone();
                        acc.snap_album = ev.snap_album.clone();
                    }
                })
                .or_insert_with(|| MonthlyTrackAcc {
                    plays: 1,
                    listened_ms: ev.listened_ms,
                    completed_plays: completed,
                    skipped_plays: skipped,
                    first_local_date: ev.local_date,
                    first_started_at: ev.started_at,
                    first_play_order: ev.play_order.clone(),
                    last_play_order: ev.play_order,
                    snap_artist: ev.snap_artist,
                    snap_album: ev.snap_album,
                });
        }

        let models: Vec<history_monthly_track_rollups::ActiveModel> = acc_map
            .into_iter()
            .map(
                |(track_key, acc)| history_monthly_track_rollups::ActiveModel {
                    year_month: Set(ym.clone()),
                    track_key: Set(track_key),
                    plays: Set(acc.plays),
                    listened_ms: Set(acc.listened_ms),
                    completed_plays: Set(acc.completed_plays),
                    skipped_plays: Set(acc.skipped_plays),
                    first_local_date: Set(acc.first_local_date),
                    first_started_at: Set(acc.first_started_at),
                    last_play_order: Set(acc.last_play_order),
                    snap_artist: Set(acc.snap_artist),
                    snap_album: Set(acc.snap_album),
                },
            )
            .collect();

        // Eleven bound columns per row, including last_play_order. Stay
        // within the 999-variable limit on older SQLite builds.
        for batch in models.chunks(90) {
            history_monthly_track_rollups::Entity::insert_many(batch.iter().cloned())
                .exec(tx)
                .await?;
        }
    }

    // 4. Rebuild `history_sessions` via exact session_id union:
    //    (events WHERE local_date IN dirty) UNION (history_sessions WHERE local_date IN dirty).
    let mut affected_sessions: BTreeSet<String> = dirty_events
        .iter()
        .map(|ev| ev.session_id.clone())
        .collect();
    for chunk in dirty_dates.chunks(SQLITE_IN_CHUNK) {
        let existing_sids: Vec<String> = history_sessions::Entity::find()
            .select_only()
            .column(history_sessions::Column::SessionId)
            .filter(history_sessions::Column::LocalDate.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(tx)
            .await?;
        affected_sessions.extend(existing_sids);
    }

    if !affected_sessions.is_empty() {
        let session_list: Vec<String> = affected_sessions.iter().cloned().collect();
        let mut session_events: HashMap<String, Vec<playback_history_events::Model>> =
            HashMap::new();
        for chunk in session_list.chunks(SQLITE_IN_CHUNK) {
            let rows = playback_history_events::Entity::find()
                .filter(playback_history_events::Column::SessionId.is_in(chunk.iter().cloned()))
                .all(tx)
                .await?;
            for row in rows {
                session_events
                    .entry(row.session_id.clone())
                    .or_default()
                    .push(row);
            }
        }

        let mut session_deletes: Vec<String> = Vec::new();
        let mut session_upserts: Vec<history_sessions::ActiveModel> = Vec::new();

        for sid in &session_list {
            let Some(events) = session_events.get(sid) else {
                session_deletes.push(sid.clone());
                continue;
            };
            if events.is_empty() {
                session_deletes.push(sid.clone());
                continue;
            }

            let mut min_date = events[0].local_date.as_str();
            let mut min_started = events[0].started_at.as_str();
            let mut max_ended = events[0].ended_at.as_str();
            let mut earliest_key = (&events[0].started_at, events[0].id);
            let mut device_id = events[0].device_id.as_str();
            let mut plays = 0_i32;
            let mut listened_ms = 0_i64;
            let mut skipped_plays = 0_i32;

            for ev in events {
                plays += 1;
                listened_ms += ev.listened_ms;
                if PlayOutcome::from_str_lossy(&ev.outcome) == PlayOutcome::Skipped {
                    skipped_plays += 1;
                }
                if ev.local_date.as_str() < min_date {
                    min_date = ev.local_date.as_str();
                }
                if ev.started_at.as_str() < min_started {
                    min_started = ev.started_at.as_str();
                }
                if ev.ended_at.as_str() > max_ended {
                    max_ended = ev.ended_at.as_str();
                }
                let key = (&ev.started_at, ev.id);
                if key < earliest_key {
                    earliest_key = key;
                    device_id = ev.device_id.as_str();
                }
            }

            session_upserts.push(history_sessions::ActiveModel {
                session_id: Set(sid.clone()),
                device_id: Set(device_id.to_owned()),
                local_date: Set(min_date.to_owned()),
                started_at: Set(min_started.to_owned()),
                ended_at: Set(max_ended.to_owned()),
                plays: Set(plays),
                listened_ms: Set(listened_ms),
                skipped_plays: Set(skipped_plays),
            });
        }

        for chunk in session_deletes.chunks(SQLITE_IN_CHUNK) {
            history_sessions::Entity::delete_many()
                .filter(history_sessions::Column::SessionId.is_in(chunk.iter().cloned()))
                .exec(tx)
                .await?;
        }
        // 8 columns per row -> 100 rows = 800 bind params (safely under SQLite's 999 limit).
        for batch in session_upserts.chunks(100) {
            history_sessions::Entity::insert_many(batch.iter().cloned())
                .on_conflict(
                    OnConflict::column(history_sessions::Column::SessionId)
                        .update_columns([
                            history_sessions::Column::DeviceId,
                            history_sessions::Column::LocalDate,
                            history_sessions::Column::StartedAt,
                            history_sessions::Column::EndedAt,
                            history_sessions::Column::Plays,
                            history_sessions::Column::ListenedMs,
                            history_sessions::Column::SkippedPlays,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(tx)
                .await?;
        }
    }

    // 5. Clear processed dirty dates atomically.
    for chunk in dirty_dates.chunks(SQLITE_IN_CHUNK) {
        history_dirty_dates::Entity::delete_many()
            .filter(history_dirty_dates::Column::LocalDate.is_in(chunk.iter().cloned()))
            .exec(tx)
            .await?;
    }

    Ok(dirty_events.len())
}

fn pick_top_key(counts: &HashMap<&str, (i32, i64)>) -> Option<String> {
    counts
        .iter()
        .max_by(|(k_a, (p_a, ms_a)), (k_b, (p_b, ms_b))| {
            p_a.cmp(p_b)
                .then_with(|| ms_a.cmp(ms_b))
                .then_with(|| k_b.cmp(k_a))
        })
        .map(|(k, _)| (*k).to_owned())
}

#[allow(dead_code)]
fn _cmp_desc_key<T: Ord>(a: &T, b: &T) -> Ordering {
    b.cmp(a)
}
