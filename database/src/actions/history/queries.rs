//! Query engine Q1-Q12 for Rune History built on SeaORM and SeaQuery.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Result, anyhow};
use chrono::{Datelike, Duration, NaiveDate};
use sea_orm::sea_query::{Alias, Expr, Func, Order};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, FromQueryResult, JoinType, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect,
};
use serde::Deserialize;

use crate::actions::history::codec::{ROLLUP_VERSION, decode_hourly_plays, decode_source_counts};
use crate::actions::history::rollup::drain_dirty_dates_for_range;
use crate::actions::history::types::{
    ActivityResponse, AlbumChartEntry, ArtistChartEntry, BiggestDayEntry, CalendarDayCell,
    CalendarResponse, ClockResponse, ComparableRange, CoverToCoverAlbum, DateRange, DayEventEntry,
    DaypartSummary, EntityFlyoutResponse, HabitsResponse, HistoryDiagnostics, HistoryEntityKind,
    HistoryEntityRef, JumpListResponse, JumpListYear, OverviewCoreResponse, OverviewLazyResponse,
    PeriodScope, PlayOutcome, PlaySourceContext, PlayStripBin, RelatedEntityItem,
    ReleaseYearBucket, SeasonSummary, SelectedDayDetail, SelectedHourDetail, SessionSegment,
    SessionSummary, SoundWorldShare, SoundWorldTimeBucket, SourceWordStat, SpreadSummary,
    TasteResponse, TimelineDayEntry, TimelinePageResponse, ToneProfile6D, TopChartsResponse,
    TrackChartEntry, format_ymd, last_day_of_month, parse_ymd,
};
use crate::entities::{
    audio_artists, history_daily_rollups, history_dirty_dates, history_monthly_track_rollups,
    history_rollup_meta, history_sessions, media_analysis_semantic_tone, media_files,
    media_semantic_map_coords, music_metadata, playback_history_events, portable_albums,
    portable_artists, track_album_sources,
};

const SQLITE_IN_CHUNK: usize = 400;

/// Aggregated per-track statistics across a date range (from monthly rollups and/or boundary days).
#[derive(Debug, Clone)]
pub(crate) struct TrackAgg {
    pub plays: i64,
    pub listened_ms: i64,
    pub completed_plays: i64,
    pub skipped_plays: i64,
    pub first_local_date: String,
    pub latest_ts: String,
    pub latest_monthly_ym: Option<String>,
    pub snap_title: String,
    pub snap_artist: String,
    pub snap_album: String,
}

/// Lightweight per-track play and duration totals (hits covering index `idx_hmtr_track_cov` on All Time).
#[derive(Debug, Clone, Copy)]
pub(crate) struct TrackPlayAgg {
    pub plays: i64,
    pub listened_ms: i64,
}

#[derive(Debug, Clone)]
struct ResolvedTrackMeta {
    title: String,
    artist_entries: Vec<(String, String)>, // (artist_key, display_name)
    album_key: Option<String>,
    album_title: Option<String>,
    cover_art_uuid: Option<String>,
}

async fn drain_for_comparable(db: &DatabaseConnection, range: &ComparableRange) -> Result<()> {
    match (&range.current, &range.previous) {
        (None, _) => {
            drain_dirty_dates_for_range(db, None, None).await?;
        }
        (Some(cur), Some(prev)) => {
            let start = cur.start_date.as_str().min(prev.start_date.as_str());
            let end = cur.end_date.as_str().max(prev.end_date.as_str());
            drain_dirty_dates_for_range(db, Some(start), Some(end)).await?;
        }
        (Some(cur), None) => {
            drain_dirty_dates_for_range(db, Some(&cur.start_date), Some(&cur.end_date)).await?;
        }
    }
    Ok(())
}

async fn load_daily_rollups(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<Vec<history_daily_rollups::Model>> {
    let mut query = history_daily_rollups::Entity::find();
    if let Some(r) = range {
        query = query
            .filter(history_daily_rollups::Column::LocalDate.gte(&r.start_date))
            .filter(history_daily_rollups::Column::LocalDate.lte(&r.end_date));
    }
    Ok(query
        .order_by_asc(history_daily_rollups::Column::LocalDate)
        .all(db)
        .await?)
}

#[derive(Debug, FromQueryResult)]
struct DailyKpiTotalsRow {
    plays: Option<i64>,
    listened_ms: Option<i64>,
    completed_plays: Option<i64>,
    skipped_plays: Option<i64>,
    partial_plays: Option<i64>,
    active_days: i64,
}

/// Aggregate KPI totals directly in SQL without reading BLOB columns.
async fn load_daily_kpi_totals(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<(i64, i64, i64, i64, i64, usize)> {
    let mut query = history_daily_rollups::Entity::find()
        .select_only()
        .expr_as(
            Func::sum(Expr::col(history_daily_rollups::Column::Plays)),
            "plays",
        )
        .expr_as(
            Func::sum(Expr::col(history_daily_rollups::Column::ListenedMs)),
            "listened_ms",
        )
        .expr_as(
            Func::sum(Expr::col(history_daily_rollups::Column::CompletedPlays)),
            "completed_plays",
        )
        .expr_as(
            Func::sum(Expr::col(history_daily_rollups::Column::SkippedPlays)),
            "skipped_plays",
        )
        .expr_as(
            Func::sum(Expr::col(history_daily_rollups::Column::PartialPlays)),
            "partial_plays",
        )
        .expr_as(
            Func::count(Expr::col(history_daily_rollups::Column::LocalDate)),
            "active_days",
        );
    if let Some(r) = range {
        query = query
            .filter(history_daily_rollups::Column::LocalDate.gte(&r.start_date))
            .filter(history_daily_rollups::Column::LocalDate.lte(&r.end_date));
    }
    let Some(row) = query.into_model::<DailyKpiTotalsRow>().one(db).await? else {
        return Ok((0, 0, 0, 0, 0, 0));
    };
    Ok((
        row.plays.unwrap_or(0),
        row.listened_ms.unwrap_or(0),
        row.completed_plays.unwrap_or(0),
        row.skipped_plays.unwrap_or(0),
        row.partial_plays.unwrap_or(0),
        row.active_days.max(0) as usize,
    ))
}

pub(crate) struct HybridRangeParts {
    pub interior: Option<(String, String)>,
    pub boundaries: Vec<DateRange>,
}

/// Partition an arbitrary `[start, end]` date range into interior full `YYYY-MM` months
/// and at most two partial boundary `[start, end]` day ranges.
pub(crate) fn split_hybrid_range(range: &DateRange) -> Result<HybridRangeParts> {
    let (start, end) = range.parse_bounds()?;
    let start_is_first = start.day() == 1;
    let end_is_last = end == last_day_of_month(end.year(), end.month())?;

    if start.year() == end.year() && start.month() == end.month() {
        if start_is_first && end_is_last {
            let ym = format!("{:04}-{:02}", start.year(), start.month());
            return Ok(HybridRangeParts {
                interior: Some((ym.clone(), ym)),
                boundaries: Vec::new(),
            });
        }
        return Ok(HybridRangeParts {
            interior: None,
            boundaries: vec![range.clone()],
        });
    }

    let mut boundary_ranges = Vec::new();
    let interior_start = if start_is_first {
        (start.year(), start.month())
    } else {
        let month_end = last_day_of_month(start.year(), start.month())?;
        boundary_ranges.push(DateRange::new(start, month_end));
        if start.month() == 12 {
            (start.year() + 1, 1)
        } else {
            (start.year(), start.month() + 1)
        }
    };

    let interior_end = if end_is_last {
        (end.year(), end.month())
    } else {
        let month_start = NaiveDate::from_ymd_opt(end.year(), end.month(), 1)
            .ok_or_else(|| anyhow!("invalid month start"))?;
        boundary_ranges.push(DateRange::new(month_start, end));
        if end.month() == 1 {
            (end.year() - 1, 12)
        } else {
            (end.year(), end.month() - 1)
        }
    };

    let interior = if interior_start <= interior_end {
        Some((
            format!("{:04}-{:02}", interior_start.0, interior_start.1),
            format!("{:04}-{:02}", interior_end.0, interior_end.1),
        ))
    } else {
        None
    };
    Ok(HybridRangeParts {
        interior,
        boundaries: boundary_ranges,
    })
}

#[derive(Debug, FromQueryResult)]
struct MonthlyTrackAggRow {
    track_key: String,
    plays: i64,
    listened_ms: i64,
    completed_plays: i64,
    skipped_plays: i64,
    first_local_date: String,
    latest_ym: String,
}

type BoundaryEventRow = (
    String, // track_key
    String, // started_at
    String, // local_date
    i64,    // listened_ms
    String, // outcome
    String, // snap_title
    String, // snap_artist
    String, // snap_album
);

/// Lightweight hybrid interior-month + boundary-day `(plays, listened_ms)` aggregator.
/// On `All Time`, executes a covering-index `GROUP BY track_key` scan on `idx_hmtr_track_cov`
/// with zero table lookups and zero temp B-tree.
pub(crate) async fn aggregate_track_plays_hybrid(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<HashMap<String, TrackPlayAgg>> {
    let mut map: HashMap<String, TrackPlayAgg> = HashMap::new();

    match range {
        None => {
            let rows: Vec<(String, i64, i64)> = history_monthly_track_rollups::Entity::find()
                .select_only()
                .column(history_monthly_track_rollups::Column::TrackKey)
                .expr_as(
                    Func::sum(Expr::col(history_monthly_track_rollups::Column::Plays)),
                    "plays",
                )
                .expr_as(
                    Func::sum(Expr::col(history_monthly_track_rollups::Column::ListenedMs)),
                    "listened_ms",
                )
                .group_by(history_monthly_track_rollups::Column::TrackKey)
                .into_tuple()
                .all(db)
                .await?;
            map.reserve(rows.len());
            for (track_key, plays, listened_ms) in rows {
                map.insert(track_key, TrackPlayAgg { plays, listened_ms });
            }
        }
        Some(r) => {
            let HybridRangeParts {
                interior,
                boundaries,
            } = split_hybrid_range(r)?;
            if let Some((ym_start, ym_end)) = interior {
                let rows: Vec<(String, i64, i64)> = history_monthly_track_rollups::Entity::find()
                    .select_only()
                    .column(history_monthly_track_rollups::Column::TrackKey)
                    .expr_as(
                        Func::sum(Expr::col(history_monthly_track_rollups::Column::Plays)),
                        "plays",
                    )
                    .expr_as(
                        Func::sum(Expr::col(history_monthly_track_rollups::Column::ListenedMs)),
                        "listened_ms",
                    )
                    .filter(history_monthly_track_rollups::Column::YearMonth.gte(&ym_start))
                    .filter(history_monthly_track_rollups::Column::YearMonth.lte(&ym_end))
                    .group_by(history_monthly_track_rollups::Column::TrackKey)
                    .into_tuple()
                    .all(db)
                    .await?;
                map.reserve(rows.len());
                for (track_key, plays, listened_ms) in rows {
                    map.insert(track_key, TrackPlayAgg { plays, listened_ms });
                }
            }
            for b in boundaries {
                let rows: Vec<(String, i64, i64)> = playback_history_events::Entity::find()
                    .select_only()
                    .column(playback_history_events::Column::TrackKey)
                    .expr_as(
                        Func::count(Expr::col(playback_history_events::Column::Id)),
                        "plays",
                    )
                    .expr_as(
                        Func::sum(Expr::col(playback_history_events::Column::ListenedMs)),
                        "listened_ms",
                    )
                    .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                    .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                    .group_by(playback_history_events::Column::TrackKey)
                    .into_tuple()
                    .all(db)
                    .await?;
                for (track_key, plays, listened_ms) in rows {
                    map.entry(track_key)
                        .and_modify(|acc| {
                            acc.plays += plays;
                            acc.listened_ms += listened_ms;
                        })
                        .or_insert(TrackPlayAgg { plays, listened_ms });
                }
            }
        }
    }

    Ok(map)
}

/// Hybrid interior-month + boundary-day track aggregator.
/// Pushes `GROUP BY track_key` into SQLite for `history_monthly_track_rollups` interior months
/// and projects only required columns from `playback_history_events` (`idx_phe_date_started`)
/// for partial boundary days.
pub(crate) async fn aggregate_tracks_hybrid(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<HashMap<String, TrackAgg>> {
    aggregate_tracks_hybrid_for_keys(db, range, None).await
}

/// Hybrid interior-month + boundary-day track aggregator with an optional candidate `track_key` filter.
async fn aggregate_tracks_hybrid_for_keys(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
    track_keys_filter: Option<&[String]>,
) -> Result<HashMap<String, TrackAgg>> {
    let mut map: HashMap<String, TrackAgg> = HashMap::new();
    if let Some(keys) = track_keys_filter
        && keys.is_empty()
    {
        return Ok(map);
    }

    let build_monthly_agg = |ym_bounds: Option<(&str, &str)>| {
        let mut q = history_monthly_track_rollups::Entity::find()
            .select_only()
            .column(history_monthly_track_rollups::Column::TrackKey)
            .expr_as(
                Func::sum(Expr::col(history_monthly_track_rollups::Column::Plays)),
                "plays",
            )
            .expr_as(
                Func::sum(Expr::col(history_monthly_track_rollups::Column::ListenedMs)),
                "listened_ms",
            )
            .expr_as(
                Func::sum(Expr::col(
                    history_monthly_track_rollups::Column::CompletedPlays,
                )),
                "completed_plays",
            )
            .expr_as(
                Func::sum(Expr::col(
                    history_monthly_track_rollups::Column::SkippedPlays,
                )),
                "skipped_plays",
            )
            .expr_as(
                Func::min(Expr::col(
                    history_monthly_track_rollups::Column::FirstLocalDate,
                )),
                "first_local_date",
            )
            .expr_as(
                Func::max(Expr::col(history_monthly_track_rollups::Column::YearMonth)),
                "latest_ym",
            );
        if let Some((ym_start, ym_end)) = ym_bounds {
            q = q
                .filter(history_monthly_track_rollups::Column::YearMonth.gte(ym_start))
                .filter(history_monthly_track_rollups::Column::YearMonth.lte(ym_end));
        }
        q.group_by(history_monthly_track_rollups::Column::TrackKey)
    };

    match range {
        None => {
            if let Some(keys) = track_keys_filter {
                for chunk in keys.chunks(SQLITE_IN_CHUNK) {
                    let rows = build_monthly_agg(None)
                        .filter(
                            history_monthly_track_rollups::Column::TrackKey
                                .is_in(chunk.iter().cloned()),
                        )
                        .into_model::<MonthlyTrackAggRow>()
                        .all(db)
                        .await?;
                    for row in rows {
                        merge_monthly_agg(&mut map, row);
                    }
                }
            } else {
                let rows = build_monthly_agg(None)
                    .into_model::<MonthlyTrackAggRow>()
                    .all(db)
                    .await?;
                map.reserve(rows.len());
                for row in rows {
                    merge_monthly_agg(&mut map, row);
                }
            }
        }
        Some(r) => {
            let HybridRangeParts {
                interior,
                boundaries,
            } = split_hybrid_range(r)?;
            if let Some((ym_start, ym_end)) = interior {
                if let Some(keys) = track_keys_filter {
                    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
                        let rows = build_monthly_agg(Some((&ym_start, &ym_end)))
                            .filter(
                                history_monthly_track_rollups::Column::TrackKey
                                    .is_in(chunk.iter().cloned()),
                            )
                            .into_model::<MonthlyTrackAggRow>()
                            .all(db)
                            .await?;
                        for row in rows {
                            merge_monthly_agg(&mut map, row);
                        }
                    }
                } else {
                    let rows = build_monthly_agg(Some((&ym_start, &ym_end)))
                        .into_model::<MonthlyTrackAggRow>()
                        .all(db)
                        .await?;
                    map.reserve(rows.len());
                    for row in rows {
                        merge_monthly_agg(&mut map, row);
                    }
                }
            }
            for b in boundaries {
                let build_boundary = || {
                    playback_history_events::Entity::find()
                        .select_only()
                        .column(playback_history_events::Column::TrackKey)
                        .column(playback_history_events::Column::StartedAt)
                        .column(playback_history_events::Column::LocalDate)
                        .column(playback_history_events::Column::ListenedMs)
                        .column(playback_history_events::Column::Outcome)
                        .column(playback_history_events::Column::SnapTitle)
                        .column(playback_history_events::Column::SnapArtist)
                        .column(playback_history_events::Column::SnapAlbum)
                        .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                        .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                };
                if let Some(keys) = track_keys_filter {
                    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
                        let events: Vec<BoundaryEventRow> = build_boundary()
                            .filter(
                                playback_history_events::Column::TrackKey
                                    .is_in(chunk.iter().cloned()),
                            )
                            .into_tuple()
                            .all(db)
                            .await?;
                        for ev in events {
                            merge_event_tuple(&mut map, ev);
                        }
                    }
                } else {
                    let events: Vec<BoundaryEventRow> =
                        build_boundary().into_tuple().all(db).await?;
                    for ev in events {
                        merge_event_tuple(&mut map, ev);
                    }
                }
            }
        }
    }

    Ok(map)
}

fn merge_monthly_agg(map: &mut HashMap<String, TrackAgg>, row: MonthlyTrackAggRow) {
    // Use year_month + "-32" sentinel so a later month wins over an earlier month,
    // while exact event timestamps in boundary months compare chronologically.
    let ts_key = format!("{}-32T00:00:00Z", row.latest_ym);
    map.entry(row.track_key)
        .and_modify(|acc| {
            acc.plays += row.plays;
            acc.listened_ms += row.listened_ms;
            acc.completed_plays += row.completed_plays;
            acc.skipped_plays += row.skipped_plays;
            if row.first_local_date < acc.first_local_date {
                acc.first_local_date = row.first_local_date.clone();
            }
            if ts_key >= acc.latest_ts {
                acc.latest_ts = ts_key.clone();
                acc.latest_monthly_ym = Some(row.latest_ym.clone());
            }
        })
        .or_insert_with(|| TrackAgg {
            plays: row.plays,
            listened_ms: row.listened_ms,
            completed_plays: row.completed_plays,
            skipped_plays: row.skipped_plays,
            first_local_date: row.first_local_date,
            latest_ts: ts_key,
            latest_monthly_ym: Some(row.latest_ym),
            snap_title: String::new(),
            snap_artist: String::new(),
            snap_album: String::new(),
        });
}

fn merge_event_tuple(map: &mut HashMap<String, TrackAgg>, ev: BoundaryEventRow) {
    let (
        track_key,
        started_at,
        local_date,
        listened_ms,
        outcome_str,
        snap_title,
        snap_artist,
        snap_album,
    ) = ev;
    let outcome = PlayOutcome::from_str_lossy(&outcome_str);
    let completed = i64::from(outcome == PlayOutcome::PlayedThrough);
    let skipped = i64::from(outcome == PlayOutcome::Skipped);
    map.entry(track_key)
        .and_modify(|acc| {
            acc.plays += 1;
            acc.listened_ms += listened_ms;
            acc.completed_plays += completed;
            acc.skipped_plays += skipped;
            if local_date < acc.first_local_date {
                acc.first_local_date = local_date.clone();
            }
            if started_at >= acc.latest_ts {
                acc.latest_ts = started_at.clone();
                acc.latest_monthly_ym = None;
                acc.snap_title = snap_title.clone();
                acc.snap_artist = snap_artist.clone();
                acc.snap_album = snap_album.clone();
            }
        })
        .or_insert_with(|| TrackAgg {
            plays: 1,
            listened_ms,
            completed_plays: completed,
            skipped_plays: skipped,
            first_local_date: local_date,
            latest_ts: started_at,
            latest_monthly_ym: None,
            snap_title,
            snap_artist,
            snap_album,
        });
}

#[derive(Debug, FromQueryResult)]
struct TrackFirstDateRow {
    track_key: String,
    min_date: String,
}

/// Fetch the all-time earliest `first_local_date` for a set of `track_key`s using
/// the covering index `idx_hmtr_track_cov`.
async fn fetch_ever_first_dates(
    db: &DatabaseConnection,
    track_keys: &[String],
) -> Result<HashMap<String, String>> {
    use sea_orm::sea_query::ExprTrait;
    let mut out = HashMap::new();
    for chunk in track_keys.chunks(SQLITE_IN_CHUNK) {
        let rows = history_monthly_track_rollups::Entity::find()
            .select_only()
            .column(history_monthly_track_rollups::Column::TrackKey)
            .column_as(
                Expr::col(history_monthly_track_rollups::Column::FirstLocalDate).min(),
                "min_date",
            )
            .filter(history_monthly_track_rollups::Column::TrackKey.is_in(chunk.iter().cloned()))
            .group_by(history_monthly_track_rollups::Column::TrackKey)
            .into_model::<TrackFirstDateRow>()
            .all(db)
            .await?;
        for row in rows {
            out.insert(row.track_key, row.min_date);
        }
    }
    Ok(out)
}

/// Resolve live catalog metadata for `tracks`, falling back to `snap_*` when
/// a track was deleted or originates from a non-local source.
async fn resolve_track_metadata(
    db: &DatabaseConnection,
    tracks: &HashMap<String, TrackAgg>,
) -> Result<HashMap<String, ResolvedTrackMeta>> {
    resolve_track_metadata_union(db, tracks, None).await
}

/// Resolve live catalog metadata for the union of `primary` and optional `secondary` track maps
/// without deep-cloning either map.
async fn resolve_track_metadata_union(
    db: &DatabaseConnection,
    primary: &HashMap<String, TrackAgg>,
    secondary: Option<&HashMap<String, TrackAgg>>,
) -> Result<HashMap<String, ResolvedTrackMeta>> {
    let mut all_refs: Vec<(&String, &TrackAgg)> =
        Vec::with_capacity(primary.len() + secondary.map_or(0, HashMap::len));
    for (k, v) in primary {
        all_refs.push((k, v));
    }
    if let Some(sec) = secondary {
        for (k, v) in sec {
            if !primary.contains_key(k) {
                all_refs.push((k, v));
            }
        }
    }
    if all_refs.is_empty() {
        return Ok(HashMap::new());
    }
    let keys: Vec<&str> = all_refs.iter().map(|(k, _)| k.as_str()).collect();

    // 1. Live media_files by source_uuid
    let mut file_by_uuid: HashMap<String, (i32, String, Option<String>)> = HashMap::new();
    let mut file_ids = Vec::new();
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        let files: Vec<(i32, String, String, Option<String>)> = media_files::Entity::find()
            .select_only()
            .column(media_files::Column::Id)
            .column(media_files::Column::SourceUuid)
            .column(media_files::Column::FileName)
            .column(media_files::Column::CoverArtUuid)
            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().copied()))
            .into_tuple()
            .all(db)
            .await?;
        for (id, source_uuid, file_name, cover_art_uuid) in files {
            file_ids.push(id);
            file_by_uuid.insert(source_uuid, (id, file_name, cover_art_uuid));
        }
    }

    // 2. Live track titles from music_metadata_audio
    let mut title_by_file_id: HashMap<i32, String> = HashMap::new();
    for chunk in file_ids.chunks(SQLITE_IN_CHUNK) {
        let rows: Vec<(i32, String)> = music_metadata::audio::Entity::find()
            .select_only()
            .column(music_metadata::audio::Column::FileId)
            .column(music_metadata::audio::Column::Title)
            .filter(music_metadata::audio::Column::FileId.is_in(chunk.iter().copied()))
            .into_tuple()
            .all(db)
            .await?;
        for (file_id, title) in rows {
            if !title.is_empty() {
                title_by_file_id.insert(file_id, title);
            }
        }
    }

    // 3. M:N live artists via audio_artists -> portable_artists
    let mut artists_by_track: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        let links = audio_artists::Entity::find()
            .filter(audio_artists::Column::TrackUuid.is_in(chunk.iter().copied()))
            .find_also_related(portable_artists::Entity)
            .all(db)
            .await?;
        for (link, artist_opt) in links {
            if let Some(artist) = artist_opt {
                artists_by_track
                    .entry(link.track_uuid)
                    .or_default()
                    .push((artist.source_uuid, artist.name));
            }
        }
    }

    // 4. Live album via track_album_sources -> portable_albums
    let mut album_by_track: HashMap<String, (String, String)> = HashMap::new();
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        let links = track_album_sources::Entity::find()
            .filter(track_album_sources::Column::TrackUuid.is_in(chunk.iter().copied()))
            .find_also_related(portable_albums::Entity)
            .all(db)
            .await?;
        for (link, album_opt) in links {
            if let Some(album) = album_opt {
                album_by_track.insert(link.track_uuid, (album.source_uuid, album.name));
            }
        }
    }

    // 5a. Lazy fallback snap_artist / snap_album from history_monthly_track_rollups ONLY
    //     for tracks missing live artist/album whose latest aggregation came from monthly rollups.
    let mut monthly_snap_targets: HashMap<&str, &str> = HashMap::new();
    for &(tk, agg) in &all_refs {
        let needs_artist =
            !artists_by_track.contains_key(tk.as_str()) && agg.snap_artist.is_empty();
        let needs_album = !album_by_track.contains_key(tk.as_str()) && agg.snap_album.is_empty();
        if (needs_artist || needs_album)
            && let Some(ym) = agg.latest_monthly_ym.as_deref()
        {
            monthly_snap_targets.insert(tk.as_str(), ym);
        }
    }
    let mut monthly_snap_by_track: HashMap<String, (String, String)> = HashMap::new();
    if !monthly_snap_targets.is_empty() {
        let target_keys: Vec<&str> = monthly_snap_targets.keys().copied().collect();
        for chunk in target_keys.chunks(SQLITE_IN_CHUNK) {
            let rows: Vec<(String, String, String, String)> =
                history_monthly_track_rollups::Entity::find()
                    .select_only()
                    .column(history_monthly_track_rollups::Column::YearMonth)
                    .column(history_monthly_track_rollups::Column::TrackKey)
                    .column(history_monthly_track_rollups::Column::SnapArtist)
                    .column(history_monthly_track_rollups::Column::SnapAlbum)
                    .filter(
                        history_monthly_track_rollups::Column::TrackKey
                            .is_in(chunk.iter().copied()),
                    )
                    .into_tuple()
                    .all(db)
                    .await?;
            for (ym, tk, snap_artist, snap_album) in rows {
                if monthly_snap_targets.get(tk.as_str()).copied() == Some(ym.as_str()) {
                    monthly_snap_by_track.insert(tk, (snap_artist, snap_album));
                }
            }
        }
    }

    // 5b. Fallback snap_title / snap_artist / snap_album lookup for tracks missing live
    //     metadata whose snapshots were not already populated from boundary or monthly rollups.
    //     Uses GROUP BY track_key with MAX(local_date) on idx_phe_track_date (no temp B-tree).
    let missing_snap_keys: Vec<&str> = all_refs
        .iter()
        .filter(|(k, agg)| {
            let needs_title = !file_by_uuid.contains_key(k.as_str()) && agg.snap_title.is_empty();
            let needs_artist = !artists_by_track.contains_key(k.as_str())
                && agg.snap_artist.is_empty()
                && !monthly_snap_by_track.contains_key(k.as_str());
            let needs_album = !album_by_track.contains_key(k.as_str())
                && agg.snap_album.is_empty()
                && !monthly_snap_by_track.contains_key(k.as_str());
            needs_title || needs_artist || needs_album
        })
        .map(|(k, _)| k.as_str())
        .collect();
    let mut snap_event_by_track: HashMap<String, (String, String, String)> = HashMap::new();
    for chunk in missing_snap_keys.chunks(SQLITE_IN_CHUNK) {
        let rows: Vec<(String, String, String, String, String)> =
            playback_history_events::Entity::find()
                .select_only()
                .column(playback_history_events::Column::TrackKey)
                .column(playback_history_events::Column::SnapTitle)
                .column(playback_history_events::Column::SnapArtist)
                .column(playback_history_events::Column::SnapAlbum)
                .expr_as(
                    Func::max(Expr::col(playback_history_events::Column::LocalDate)),
                    "max_date",
                )
                .filter(playback_history_events::Column::TrackKey.is_in(chunk.iter().copied()))
                .group_by(playback_history_events::Column::TrackKey)
                .into_tuple()
                .all(db)
                .await?;
        for (track_key, snap_title, snap_artist, snap_album, _) in rows {
            snap_event_by_track.insert(track_key, (snap_title, snap_artist, snap_album));
        }
    }

    let mut out = HashMap::with_capacity(all_refs.len());
    for (track_key, agg) in all_refs {
        let event_snap = snap_event_by_track.get(track_key);
        let (title, cover_art_uuid) =
            if let Some((fid, file_name, cover)) = file_by_uuid.get(track_key) {
                let resolved_title = title_by_file_id
                    .get(fid)
                    .cloned()
                    .or_else(|| (!agg.snap_title.is_empty()).then(|| agg.snap_title.clone()))
                    .unwrap_or_else(|| file_name.clone());
                (resolved_title, cover.clone())
            } else {
                let fallback_title = if !agg.snap_title.is_empty() {
                    agg.snap_title.clone()
                } else {
                    event_snap
                        .map(|(t, _, _)| t.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| track_key.clone())
                };
                (fallback_title, None)
            };

        let monthly_snap = monthly_snap_by_track.get(track_key);
        let fallback_artist = if !agg.snap_artist.is_empty() {
            agg.snap_artist.as_str()
        } else if let Some((a, _)) = monthly_snap
            && !a.is_empty()
        {
            a.as_str()
        } else {
            event_snap.map(|(_, a, _)| a.as_str()).unwrap_or("")
        };
        let fallback_album = if !agg.snap_album.is_empty() {
            agg.snap_album.as_str()
        } else if let Some((_, alb)) = monthly_snap
            && !alb.is_empty()
        {
            alb.as_str()
        } else {
            event_snap.map(|(_, _, alb)| alb.as_str()).unwrap_or("")
        };

        let artist_entries = match artists_by_track.remove(track_key) {
            Some(mut list) if !list.is_empty() => {
                list.sort_by(|a, b| a.0.cmp(&b.0));
                list.dedup_by(|a, b| a.0 == b.0);
                list
            }
            _ => {
                let name = if fallback_artist.is_empty() {
                    "Unknown Artist".to_owned()
                } else {
                    fallback_artist.to_owned()
                };
                vec![(format!("snap_artist:{name}"), name)]
            }
        };

        let (album_key, album_title) = if let Some((aid, aname)) = album_by_track.get(track_key) {
            (Some(aid.clone()), Some(aname.clone()))
        } else if !fallback_album.is_empty() {
            (
                Some(format!("snap_album:{fallback_album}")),
                Some(fallback_album.to_owned()),
            )
        } else {
            (None, None)
        };

        out.insert(
            track_key.clone(),
            ResolvedTrackMeta {
                title,
                artist_entries,
                album_key,
                album_title,
                cover_art_uuid,
            },
        );
    }

    Ok(out)
}

fn delta_pct(current: i64, previous: i64) -> Option<f64> {
    if previous <= 0 {
        return None;
    }
    Some(((current - previous) as f64 / previous as f64) * 100.0)
}

fn compute_median_i64(values: &mut [i64]) -> i64 {
    if values.is_empty() {
        return 0;
    }
    let mid = values.len() / 2;
    let (_, median, _) = values.select_nth_unstable(mid);
    *median
}

fn partial_top_k<T, F>(list: &mut Vec<T>, k: usize, mut cmp: F)
where
    F: FnMut(&T, &T) -> std::cmp::Ordering,
{
    if k == 0 {
        list.clear();
        return;
    }
    if list.len() > k {
        list.select_nth_unstable_by(k, &mut cmp);
        list.truncate(k);
    }
    list.sort_by(cmp);
}

fn compute_iqr_i64(values: &mut [i64]) -> i64 {
    if values.len() < 2 {
        return 0;
    }
    let p25_idx = values.len() / 4;
    let p75_idx = (values.len() * 3) / 4;
    let p25 = *values.select_nth_unstable(p25_idx).1;
    let p75 = *values.select_nth_unstable(p75_idx).1;
    (p75 - p25).max(0)
}

fn build_dayparts(hourly: &[u32; 24]) -> Vec<DaypartSummary> {
    let defs = [
        ("Late Night", 0_u8, 4_u8),
        ("Morning", 5_u8, 11_u8),
        ("Afternoon", 12_u8, 16_u8),
        ("Evening", 17_u8, 20_u8),
        ("Night", 21_u8, 23_u8),
    ];
    let total: i64 = hourly.iter().map(|&c| i64::from(c)).sum();
    defs.into_iter()
        .map(|(name, start, end)| {
            let plays: i64 = (start..=end)
                .map(|h| i64::from(hourly[usize::from(h)]))
                .sum();
            let share_pct = if total > 0 {
                (plays as f64 / total as f64) * 100.0
            } else {
                0.0
            };
            DaypartSummary {
                name: name.to_owned(),
                start_hour: start,
                end_hour: end,
                plays,
                share_pct,
            }
        })
        .collect()
}

fn compute_streaks_and_gaps(sorted_dates: &[String]) -> (usize, usize, Option<String>) {
    if sorted_dates.is_empty() {
        return (0, 0, None);
    }
    let mut longest_streak = 1_usize;
    let mut current_streak = 1_usize;
    let mut best_gap_days = 0_usize;
    let mut gap_end_date: Option<String> = None;

    let parsed: Vec<NaiveDate> = sorted_dates
        .iter()
        .filter_map(|d| parse_ymd(d).ok())
        .collect();
    if parsed.is_empty() {
        return (0, 0, None);
    }

    for pair in parsed.windows(2) {
        let diff = (pair[1] - pair[0]).num_days();
        if diff == 1 {
            current_streak += 1;
            if current_streak > longest_streak {
                longest_streak = current_streak;
            }
        } else if diff > 1 {
            current_streak = 1;
            let gap = (diff - 1) as usize;
            if gap > best_gap_days {
                best_gap_days = gap;
                gap_end_date = Some(format_ymd(pair[1]));
            }
        }
    }
    (longest_streak, best_gap_days, gap_end_date)
}

struct ChartLimits {
    artists: usize,
    albums: usize,
    tracks: usize,
}

struct AlbumAcc {
    title: String,
    artist: String,
    cover_art_uuid: Option<String>,
    plays: i64,
    listened_ms: i64,
    earliest: Option<String>,
}

/// Build artist, album, and track charts along with spread metrics.
fn build_charts_and_spread(
    current_tracks: &HashMap<String, TrackAgg>,
    prev_tracks: &HashMap<String, TrackAgg>,
    meta: &HashMap<String, ResolvedTrackMeta>,
    ever_first: &HashMap<String, String>,
    current_start_date: Option<&str>,
    limits: ChartLimits,
) -> (TopChartsResponse, SpreadSummary, usize, usize) {
    // 1. Aggregate artists (M:N)
    let mut cur_artists: HashMap<String, (String, i64, i64, Option<String>)> = HashMap::new();
    let mut cur_albums: HashMap<String, AlbumAcc> = HashMap::new();

    for (tk, agg) in current_tracks {
        let first_ever = ever_first
            .get(tk)
            .cloned()
            .unwrap_or_else(|| agg.first_local_date.clone());
        let Some(m) = meta.get(tk) else { continue };

        for (akey, aname) in &m.artist_entries {
            cur_artists
                .entry(akey.clone())
                .and_modify(|e| {
                    e.1 += agg.plays;
                    e.2 += agg.listened_ms;
                    if e.3.as_deref().is_none_or(|d| first_ever.as_str() < d) {
                        e.3 = Some(first_ever.clone());
                    }
                })
                .or_insert_with(|| {
                    (
                        aname.clone(),
                        agg.plays,
                        agg.listened_ms,
                        Some(first_ever.clone()),
                    )
                });
        }

        if let (Some(alb_key), Some(alb_title)) = (&m.album_key, &m.album_title) {
            let primary_artist = m
                .artist_entries
                .first()
                .map(|(_, n)| n.clone())
                .unwrap_or_default();
            cur_albums
                .entry(alb_key.clone())
                .and_modify(|e| {
                    e.plays += agg.plays;
                    e.listened_ms += agg.listened_ms;
                    if e.cover_art_uuid.is_none() && m.cover_art_uuid.is_some() {
                        e.cover_art_uuid = m.cover_art_uuid.clone();
                    }
                    if e.earliest
                        .as_deref()
                        .is_none_or(|d| first_ever.as_str() < d)
                    {
                        e.earliest = Some(first_ever.clone());
                    }
                })
                .or_insert_with(|| AlbumAcc {
                    title: alb_title.clone(),
                    artist: primary_artist,
                    cover_art_uuid: m.cover_art_uuid.clone(),
                    plays: agg.plays,
                    listened_ms: agg.listened_ms,
                    earliest: Some(first_ever.clone()),
                });
        }
    }

    // Previous period rankings for delta calculation
    let mut prev_artist_scores: HashMap<String, (i64, i64)> = HashMap::new();
    let mut prev_album_scores: HashMap<String, (i64, i64)> = HashMap::new();
    let mut prev_track_scores: Vec<(String, i64, i64)> = Vec::new();
    for (tk, agg) in prev_tracks {
        prev_track_scores.push((tk.clone(), agg.plays, agg.listened_ms));
        if let Some(m) = meta.get(tk) {
            for (akey, _) in &m.artist_entries {
                let entry = prev_artist_scores.entry(akey.clone()).or_insert((0, 0));
                entry.0 += agg.plays;
                entry.1 += agg.listened_ms;
            }
            if let Some(alb_key) = &m.album_key {
                let entry = prev_album_scores.entry(alb_key.clone()).or_insert((0, 0));
                entry.0 += agg.plays;
                entry.1 += agg.listened_ms;
            }
        }
    }

    let prev_artist_rank = rank_map(
        prev_artist_scores
            .into_iter()
            .map(|(k, (p, ms))| (k, p, ms))
            .collect(),
    );
    let prev_album_rank = rank_map(
        prev_album_scores
            .into_iter()
            .map(|(k, (p, ms))| (k, p, ms))
            .collect(),
    );
    let prev_track_rank = rank_map(prev_track_scores);

    let unique_artists = cur_artists.len();
    let unique_albums = cur_albums.len();

    // Q4 Spread without M:N double-counting:
    // - Play spread: each track play is counted once (new if track's ever_first >= start_date).
    // - Artist spread: each distinct artist is counted once (new if artist's earliest play >= start_date).
    let mut new_plays = 0_i64;
    let mut returning_plays = 0_i64;
    let mut new_tracks = 0_usize;
    let mut returning_tracks = 0_usize;
    for (tk, agg) in current_tracks {
        let first_ever = ever_first
            .get(tk)
            .map(String::as_str)
            .unwrap_or(agg.first_local_date.as_str());
        let is_new = current_start_date.is_none_or(|start| first_ever >= start);
        if is_new {
            new_plays += agg.plays;
            new_tracks += 1;
        } else {
            returning_plays += agg.plays;
            returning_tracks += 1;
        }
    }

    let mut new_artists = 0_usize;
    let mut returning_artists = 0_usize;
    for (_, _, _, earliest) in cur_artists.values() {
        let is_new = match (current_start_date, earliest.as_deref()) {
            (Some(start), Some(d)) => d >= start,
            _ => true,
        };
        if is_new {
            new_artists += 1;
        } else {
            returning_artists += 1;
        }
    }

    let total_spread_plays = new_plays + returning_plays;
    let (new_plays_pct, returning_plays_pct) = if total_spread_plays > 0 {
        let np = (new_plays as f64 / total_spread_plays as f64) * 100.0;
        (np, 100.0 - np)
    } else {
        (0.0, 0.0)
    };

    let total_spread_artists = new_artists + returning_artists;
    let (new_artists_pct, returning_artists_pct) = if total_spread_artists > 0 {
        let na = (new_artists as f64 / total_spread_artists as f64) * 100.0;
        (na, 100.0 - na)
    } else {
        (0.0, 0.0)
    };

    let spread = SpreadSummary {
        new_plays,
        returning_plays,
        new_plays_pct,
        returning_plays_pct,
        new_tracks,
        returning_tracks,
        new_artists,
        returning_artists,
        new_artists_pct,
        returning_artists_pct,
    };

    // Partial top-K sort for artists
    let mut artist_list: Vec<_> = cur_artists.into_iter().collect();
    partial_top_k(&mut artist_list, limits.artists, |(ka, a), (kb, b)| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| ka.cmp(kb))
    });
    let artists: Vec<ArtistChartEntry> = artist_list
        .into_iter()
        .enumerate()
        .map(|(idx, (akey, (name, plays, listened_ms, earliest)))| {
            let rank = idx + 1;
            let prev_rank = prev_artist_rank.get(&akey).copied();
            let rank_delta = prev_rank.map(|pr| pr as i32 - rank as i32);
            let is_new_ever = match (current_start_date, earliest.as_deref()) {
                (Some(start), Some(d)) => d >= start,
                _ => true,
            };
            ArtistChartEntry {
                artist_key: akey,
                name,
                plays,
                listened_ms,
                rank,
                prev_rank,
                rank_delta,
                is_new_ever,
            }
        })
        .collect();

    // Partial top-K sort for albums
    let mut album_list: Vec<_> = cur_albums.into_iter().collect();
    partial_top_k(&mut album_list, limits.albums, |(ka, a), (kb, b)| {
        b.plays
            .cmp(&a.plays)
            .then_with(|| b.listened_ms.cmp(&a.listened_ms))
            .then_with(|| ka.cmp(kb))
    });
    let albums: Vec<AlbumChartEntry> = album_list
        .into_iter()
        .enumerate()
        .map(|(idx, (alb_key, acc))| {
            let rank = idx + 1;
            let prev_rank = prev_album_rank.get(&alb_key).copied();
            let rank_delta = prev_rank.map(|pr| pr as i32 - rank as i32);
            let is_new_ever = match (current_start_date, acc.earliest.as_deref()) {
                (Some(start), Some(d)) => d >= start,
                _ => true,
            };
            AlbumChartEntry {
                album_key: alb_key,
                title: acc.title,
                artist: acc.artist,
                cover_art_uuid: acc.cover_art_uuid,
                plays: acc.plays,
                listened_ms: acc.listened_ms,
                rank,
                prev_rank,
                rank_delta,
                is_new_ever,
            }
        })
        .collect();

    // Partial top-K sort for tracks
    let mut track_list: Vec<_> = current_tracks.iter().collect();
    partial_top_k(&mut track_list, limits.tracks, |(ka, a), (kb, b)| {
        b.plays
            .cmp(&a.plays)
            .then_with(|| b.listened_ms.cmp(&a.listened_ms))
            .then_with(|| ka.cmp(kb))
    });
    let tracks: Vec<TrackChartEntry> = track_list
        .into_iter()
        .enumerate()
        .map(|(idx, (tk, agg))| {
            let rank = idx + 1;
            let prev_rank = prev_track_rank.get(tk).copied();
            let rank_delta = prev_rank.map(|pr| pr as i32 - rank as i32);
            let first_ever = ever_first
                .get(tk)
                .map(String::as_str)
                .unwrap_or(agg.first_local_date.as_str());
            let is_new_ever = current_start_date.is_none_or(|start| first_ever >= start);
            let m = meta.get(tk);
            let title = m.map(|x| x.title.clone()).unwrap_or_else(|| tk.clone());
            let artist = m
                .and_then(|x| x.artist_entries.first().map(|(_, n)| n.clone()))
                .unwrap_or_default();
            let album = m.and_then(|x| x.album_title.clone()).unwrap_or_default();
            let cover_art_uuid = m.and_then(|x| x.cover_art_uuid.clone());
            TrackChartEntry {
                track_key: tk.clone(),
                title,
                artist,
                album,
                cover_art_uuid,
                plays: agg.plays,
                listened_ms: agg.listened_ms,
                rank,
                prev_rank,
                rank_delta,
                is_new_ever,
            }
        })
        .collect();

    (
        TopChartsResponse {
            artists,
            albums,
            tracks,
        },
        spread,
        unique_artists,
        unique_albums,
    )
}

fn rank_map(mut rows: Vec<(String, i64, i64)>) -> HashMap<String, usize> {
    rows.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    rows.into_iter()
        .enumerate()
        .map(|(idx, (k, _, _))| (k, idx + 1))
        .collect()
}

/// Q1: Available years/months jump list for navigation.
pub async fn query_jump_list(db: &DatabaseConnection) -> Result<JumpListResponse> {
    drain_dirty_dates_for_range(db, None, None).await?;

    let rows: Vec<(String, i32, i32, i32, i64)> = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalDate)
        .column(history_daily_rollups::Column::LocalYear)
        .column(history_daily_rollups::Column::LocalMonth)
        .column(history_daily_rollups::Column::Plays)
        .column(history_daily_rollups::Column::ListenedMs)
        .order_by_asc(history_daily_rollups::Column::LocalDate)
        .into_tuple()
        .all(db)
        .await?;

    let earliest_date = rows.first().map(|r| r.0.clone());
    let latest_date = rows.last().map(|r| r.0.clone());

    let mut by_year: BTreeMap<i32, (BTreeSet<u8>, i64, i64)> = BTreeMap::new();
    let mut total_plays = 0_i64;
    for (_, local_year, local_month, plays, listened_ms) in rows {
        total_plays += i64::from(plays);
        let entry = by_year
            .entry(local_year)
            .or_insert_with(|| (BTreeSet::new(), 0, 0));
        entry.0.insert(local_month as u8);
        entry.1 += i64::from(plays);
        entry.2 += listened_ms;
    }

    let years = by_year
        .into_iter()
        .rev()
        .map(|(year, (months, plays, listened_ms))| JumpListYear {
            year,
            months: months.into_iter().collect(),
            plays,
            listened_ms,
        })
        .collect();

    Ok(JumpListResponse {
        years,
        earliest_date,
        latest_date,
        total_plays,
    })
}

/// Q2 + Q3 + Q4: Overview core KPIs, top charts preview, and new-vs-returning spread.
/// Executes separate range queries for current and previous periods (no `OR` scan).
pub async fn query_overview_core(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<OverviewCoreResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let (plays, listened_ms, completed_plays, skipped_plays, partial_plays, active_days) =
        load_daily_kpi_totals(db, resolved.current.as_ref()).await?;
    let (prev_plays, prev_listened_ms) = match resolved.previous.as_ref() {
        Some(prev) => {
            let (p, ms, _, _, _, _) = load_daily_kpi_totals(db, Some(prev)).await?;
            (p, ms)
        }
        None => (0, 0),
    };

    let cur_tracks = aggregate_tracks_hybrid(db, resolved.current.as_ref()).await?;
    let prev_tracks = match resolved.previous.as_ref() {
        Some(prev) => aggregate_tracks_hybrid(db, Some(prev)).await?,
        None => HashMap::new(),
    };

    let meta = resolve_track_metadata_union(
        db,
        &cur_tracks,
        (!prev_tracks.is_empty()).then_some(&prev_tracks),
    )
    .await?;
    let current_start = resolved.current.as_ref().map(|r| r.start_date.as_str());
    let ever_first = if current_start.is_some() {
        let cur_keys: Vec<String> = cur_tracks.keys().cloned().collect();
        fetch_ever_first_dates(db, &cur_keys).await?
    } else {
        HashMap::new()
    };
    let (charts, spread, unique_artists, unique_albums) = build_charts_and_spread(
        &cur_tracks,
        &prev_tracks,
        &meta,
        &ever_first,
        current_start,
        ChartLimits {
            artists: 5,
            albums: 5,
            tracks: 5,
        },
    );

    Ok(OverviewCoreResponse {
        resolved_range: resolved,
        plays,
        listened_ms,
        completed_plays,
        skipped_plays,
        partial_plays,
        active_days,
        unique_tracks: cur_tracks.len(),
        unique_artists,
        unique_albums,
        prev_plays,
        prev_listened_ms,
        plays_delta_pct: delta_pct(plays, prev_plays),
        listened_ms_delta_pct: delta_pct(listened_ms, prev_listened_ms),
        top_artists: charts.artists,
        top_albums: charts.albums,
        top_tracks: charts.tracks,
        spread,
    })
}

/// Q5/Q7/Q8/Q9 lazy summary cards for Overview.
pub async fn query_overview_lazy(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<OverviewLazyResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let daily = load_daily_rollups(db, resolved.current.as_ref()).await?;
    let dates: Vec<String> = daily.iter().map(|r| r.local_date.clone()).collect();
    let (longest_streak, _, _) = compute_streaks_and_gaps(&dates);

    let mut hourly_plays = [0_u32; 24];
    let mut source_totals = [(0_u64, 0_u64); 7];
    let mut total_plays = 0_i64;
    let mut total_completed = 0_i64;
    let mut total_skipped = 0_i64;

    for row in &daily {
        total_plays += i64::from(row.plays);
        total_completed += i64::from(row.completed_plays);
        total_skipped += i64::from(row.skipped_plays);
        let h = decode_hourly_plays(&row.hourly_plays_blob);
        for (i, &c) in h.iter().enumerate() {
            hourly_plays[i] = hourly_plays[i].saturating_add(c);
        }
        let s = decode_source_counts(&row.source_counts_blob);
        for (i, &(p, c)) in s.iter().enumerate() {
            source_totals[i].0 += u64::from(p);
            source_totals[i].1 += u64::from(c);
        }
    }

    let peak_hour = hourly_plays
        .iter()
        .enumerate()
        .max_by(|(ha, ca), (hb, cb)| ca.cmp(cb).then_with(|| hb.cmp(ha)))
        .map(|(h, _)| h as u8)
        .unwrap_or(0);
    let dayparts = build_dayparts(&hourly_plays);

    let top_source_context = PlaySourceContext::ALL
        .iter()
        .copied()
        .max_by_key(|ctx| source_totals[ctx.index()].0)
        .unwrap_or(PlaySourceContext::Unknown);

    let tracks = aggregate_track_plays_hybrid(db, resolved.current.as_ref()).await?;
    let sound_world_shares = aggregate_sound_worlds_plays(db, &tracks).await?;

    let mut skipped_ms = query_skipped_durations(db, resolved.current.as_ref()).await?;
    let median_skip_ms = compute_median_i64(&mut skipped_ms);

    let completion_rate = if total_plays > 0 {
        (total_completed as f64 / total_plays as f64) * 100.0
    } else {
        0.0
    };
    let skip_rate = if total_plays > 0 {
        (total_skipped as f64 / total_plays as f64) * 100.0
    } else {
        0.0
    };

    Ok(OverviewLazyResponse {
        active_days: daily.len(),
        longest_streak,
        hourly_plays,
        peak_hour,
        dayparts,
        sound_world_shares,
        completion_rate,
        skip_rate,
        median_skip_ms,
        top_source_context,
    })
}

/// Q6: Deep Activity page (7x24 heatmap, weekdays vs weekends, Top 7 Longest Sessions + median).
pub async fn query_deep_activity(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<ActivityResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let daily = load_daily_rollups(db, resolved.current.as_ref()).await?;
    let mut heatmap = [[0_u32; 24]; 7];
    let mut weekday_plays = 0_i64;
    let mut weekend_plays = 0_i64;
    let mut weekday_listened_ms = 0_i64;
    let mut weekend_listened_ms = 0_i64;

    for row in &daily {
        let dow = (row.local_dow.clamp(0, 6)) as usize;
        let hourly = decode_hourly_plays(&row.hourly_plays_blob);
        for (h, &cnt) in hourly.iter().enumerate() {
            heatmap[dow][h] = heatmap[dow][h].saturating_add(cnt);
        }
        if dow < 5 {
            weekday_plays += i64::from(row.plays);
            weekday_listened_ms += row.listened_ms;
        } else {
            weekend_plays += i64::from(row.plays);
            weekend_listened_ms += row.listened_ms;
        }
    }

    // Query only `listened_ms` (hits covering index `idx_hs_date_duration` with zero table lookups
    // and zero temp B-tree) for session count and median duration.
    let mut dur_query = history_sessions::Entity::find()
        .select_only()
        .column(history_sessions::Column::ListenedMs);
    if let Some(r) = resolved.current.as_ref() {
        dur_query = dur_query
            .filter(history_sessions::Column::LocalDate.gte(&r.start_date))
            .filter(history_sessions::Column::LocalDate.lte(&r.end_date));
    }
    let mut durations: Vec<i64> = dur_query.into_tuple().all(db).await?;
    let total_sessions = durations.len();
    let median_session_ms = compute_median_i64(&mut durations);

    // Fetch only the top 7 longest sessions instead of materializing all sessions.
    let mut top_sess_query = history_sessions::Entity::find();
    if let Some(r) = resolved.current.as_ref() {
        top_sess_query = top_sess_query
            .filter(history_sessions::Column::LocalDate.gte(&r.start_date))
            .filter(history_sessions::Column::LocalDate.lte(&r.end_date));
    }
    let top_sessions = top_sess_query
        .order_by_desc(history_sessions::Column::ListenedMs)
        .limit(7)
        .all(db)
        .await?;
    let top_sids: Vec<String> = top_sessions.iter().map(|s| s.session_id.clone()).collect();
    let mut segs_by_sid: HashMap<String, Vec<SessionSegment>> = HashMap::new();

    if !top_sids.is_empty() {
        let events = playback_history_events::Entity::find()
            .filter(playback_history_events::Column::SessionId.is_in(top_sids))
            .order_by_asc(playback_history_events::Column::StartedAt)
            .all(db)
            .await?;
        for ev in events {
            segs_by_sid
                .entry(ev.session_id)
                .or_default()
                .push(SessionSegment {
                    track_key: ev.track_key,
                    title: ev.snap_title,
                    artist: ev.snap_artist,
                    started_at: ev.started_at,
                    listened_ms: ev.listened_ms,
                    outcome: PlayOutcome::from_str_lossy(&ev.outcome),
                });
        }
    }

    let longest_sessions = top_sessions
        .into_iter()
        .map(|s| {
            let segments = segs_by_sid.remove(&s.session_id).unwrap_or_default();
            SessionSummary {
                session_id: s.session_id,
                device_id: s.device_id,
                local_date: s.local_date,
                started_at: s.started_at,
                ended_at: s.ended_at,
                plays: s.plays,
                listened_ms: s.listened_ms,
                skipped_plays: s.skipped_plays,
                segments,
            }
        })
        .collect();

    Ok(ActivityResponse {
        heatmap_7x24: heatmap,
        weekday_plays,
        weekend_plays,
        weekday_listened_ms,
        weekend_listened_ms,
        total_sessions,
        median_session_ms,
        longest_sessions,
    })
}

/// Q3: Deep Top Charts page (Top 80 Artists M:N + fallback, Top 9 Albums, Top 12 Tracks).
pub async fn query_deep_top_charts(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<TopChartsResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let cur_tracks = aggregate_tracks_hybrid(db, resolved.current.as_ref()).await?;
    let prev_tracks = match resolved.previous.as_ref() {
        Some(prev) => aggregate_tracks_hybrid(db, Some(prev)).await?,
        None => HashMap::new(),
    };

    let meta = resolve_track_metadata_union(
        db,
        &cur_tracks,
        (!prev_tracks.is_empty()).then_some(&prev_tracks),
    )
    .await?;
    let current_start = resolved.current.as_ref().map(|r| r.start_date.as_str());
    let ever_first = if current_start.is_some() {
        let cur_keys: Vec<String> = cur_tracks.keys().cloned().collect();
        fetch_ever_first_dates(db, &cur_keys).await?
    } else {
        HashMap::new()
    };
    let (charts, _, _, _) = build_charts_and_spread(
        &cur_tracks,
        &prev_tracks,
        &meta,
        &ever_first,
        current_start,
        ChartLimits {
            artists: 80,
            albums: 9,
            tracks: 12,
        },
    );
    Ok(charts)
}

/// Q5: Deep Calendar page (streaks, gaps, 4 quantiles, Top 9 Biggest Days, Selected Day detail).
pub async fn query_deep_calendar(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    selected_date: Option<&str>,
) -> Result<CalendarResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;
    if let Some(d) = selected_date {
        parse_ymd(d)?;
        drain_dirty_dates_for_range(db, Some(d), Some(d)).await?;
    }

    #[derive(Debug, FromQueryResult)]
    struct CalendarDailyRow {
        local_date: String,
        plays: i32,
        listened_ms: i64,
        top_track_key: Option<String>,
        top_album_uuid: Option<String>,
    }

    // Project only calendar columns without reading BLOBs.
    let mut cal_q = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalDate)
        .column(history_daily_rollups::Column::Plays)
        .column(history_daily_rollups::Column::ListenedMs)
        .column(history_daily_rollups::Column::TopTrackKey)
        .column(history_daily_rollups::Column::TopAlbumUuid);
    if let Some(r) = resolved.current.as_ref() {
        cal_q = cal_q
            .filter(history_daily_rollups::Column::LocalDate.gte(&r.start_date))
            .filter(history_daily_rollups::Column::LocalDate.lte(&r.end_date));
    }
    let daily = cal_q
        .order_by_asc(history_daily_rollups::Column::LocalDate)
        .into_model::<CalendarDailyRow>()
        .all(db)
        .await?;
    let dates: Vec<String> = daily.iter().map(|r| r.local_date.clone()).collect();
    let (longest_streak, best_gap_days, gap_end_date) = compute_streaks_and_gaps(&dates);

    let mut play_counts: Vec<u32> = daily.iter().map(|r| r.plays.max(0) as u32).collect();
    play_counts.sort_unstable();
    let quantiles = if play_counts.is_empty() {
        [0, 0, 0, 0]
    } else {
        let len = play_counts.len();
        [
            play_counts[len / 4],
            play_counts[len / 2],
            play_counts[(len * 3) / 4],
            play_counts[len - 1],
        ]
    };

    let days: Vec<CalendarDayCell> = daily
        .iter()
        .map(|r| {
            let p = r.plays.max(0) as u32;
            let q = if p == 0 {
                0
            } else if p <= quantiles[0] {
                1
            } else if p <= quantiles[1] {
                2
            } else if p <= quantiles[2] {
                3
            } else {
                4
            };
            CalendarDayCell {
                local_date: r.local_date.clone(),
                plays: r.plays,
                listened_ms: r.listened_ms,
                quantile: q,
            }
        })
        .collect();

    let mut biggest_idx: Vec<usize> = (0..daily.len()).collect();
    partial_top_k(&mut biggest_idx, 9, |&ia, &ib| {
        let a = &daily[ia];
        let b = &daily[ib];
        b.plays
            .cmp(&a.plays)
            .then_with(|| b.listened_ms.cmp(&a.listened_ms))
            .then_with(|| b.local_date.cmp(&a.local_date))
    });
    let biggest_days: Vec<BiggestDayEntry> = biggest_idx
        .into_iter()
        .map(|idx| {
            let r = &daily[idx];
            BiggestDayEntry {
                local_date: r.local_date.clone(),
                plays: r.plays,
                listened_ms: r.listened_ms,
                top_track_key: r.top_track_key.clone(),
                top_album_uuid: r.top_album_uuid.clone(),
            }
        })
        .collect();

    let selected_day = if let Some(sel_date) = selected_date {
        let rollup_opt = history_daily_rollups::Entity::find_by_id(sel_date.to_owned())
            .one(db)
            .await?;
        let events = playback_history_events::Entity::find()
            .filter(playback_history_events::Column::LocalDate.eq(sel_date))
            .order_by_asc(playback_history_events::Column::StartedAt)
            .all(db)
            .await?;

        let (plays, listened_ms, hourly_plays) = match rollup_opt {
            Some(r) => (
                r.plays,
                r.listened_ms,
                decode_hourly_plays(&r.hourly_plays_blob),
            ),
            None => (0, 0, [0_u32; 24]),
        };

        Some(SelectedDayDetail {
            local_date: sel_date.to_owned(),
            plays,
            listened_ms,
            hourly_plays,
            events: events
                .into_iter()
                .map(|ev| DayEventEntry {
                    event_uuid: ev.event_uuid,
                    track_key: ev.track_key,
                    title: ev.snap_title,
                    artist: ev.snap_artist,
                    album: ev.snap_album,
                    started_at: ev.started_at,
                    listened_ms: ev.listened_ms,
                    outcome: PlayOutcome::from_str_lossy(&ev.outcome),
                    source_context: PlaySourceContext::from_str_lossy(&ev.source_context),
                })
                .collect(),
        })
    } else {
        None
    };

    Ok(CalendarResponse {
        active_days: daily.len(),
        longest_streak,
        best_gap_days,
        gap_end_date,
        quantiles,
        days,
        biggest_days,
        selected_day,
    })
}

#[derive(Debug, FromQueryResult)]
struct HourTrackCountRow {
    track_key: String,
    plays: i64,
}

#[derive(Debug, FromQueryResult)]
struct ToneCoveringRow {
    file_id: i32,
    analysis_version: i32,
    bpm: f64,
    tones_json: String,
}

/// Q7: Deep Clock page (24h dial, 5 Dayparts, Selected Hour 6-D Tone & BPM via covering indexes).
pub async fn query_deep_clock(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    selected_hour: Option<u8>,
) -> Result<ClockResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let daily = load_daily_rollups(db, resolved.current.as_ref()).await?;
    let mut hourly_plays = [0_u32; 24];
    for row in &daily {
        let h = decode_hourly_plays(&row.hourly_plays_blob);
        for (i, &c) in h.iter().enumerate() {
            hourly_plays[i] = hourly_plays[i].saturating_add(c);
        }
    }
    let dayparts = build_dayparts(&hourly_plays);

    let selected_hour_detail = if let Some(hour) = selected_hour.filter(|&h| h < 24) {
        // Uses covering index `idx_phe_hour_date_track` (local_hour, local_date, track_key).
        let mut q = playback_history_events::Entity::find()
            .select_only()
            .column(playback_history_events::Column::TrackKey)
            .expr_as(
                Func::count(Expr::col(playback_history_events::Column::TrackKey)),
                "plays",
            )
            .filter(playback_history_events::Column::LocalHour.eq(i32::from(hour)));
        if let Some(r) = resolved.current.as_ref() {
            q = q
                .filter(playback_history_events::Column::LocalDate.gte(&r.start_date))
                .filter(playback_history_events::Column::LocalDate.lte(&r.end_date));
        }
        let hour_rows = q
            .group_by(playback_history_events::Column::TrackKey)
            .into_model::<HourTrackCountRow>()
            .all(db)
            .await?;

        let total_hour_plays: i64 = hour_rows.iter().map(|r| r.plays).sum();
        let track_keys: Vec<String> = hour_rows.iter().map(|r| r.track_key.clone()).collect();

        // Map track_key -> file_id
        let mut uuid_to_fid: HashMap<String, i32> = HashMap::new();
        for chunk in track_keys.chunks(SQLITE_IN_CHUNK) {
            let files: Vec<(i32, String)> = media_files::Entity::find()
                .select_only()
                .column(media_files::Column::Id)
                .column(media_files::Column::SourceUuid)
                .filter(media_files::Column::SourceUuid.is_in(chunk.iter().cloned()))
                .into_tuple()
                .all(db)
                .await?;
            for (fid, uuid) in files {
                uuid_to_fid.insert(uuid, fid);
            }
        }

        // Query semantic tone via covering index `idx_mast_file_ver_tone`
        // (file_id, analysis_version, bpm, tones_json).
        let fids: Vec<i32> = uuid_to_fid.values().copied().collect();
        let mut best_tone_by_fid: HashMap<i32, (i32, f64, String)> = HashMap::new();
        for chunk in fids.chunks(SQLITE_IN_CHUNK) {
            let tones = media_analysis_semantic_tone::Entity::find()
                .select_only()
                .column(media_analysis_semantic_tone::Column::FileId)
                .column(media_analysis_semantic_tone::Column::AnalysisVersion)
                .column(media_analysis_semantic_tone::Column::Bpm)
                .column(media_analysis_semantic_tone::Column::TonesJson)
                .filter(media_analysis_semantic_tone::Column::FileId.is_in(chunk.iter().copied()))
                .into_model::<ToneCoveringRow>()
                .all(db)
                .await?;
            for t in tones {
                best_tone_by_fid
                    .entry(t.file_id)
                    .and_modify(|cur| {
                        if t.analysis_version >= cur.0 {
                            *cur = (t.analysis_version, t.bpm, t.tones_json.clone());
                        }
                    })
                    .or_insert((t.analysis_version, t.bpm, t.tones_json));
            }
        }

        #[derive(Deserialize)]
        struct ToneJson {
            #[serde(default)]
            valence: f64,
            #[serde(default)]
            arousal: f64,
            #[serde(default)]
            energy: f64,
            #[serde(default)]
            danceability: f64,
            #[serde(default)]
            acousticness: f64,
            #[serde(default)]
            instrumentalness: f64,
        }

        let mut sums = [0.0_f64; 6];
        let mut bpm_sum = 0.0_f64;
        let mut analyzed_plays = 0_i64;

        for hr in &hour_rows {
            if let Some(&fid) = uuid_to_fid.get(&hr.track_key)
                && let Some((_, bpm, json)) = best_tone_by_fid.get(&fid)
                && bpm.is_finite()
                && let Ok(parsed) = serde_json::from_str::<ToneJson>(json)
                && parsed.valence.is_finite()
                && parsed.arousal.is_finite()
                && parsed.energy.is_finite()
                && parsed.danceability.is_finite()
                && parsed.acousticness.is_finite()
                && parsed.instrumentalness.is_finite()
            {
                let weight = hr.plays as f64;
                sums[0] += parsed.valence * weight;
                sums[1] += parsed.arousal * weight;
                sums[2] += parsed.energy * weight;
                sums[3] += parsed.danceability * weight;
                sums[4] += parsed.acousticness * weight;
                sums[5] += parsed.instrumentalness * weight;
                bpm_sum += bpm * weight;
                analyzed_plays += hr.plays;
            }
        }

        let denom = if analyzed_plays > 0 {
            analyzed_plays as f64
        } else {
            1.0
        };
        let tone_profile = ToneProfile6D {
            valence: sums[0] / denom,
            arousal: sums[1] / denom,
            energy: sums[2] / denom,
            danceability: sums[3] / denom,
            acousticness: sums[4] / denom,
            instrumentalness: sums[5] / denom,
            avg_bpm: bpm_sum / denom,
            analyzed_plays,
        };

        let mut sorted_hour_rows = hour_rows;
        partial_top_k(&mut sorted_hour_rows, 8, |a, b| {
            b.plays
                .cmp(&a.plays)
                .then_with(|| a.track_key.cmp(&b.track_key))
        });
        let top_keys: Vec<String> = sorted_hour_rows
            .iter()
            .map(|r| r.track_key.clone())
            .collect();
        let top_agg: HashMap<String, TrackAgg> = sorted_hour_rows
            .iter()
            .map(|r| {
                (
                    r.track_key.clone(),
                    TrackAgg {
                        plays: r.plays,
                        listened_ms: 0,
                        completed_plays: 0,
                        skipped_plays: 0,
                        first_local_date: String::new(),
                        latest_ts: String::new(),
                        latest_monthly_ym: None,
                        snap_title: String::new(),
                        snap_artist: String::new(),
                        snap_album: String::new(),
                    },
                )
            })
            .collect();
        let meta = resolve_track_metadata(db, &top_agg).await?;

        let top_tracks = top_keys
            .into_iter()
            .enumerate()
            .map(|(idx, tk)| {
                let plays = top_agg.get(&tk).map(|a| a.plays).unwrap_or(0);
                let m = meta.get(&tk);
                TrackChartEntry {
                    track_key: tk.clone(),
                    title: m.map(|x| x.title.clone()).unwrap_or(tk),
                    artist: m
                        .and_then(|x| x.artist_entries.first().map(|(_, n)| n.clone()))
                        .unwrap_or_default(),
                    album: m.and_then(|x| x.album_title.clone()).unwrap_or_default(),
                    cover_art_uuid: m.and_then(|x| x.cover_art_uuid.clone()),
                    plays,
                    listened_ms: 0,
                    rank: idx + 1,
                    prev_rank: None,
                    rank_delta: None,
                    is_new_ever: false,
                }
            })
            .collect();

        Some(SelectedHourDetail {
            hour,
            plays: total_hour_plays,
            tone_profile,
            top_tracks,
        })
    } else {
        None
    };

    Ok(ClockResponse {
        hourly_plays,
        dayparts,
        selected_hour: selected_hour_detail,
    })
}

async fn fetch_track_sectors(
    db: &DatabaseConnection,
    keys: &[String],
) -> Result<HashMap<String, String>> {
    // Uses covering index `idx_msmc_track_sector` (track_uuid, sector_id).
    let mut track_to_sector: HashMap<String, String> = HashMap::new();
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        let rows: Vec<(String, String)> = media_semantic_map_coords::Entity::find()
            .select_only()
            .column(media_semantic_map_coords::Column::TrackUuid)
            .column(media_semantic_map_coords::Column::SectorId)
            .filter(media_semantic_map_coords::Column::TrackUuid.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(db)
            .await?;
        for (uuid, sector) in rows {
            track_to_sector.insert(uuid, sector);
        }
    }
    Ok(track_to_sector)
}

fn aggregate_sound_worlds_plays_with_map(
    tracks: &HashMap<String, TrackPlayAgg>,
    track_to_sector: &HashMap<String, String>,
) -> Vec<SoundWorldShare> {
    let mut by_sector: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    let mut total_plays = 0_i64;
    for (tk, agg) in tracks {
        if let Some(sector) = track_to_sector.get(tk) {
            let entry = by_sector.entry(sector.clone()).or_insert((0, 0));
            entry.0 += agg.plays;
            entry.1 += agg.listened_ms;
            total_plays += agg.plays;
        }
    }

    let mut shares: Vec<SoundWorldShare> = by_sector
        .into_iter()
        .map(|(sector_id, (plays, listened_ms))| SoundWorldShare {
            sector_id,
            plays,
            listened_ms,
            share_pct: if total_plays > 0 {
                (plays as f64 / total_plays as f64) * 100.0
            } else {
                0.0
            },
        })
        .collect();
    shares.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then_with(|| a.sector_id.cmp(&b.sector_id))
    });
    shares.truncate(6);
    shares
}

async fn aggregate_sound_worlds_plays(
    db: &DatabaseConnection,
    tracks: &HashMap<String, TrackPlayAgg>,
) -> Result<Vec<SoundWorldShare>> {
    let keys: Vec<String> = tracks.keys().cloned().collect();
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let track_to_sector = fetch_track_sectors(db, &keys).await?;
    Ok(aggregate_sound_worlds_plays_with_map(
        tracks,
        &track_to_sector,
    ))
}

#[derive(Debug, FromQueryResult)]
struct SoundWorldBucketRow {
    year_month: String,
    sector_id: String,
    plays: i64,
    listened_ms: i64,
}

/// Q8: Deep Taste page (6 Sound Worlds x time buckets, 4 Seasons, Release Years 1970..=current).
pub async fn query_deep_taste(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<TasteResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let tracks = aggregate_track_plays_hybrid(db, resolved.current.as_ref()).await?;
    let sound_worlds = aggregate_sound_worlds_plays(db, &tracks).await?;

    // Sound Worlds x monthly time buckets using hybrid interior-month + boundary-day split
    // so partial-month PeriodScopes never leak out-of-range plays.
    let mut bucket_map: BTreeMap<String, HashMap<String, (i64, i64)>> = BTreeMap::new();
    let query_monthly_sw = |ym_bounds: Option<(&str, &str)>| {
        let mut sw_q = history_monthly_track_rollups::Entity::find()
            .select_only()
            .column(history_monthly_track_rollups::Column::YearMonth)
            .column_as(
                Expr::col((
                    media_semantic_map_coords::Entity,
                    media_semantic_map_coords::Column::SectorId,
                )),
                "sector_id",
            )
            .expr_as(
                Func::sum(Expr::col((
                    history_monthly_track_rollups::Entity,
                    history_monthly_track_rollups::Column::Plays,
                ))),
                "plays",
            )
            .expr_as(
                Func::sum(Expr::col((
                    history_monthly_track_rollups::Entity,
                    history_monthly_track_rollups::Column::ListenedMs,
                ))),
                "listened_ms",
            )
            .join(
                JoinType::InnerJoin,
                history_monthly_track_rollups::Entity::belongs_to(
                    media_semantic_map_coords::Entity,
                )
                .from(history_monthly_track_rollups::Column::TrackKey)
                .to(media_semantic_map_coords::Column::TrackUuid)
                .into(),
            );
        if let Some((ym_start, ym_end)) = ym_bounds {
            sw_q = sw_q
                .filter(history_monthly_track_rollups::Column::YearMonth.gte(ym_start))
                .filter(history_monthly_track_rollups::Column::YearMonth.lte(ym_end));
        }
        sw_q.group_by(history_monthly_track_rollups::Column::YearMonth)
            .group_by(Expr::col((
                media_semantic_map_coords::Entity,
                media_semantic_map_coords::Column::SectorId,
            )))
            .into_model::<SoundWorldBucketRow>()
    };

    match resolved.current.as_ref() {
        None => {
            let sw_rows = query_monthly_sw(None).all(db).await?;
            for row in sw_rows {
                let entry = bucket_map
                    .entry(row.year_month)
                    .or_default()
                    .entry(row.sector_id)
                    .or_insert((0, 0));
                entry.0 += row.plays;
                entry.1 += row.listened_ms;
            }
        }
        Some(r) => {
            let HybridRangeParts {
                interior,
                boundaries,
            } = split_hybrid_range(r)?;
            if let Some((ym_start, ym_end)) = interior {
                let sw_rows = query_monthly_sw(Some((&ym_start, &ym_end))).all(db).await?;
                for row in sw_rows {
                    let entry = bucket_map
                        .entry(row.year_month)
                        .or_default()
                        .entry(row.sector_id)
                        .or_insert((0, 0));
                    entry.0 += row.plays;
                    entry.1 += row.listened_ms;
                }
            }
            for b in boundaries {
                let b_ym = b.start_date[..7].to_owned();
                let b_rows: Vec<(String, i64, i64)> = playback_history_events::Entity::find()
                    .select_only()
                    .column_as(
                        Expr::col((
                            media_semantic_map_coords::Entity,
                            media_semantic_map_coords::Column::SectorId,
                        )),
                        "sector_id",
                    )
                    .expr_as(
                        Func::count(Expr::col((
                            playback_history_events::Entity,
                            playback_history_events::Column::Id,
                        ))),
                        "plays",
                    )
                    .expr_as(
                        Func::sum(Expr::col((
                            playback_history_events::Entity,
                            playback_history_events::Column::ListenedMs,
                        ))),
                        "listened_ms",
                    )
                    .join(
                        JoinType::InnerJoin,
                        playback_history_events::Entity::belongs_to(
                            media_semantic_map_coords::Entity,
                        )
                        .from(playback_history_events::Column::TrackKey)
                        .to(media_semantic_map_coords::Column::TrackUuid)
                        .into(),
                    )
                    .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                    .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                    .group_by(Expr::col((
                        media_semantic_map_coords::Entity,
                        media_semantic_map_coords::Column::SectorId,
                    )))
                    .into_tuple()
                    .all(db)
                    .await?;
                for (sector_id, plays, listened_ms) in b_rows {
                    let entry = bucket_map
                        .entry(b_ym.clone())
                        .or_default()
                        .entry(sector_id)
                        .or_insert((0, 0));
                    entry.0 += plays;
                    entry.1 += listened_ms;
                }
            }
        }
    }

    let sound_world_timeline = bucket_map
        .into_iter()
        .map(|(bucket_label, entries)| {
            let total: i64 = entries.values().map(|(p, _)| *p).sum();
            let mut sectors: Vec<SoundWorldShare> = entries
                .into_iter()
                .map(|(sector_id, (plays, listened_ms))| SoundWorldShare {
                    sector_id,
                    plays,
                    listened_ms,
                    share_pct: if total > 0 {
                        (plays as f64 / total as f64) * 100.0
                    } else {
                        0.0
                    },
                })
                .collect();
            sectors.sort_by(|a, b| {
                b.plays
                    .cmp(&a.plays)
                    .then_with(|| a.sector_id.cmp(&b.sector_id))
            });
            sectors.truncate(6);
            SoundWorldTimeBucket {
                bucket_label,
                sectors,
            }
        })
        .collect();

    // 4 Seasons from daily rollups (projected without BLOB columns)
    let mut daily_q = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalMonth)
        .column(history_daily_rollups::Column::Plays)
        .column(history_daily_rollups::Column::ListenedMs);
    if let Some(r) = resolved.current.as_ref() {
        daily_q = daily_q
            .filter(history_daily_rollups::Column::LocalDate.gte(&r.start_date))
            .filter(history_daily_rollups::Column::LocalDate.lte(&r.end_date));
    }
    let daily: Vec<(i32, i32, i64)> = daily_q.into_tuple().all(db).await?;
    let mut season_totals = [(0_i64, 0_i64); 4]; // Spring, Summer, Autumn, Winter
    for (local_month, plays, listened_ms) in daily {
        let idx = match local_month {
            3..=5 => 0,
            6..=8 => 1,
            9..=11 => 2,
            _ => 3,
        };
        season_totals[idx].0 += i64::from(plays);
        season_totals[idx].1 += listened_ms;
    }
    let season_names = ["Spring", "Summer", "Autumn", "Winter"];
    let seasons = season_names
        .iter()
        .enumerate()
        .map(|(idx, name)| SeasonSummary {
            season: (*name).to_owned(),
            plays: season_totals[idx].0,
            listened_ms: season_totals[idx].1,
        })
        .collect();

    // Release Years (1970..=current_year) pre-aggregated by track_key
    let current_year = today_local_date.year();
    let track_keys: Vec<String> = tracks.keys().cloned().collect();
    let mut fid_to_uuid: HashMap<i32, String> = HashMap::new();
    for chunk in track_keys.chunks(SQLITE_IN_CHUNK) {
        let files: Vec<(i32, String)> = media_files::Entity::find()
            .select_only()
            .column(media_files::Column::Id)
            .column(media_files::Column::SourceUuid)
            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(db)
            .await?;
        for (fid, uuid) in files {
            fid_to_uuid.insert(fid, uuid);
        }
    }
    let fids: Vec<i32> = fid_to_uuid.keys().copied().collect();
    let mut by_release_year: BTreeMap<i32, (i64, usize)> = BTreeMap::new();
    for chunk in fids.chunks(SQLITE_IN_CHUNK) {
        let rows: Vec<(i32, Option<String>, Option<String>)> =
            music_metadata::audio::Entity::find()
                .select_only()
                .column(music_metadata::audio::Column::FileId)
                .column(music_metadata::audio::Column::OriginalReleaseDate)
                .column(music_metadata::audio::Column::ReleaseDate)
                .filter(music_metadata::audio::Column::FileId.is_in(chunk.iter().copied()))
                .into_tuple()
                .all(db)
                .await?;
        for (fid, orig_date, rel_date) in rows {
            let year_opt = orig_date
                .as_deref()
                .and_then(extract_year)
                .or_else(|| rel_date.as_deref().and_then(extract_year));
            if let Some(year) = year_opt
                && (1970..=current_year).contains(&year)
                && let Some(uuid) = fid_to_uuid.get(&fid)
                && let Some(agg) = tracks.get(uuid)
            {
                let entry = by_release_year.entry(year).or_insert((0, 0));
                entry.0 += agg.plays;
                entry.1 += 1;
            }
        }
    }

    let release_years = by_release_year
        .into_iter()
        .map(|(release_year, (plays, unique_tracks))| ReleaseYearBucket {
            release_year,
            plays,
            unique_tracks,
        })
        .collect();

    Ok(TasteResponse {
        sound_worlds,
        sound_world_timeline,
        seasons,
        release_years,
    })
}

fn extract_year(date_str: &str) -> Option<i32> {
    if date_str.len() < 4 {
        return None;
    }
    date_str[..4].parse::<i32>().ok()
}

/// Query `listened_ms` for skipped events using covering partial index `idx_phe_skipped_date`.
async fn query_skipped_durations(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<Vec<i64>> {
    let mut q = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::ListenedMs)
        .filter(playback_history_events::Column::Outcome.eq("skipped"));
    if let Some(r) = range {
        q = q
            .filter(playback_history_events::Column::LocalDate.gte(&r.start_date))
            .filter(playback_history_events::Column::LocalDate.lte(&r.end_date));
    }
    Ok(q.into_tuple().all(db).await?)
}

/// Q9: Deep Habits page (outcomes, sourceWords, 36x5s skipRoute, medianSkip, skipStretch, Cover-to-Cover albums).
pub async fn query_deep_habits(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<HabitsResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let daily = load_daily_rollups(db, resolved.current.as_ref()).await?;
    let mut played_through = 0_i64;
    let mut partial = 0_i64;
    let mut skipped = 0_i64;
    let mut source_totals = [(0_i64, 0_i64); 7];

    for row in &daily {
        played_through += i64::from(row.completed_plays);
        partial += i64::from(row.partial_plays);
        skipped += i64::from(row.skipped_plays);
        let decoded = decode_source_counts(&row.source_counts_blob);
        for (idx, &(p, c)) in decoded.iter().enumerate() {
            source_totals[idx].0 += i64::from(p);
            source_totals[idx].1 += i64::from(c);
        }
    }

    let total = played_through + partial + skipped;
    let completion_rate = if total > 0 {
        (played_through as f64 / total as f64) * 100.0
    } else {
        0.0
    };
    let skip_rate = if total > 0 {
        (skipped as f64 / total as f64) * 100.0
    } else {
        0.0
    };

    let source_words: Vec<SourceWordStat> = PlaySourceContext::ALL
        .iter()
        .copied()
        .map(|ctx| {
            let (p, c) = source_totals[ctx.index()];
            SourceWordStat {
                context: ctx,
                plays: p,
                completed_plays: c,
                completion_rate: if p > 0 {
                    (c as f64 / p as f64) * 100.0
                } else {
                    0.0
                },
            }
        })
        .collect();

    let mut skipped_ms = query_skipped_durations(db, resolved.current.as_ref()).await?;
    let mut skip_route = vec![0_u32; 36];
    for &ms in &skipped_ms {
        let bucket = ((ms.max(0) / 5_000) as usize).min(35);
        skip_route[bucket] = skip_route[bucket].saturating_add(1);
    }
    let median_skip_ms = compute_median_i64(&mut skipped_ms);
    let skip_stretch_ms = compute_iqr_i64(&mut skipped_ms);

    // Cover-to-Cover albums (`plays >= 8`)
    let tracks = aggregate_tracks_hybrid(db, resolved.current.as_ref()).await?;
    let meta = resolve_track_metadata(db, &tracks).await?;
    let mut album_acc: HashMap<String, (String, String, i64, i64)> = HashMap::new();
    for (tk, agg) in &tracks {
        if let Some(m) = meta.get(tk)
            && let (Some(alb_key), Some(alb_title)) = (&m.album_key, &m.album_title)
        {
            let artist = m
                .artist_entries
                .first()
                .map(|(_, n)| n.clone())
                .unwrap_or_default();
            album_acc
                .entry(alb_key.clone())
                .and_modify(|e| {
                    e.2 += agg.plays;
                    e.3 += agg.completed_plays;
                })
                .or_insert_with(|| (alb_title.clone(), artist, agg.plays, agg.completed_plays));
        }
    }

    let mut cover_to_cover_albums: Vec<CoverToCoverAlbum> = album_acc
        .into_iter()
        .filter(|(_, (_, _, plays, _))| *plays >= 8)
        .map(
            |(album_key, (title, artist, plays, completed_plays))| CoverToCoverAlbum {
                album_key,
                title,
                artist,
                plays,
                completed_plays,
                completion_rate: (completed_plays as f64 / plays as f64) * 100.0,
            },
        )
        .collect();
    cover_to_cover_albums.sort_by(|a, b| {
        b.completion_rate
            .total_cmp(&a.completion_rate)
            .then_with(|| b.plays.cmp(&a.plays))
            .then_with(|| a.album_key.cmp(&b.album_key))
    });

    Ok(HabitsResponse {
        played_through,
        partial,
        skipped,
        completion_rate,
        skip_rate,
        source_words,
        skip_route,
        median_skip_ms,
        skip_stretch_ms,
        cover_to_cover_albums,
    })
}

/// Q10: Year-paginated Timeline from `history_daily_rollups`, live-joined to
/// `music_metadata_albums.id` (`portable_albums`) for album title and
/// `media_files.source_uuid -> media_cover_art.source_uuid` for cover art,
/// with `snap_*` fallback when tracks/albums were deleted.
pub async fn query_timeline_page(
    db: &DatabaseConnection,
    year: Option<i32>,
) -> Result<TimelinePageResponse> {
    if let Some(y) = year {
        let start = format!("{y:04}-01-01");
        let end = format!("{y:04}-12-31");
        drain_dirty_dates_for_range(db, Some(&start), Some(&end)).await?;
    } else {
        drain_dirty_dates_for_range(db, None, None).await?;
    }

    let available_years: Vec<i32> = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalYear)
        .distinct()
        .order_by_desc(history_daily_rollups::Column::LocalYear)
        .into_tuple()
        .all(db)
        .await?;

    let target_year = year
        .or_else(|| available_years.first().copied())
        .unwrap_or(0);

    if target_year == 0 {
        return Ok(TimelinePageResponse {
            year: 0,
            available_years,
            days: Vec::new(),
        });
    }

    #[derive(Debug, FromQueryResult)]
    struct TimelineDailyRow {
        local_date: String,
        plays: i32,
        listened_ms: i64,
        top_album_uuid: Option<String>,
        top_track_key: Option<String>,
    }

    // Uses index `idx_hdr_year_month` (local_year, local_month, local_date).
    let rows = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalDate)
        .column(history_daily_rollups::Column::Plays)
        .column(history_daily_rollups::Column::ListenedMs)
        .column(history_daily_rollups::Column::TopAlbumUuid)
        .column(history_daily_rollups::Column::TopTrackKey)
        .filter(history_daily_rollups::Column::LocalYear.eq(target_year))
        .order_by_desc(history_daily_rollups::Column::LocalDate)
        .into_model::<TimelineDailyRow>()
        .all(db)
        .await?;

    let album_uuids: Vec<String> = rows
        .iter()
        .filter_map(|r| r.top_album_uuid.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let track_keys: Vec<String> = rows
        .iter()
        .filter_map(|r| r.top_track_key.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    // Live album titles from music_metadata_albums (column `id` = portable_albums::Column::SourceUuid).
    let mut album_titles: HashMap<String, String> = HashMap::new();
    for chunk in album_uuids.chunks(SQLITE_IN_CHUNK) {
        let albums: Vec<(String, String)> = portable_albums::Entity::find()
            .select_only()
            .column(portable_albums::Column::SourceUuid)
            .column(portable_albums::Column::Name)
            .filter(portable_albums::Column::SourceUuid.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(db)
            .await?;
        for (source_uuid, name) in albums {
            album_titles.insert(source_uuid, name);
        }
    }

    // Live cover art via media_files.source_uuid -> media_cover_art.source_uuid
    let mut track_cover: HashMap<String, String> = HashMap::new();
    let mut live_track_title: HashMap<String, String> = HashMap::new();
    let mut live_track_artist: HashMap<String, String> = HashMap::new();
    let mut fid_to_uuid: HashMap<i32, String> = HashMap::new();

    for chunk in track_keys.chunks(SQLITE_IN_CHUNK) {
        let files: Vec<(i32, String, Option<String>)> = media_files::Entity::find()
            .select_only()
            .column(media_files::Column::Id)
            .column(media_files::Column::SourceUuid)
            .column(media_files::Column::CoverArtUuid)
            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(db)
            .await?;
        for (id, source_uuid, cover_art_uuid) in files {
            if let Some(cov) = cover_art_uuid {
                track_cover.insert(source_uuid.clone(), cov);
            }
            fid_to_uuid.insert(id, source_uuid);
        }
    }
    let fids: Vec<i32> = fid_to_uuid.keys().copied().collect();
    for chunk in fids.chunks(SQLITE_IN_CHUNK) {
        let audios: Vec<(i32, String)> = music_metadata::audio::Entity::find()
            .select_only()
            .column(music_metadata::audio::Column::FileId)
            .column(music_metadata::audio::Column::Title)
            .filter(music_metadata::audio::Column::FileId.is_in(chunk.iter().copied()))
            .into_tuple()
            .all(db)
            .await?;
        for (file_id, title) in audios {
            if let Some(uuid) = fid_to_uuid.get(&file_id)
                && !title.is_empty()
            {
                live_track_title.insert(uuid.clone(), title);
            }
        }
    }
    for chunk in track_keys.chunks(SQLITE_IN_CHUNK) {
        let links = audio_artists::Entity::find()
            .filter(audio_artists::Column::TrackUuid.is_in(chunk.iter().cloned()))
            .find_also_related(portable_artists::Entity)
            .all(db)
            .await?;
        for (link, artist_opt) in links {
            if let Some(artist) = artist_opt {
                live_track_artist
                    .entry(link.track_uuid)
                    .or_insert(artist.name);
            }
        }
    }

    // Fallback snap_* ONLY for top tracks missing live title, live artist, or live album title.
    let missing_snap_keys: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            let tk = r.top_track_key.as_ref()?;
            let needs_album = r
                .top_album_uuid
                .as_deref()
                .is_none_or(|aid| !album_titles.contains_key(aid));
            let needs_title = !live_track_title.contains_key(tk);
            let needs_artist = !live_track_artist.contains_key(tk);
            (needs_album || needs_title || needs_artist).then(|| tk.clone())
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut snap_by_track: HashMap<String, (String, String, String)> = HashMap::new();
    let year_start = format!("{target_year:04}-01-01");
    let year_end = format!("{target_year:04}-12-31");
    for chunk in missing_snap_keys.chunks(SQLITE_IN_CHUNK) {
        let evs: Vec<(String, String, String, String, String)> =
            playback_history_events::Entity::find()
                .select_only()
                .column(playback_history_events::Column::TrackKey)
                .column(playback_history_events::Column::SnapTitle)
                .column(playback_history_events::Column::SnapArtist)
                .column(playback_history_events::Column::SnapAlbum)
                .expr_as(
                    Func::max(Expr::col(playback_history_events::Column::LocalDate)),
                    "max_date",
                )
                .filter(playback_history_events::Column::TrackKey.is_in(chunk.iter().cloned()))
                .filter(playback_history_events::Column::LocalDate.gte(&year_start))
                .filter(playback_history_events::Column::LocalDate.lte(&year_end))
                .group_by(playback_history_events::Column::TrackKey)
                .into_tuple()
                .all(db)
                .await?;
        for (track_key, snap_title, snap_artist, snap_album, _) in evs {
            snap_by_track.insert(track_key, (snap_title, snap_artist, snap_album));
        }
    }

    let days = rows
        .into_iter()
        .map(|r| {
            let snap = r
                .top_track_key
                .as_deref()
                .and_then(|tk| snap_by_track.get(tk));
            let top_album_title = r
                .top_album_uuid
                .as_deref()
                .and_then(|aid| album_titles.get(aid).cloned())
                .or_else(|| snap.and_then(|(_, _, alb)| (!alb.is_empty()).then(|| alb.clone())));
            let top_album_cover_art_uuid = r
                .top_track_key
                .as_deref()
                .and_then(|tk| track_cover.get(tk).cloned());
            let top_track_title = r.top_track_key.as_deref().and_then(|tk| {
                live_track_title
                    .get(tk)
                    .cloned()
                    .or_else(|| snap.map(|(t, _, _)| t.clone()))
            });
            let top_track_artist = r.top_track_key.as_deref().and_then(|tk| {
                live_track_artist
                    .get(tk)
                    .cloned()
                    .or_else(|| snap.map(|(_, a, _)| a.clone()))
            });

            TimelineDayEntry {
                local_date: r.local_date,
                plays: r.plays,
                listened_ms: r.listened_ms,
                top_album_uuid: r.top_album_uuid,
                top_album_title,
                top_album_cover_art_uuid,
                top_track_key: r.top_track_key,
                top_track_title,
                top_track_artist,
            }
        })
        .collect();

    Ok(TimelinePageResponse {
        year: target_year,
        available_years,
        days,
    })
}

#[derive(Debug, FromQueryResult)]
struct BinAggRow {
    bin_idx: i32,
    plays: i64,
    listened_ms: i64,
}

/// Pre-resolve candidate `track_key`s for an entity flyout using indexed catalog tables
/// so `Artist` and `Album` flyouts do not scan and resolve every track in history.
async fn resolve_entity_candidate_track_keys(
    db: &DatabaseConnection,
    entity: &HistoryEntityRef,
    range: Option<&DateRange>,
) -> Result<Option<Vec<String>>> {
    match entity.kind {
        HistoryEntityKind::Track => Ok(Some(vec![entity.key.clone()])),
        HistoryEntityKind::Artist => {
            if let Some(snap_name) = entity.key.strip_prefix("snap_artist:") {
                let snap_values: Vec<&str> = if snap_name == "Unknown Artist" {
                    vec!["Unknown Artist", ""]
                } else {
                    vec![snap_name]
                };
                let mut keys: BTreeSet<String> = history_monthly_track_rollups::Entity::find()
                    .select_only()
                    .column(history_monthly_track_rollups::Column::TrackKey)
                    .distinct()
                    .filter(
                        history_monthly_track_rollups::Column::SnapArtist
                            .is_in(snap_values.iter().copied()),
                    )
                    .into_tuple::<String>()
                    .all(db)
                    .await?
                    .into_iter()
                    .collect();
                if let Some(r) = range {
                    let HybridRangeParts { boundaries, .. } = split_hybrid_range(r)?;
                    for b in boundaries {
                        let ev_keys: Vec<String> = playback_history_events::Entity::find()
                            .select_only()
                            .column(playback_history_events::Column::TrackKey)
                            .distinct()
                            .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                            .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                            .filter(
                                playback_history_events::Column::SnapArtist
                                    .is_in(snap_values.iter().copied()),
                            )
                            .into_tuple()
                            .all(db)
                            .await?;
                        keys.extend(ev_keys);
                    }
                }
                return Ok(Some(keys.into_iter().collect()));
            }

            let mut track_uuids: Vec<String> = audio_artists::Entity::find()
                .select_only()
                .column(audio_artists::Column::TrackUuid)
                .filter(audio_artists::Column::ArtistUuid.eq(&entity.key))
                .into_tuple()
                .all(db)
                .await?;
            if track_uuids.is_empty() {
                let artist_uuids: Vec<String> = portable_artists::Entity::find()
                    .select_only()
                    .column(portable_artists::Column::SourceUuid)
                    .filter(portable_artists::Column::Name.eq(&entity.key))
                    .into_tuple()
                    .all(db)
                    .await?;
                if !artist_uuids.is_empty() {
                    track_uuids = audio_artists::Entity::find()
                        .select_only()
                        .column(audio_artists::Column::TrackUuid)
                        .filter(audio_artists::Column::ArtistUuid.is_in(artist_uuids))
                        .into_tuple()
                        .all(db)
                        .await?;
                }
            }
            if track_uuids.is_empty() {
                Ok(None)
            } else {
                track_uuids.sort_unstable();
                track_uuids.dedup();
                Ok(Some(track_uuids))
            }
        }
        HistoryEntityKind::Album => {
            if let Some(snap_name) = entity.key.strip_prefix("snap_album:") {
                let mut keys: BTreeSet<String> = history_monthly_track_rollups::Entity::find()
                    .select_only()
                    .column(history_monthly_track_rollups::Column::TrackKey)
                    .distinct()
                    .filter(history_monthly_track_rollups::Column::SnapAlbum.eq(snap_name))
                    .into_tuple::<String>()
                    .all(db)
                    .await?
                    .into_iter()
                    .collect();
                if let Some(r) = range {
                    let HybridRangeParts { boundaries, .. } = split_hybrid_range(r)?;
                    for b in boundaries {
                        let ev_keys: Vec<String> = playback_history_events::Entity::find()
                            .select_only()
                            .column(playback_history_events::Column::TrackKey)
                            .distinct()
                            .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                            .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                            .filter(playback_history_events::Column::SnapAlbum.eq(snap_name))
                            .into_tuple()
                            .all(db)
                            .await?;
                        keys.extend(ev_keys);
                    }
                }
                return Ok(Some(keys.into_iter().collect()));
            }

            let mut track_uuids: Vec<String> = track_album_sources::Entity::find()
                .select_only()
                .column(track_album_sources::Column::TrackUuid)
                .filter(track_album_sources::Column::AlbumUuid.eq(&entity.key))
                .into_tuple()
                .all(db)
                .await?;
            if track_uuids.is_empty() {
                let album_uuids: Vec<String> = portable_albums::Entity::find()
                    .select_only()
                    .column(portable_albums::Column::SourceUuid)
                    .filter(portable_albums::Column::Name.eq(&entity.key))
                    .into_tuple()
                    .all(db)
                    .await?;
                if !album_uuids.is_empty() {
                    track_uuids = track_album_sources::Entity::find()
                        .select_only()
                        .column(track_album_sources::Column::TrackUuid)
                        .filter(track_album_sources::Column::AlbumUuid.is_in(album_uuids))
                        .into_tuple()
                        .all(db)
                        .await?;
                }
            }
            if track_uuids.is_empty() {
                Ok(None)
            } else {
                track_uuids.sort_unstable();
                track_uuids.dedup();
                Ok(Some(track_uuids))
            }
        }
    }
}

/// Q12: Entity Flyout (`Artist`, `Album`, or `Track`) within `PeriodScope`.
/// Uses hybrid interior-month + boundary-day range aggregation and SQL-pushed 120-bin `play_strip`.
pub async fn query_entity_flyout(
    db: &DatabaseConnection,
    entity: &HistoryEntityRef,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<EntityFlyoutResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let candidate_keys =
        resolve_entity_candidate_track_keys(db, entity, resolved.current.as_ref()).await?;
    let all_tracks =
        aggregate_tracks_hybrid_for_keys(db, resolved.current.as_ref(), candidate_keys.as_deref())
            .await?;
    let meta = resolve_track_metadata(db, &all_tracks).await?;

    let mut matched_tracks: Vec<(String, TrackAgg, ResolvedTrackMeta)> = Vec::new();
    let mut display_name = entity.key.clone();

    for (tk, agg) in all_tracks {
        let Some(m) = meta.get(&tk) else { continue };
        let matches = match entity.kind {
            HistoryEntityKind::Track => tk == entity.key,
            HistoryEntityKind::Artist => m
                .artist_entries
                .iter()
                .any(|(akey, aname)| akey == &entity.key || aname == &entity.key),
            HistoryEntityKind::Album => {
                m.album_key.as_deref() == Some(entity.key.as_str())
                    || m.album_title.as_deref() == Some(entity.key.as_str())
            }
        };
        if matches {
            match entity.kind {
                HistoryEntityKind::Track => display_name = m.title.clone(),
                HistoryEntityKind::Artist => {
                    if let Some((_, name)) = m
                        .artist_entries
                        .iter()
                        .find(|(akey, aname)| akey == &entity.key || aname == &entity.key)
                    {
                        display_name = name.clone();
                    }
                }
                HistoryEntityKind::Album => {
                    if let Some(title) = &m.album_title {
                        display_name = title.clone();
                    }
                }
            }
            matched_tracks.push((tk, agg, m.clone()));
        }
    }

    let plays: i64 = matched_tracks.iter().map(|(_, a, _)| a.plays).sum();
    let listened_ms: i64 = matched_tracks.iter().map(|(_, a, _)| a.listened_ms).sum();
    let completed_plays: i64 = matched_tracks
        .iter()
        .map(|(_, a, _)| a.completed_plays)
        .sum();
    let skipped_plays: i64 = matched_tracks.iter().map(|(_, a, _)| a.skipped_plays).sum();

    let matched_keys: Vec<String> = matched_tracks.iter().map(|(tk, _, _)| tk.clone()).collect();

    // First and last played dates across matched tracks in range (chunked to stay under SQLite's bind limit).
    let mut first_played_date: Option<String> = None;
    let mut last_played_date: Option<String> = None;
    for chunk in matched_keys.chunks(SQLITE_IN_CHUNK) {
        let mut q = playback_history_events::Entity::find()
            .select_only()
            .expr_as(
                Func::min(Expr::col(playback_history_events::Column::LocalDate)),
                "min_d",
            )
            .expr_as(
                Func::max(Expr::col(playback_history_events::Column::LocalDate)),
                "max_d",
            )
            .filter(playback_history_events::Column::TrackKey.is_in(chunk.iter().cloned()));
        if let Some(r) = resolved.current.as_ref() {
            q = q
                .filter(playback_history_events::Column::LocalDate.gte(&r.start_date))
                .filter(playback_history_events::Column::LocalDate.lte(&r.end_date));
        }
        if let Some((min_d, max_d)) = q
            .into_tuple::<(Option<String>, Option<String>)>()
            .one(db)
            .await?
        {
            if let Some(d) = min_d
                && first_played_date
                    .as_deref()
                    .is_none_or(|cur| d.as_str() < cur)
            {
                first_played_date = Some(d);
            }
            if let Some(d) = max_d
                && last_played_date
                    .as_deref()
                    .is_none_or(|cur| d.as_str() > cur)
            {
                last_played_date = Some(d);
            }
        }
    }

    // SQL-pushed 120-bin play_strip
    let strip_range = resolved.current.clone().or_else(|| {
        first_played_date
            .clone()
            .zip(last_played_date.clone())
            .map(|(s, e)| DateRange {
                start_date: s,
                end_date: e,
            })
    });

    let mut play_strip = Vec::new();
    if let Some(sr) = strip_range
        && !matched_keys.is_empty()
    {
        let (start_nd, end_nd) = sr.parse_bounds()?;
        let total_days = (end_nd - start_nd).num_days().max(0) + 1;
        let num_bins = (total_days as u32).clamp(1, 120);

        // RAW SQL JUSTIFICATION: SeaQuery `Func` has no built-in `julianday` variant; `Func::cust`
        // invokes SQLite's `julianday()` with typed column/value AST nodes and no raw SQL string interpolation.
        let bin_expr = {
            use sea_orm::sea_query::ExprTrait;
            let date_jd = Func::cust(Alias::new("julianday"))
                .arg(Expr::col(playback_history_events::Column::LocalDate));
            let start_jd =
                Func::cust(Alias::new("julianday")).arg(Expr::val(sr.start_date.clone()));
            Expr::expr(date_jd)
                .sub(Expr::expr(start_jd))
                .mul(Expr::val(i64::from(num_bins)))
                .div(Expr::val(total_days))
                .cast_as(Alias::new("INTEGER"))
        };

        let mut bin_totals: HashMap<u32, (u32, i64)> = HashMap::new();
        for chunk in matched_keys.chunks(SQLITE_IN_CHUNK) {
            let rows = playback_history_events::Entity::find()
                .select_only()
                .expr_as(bin_expr.clone(), "bin_idx")
                .expr_as(
                    Func::count(Expr::col(playback_history_events::Column::Id)),
                    "plays",
                )
                .expr_as(
                    Func::sum(Expr::col(playback_history_events::Column::ListenedMs)),
                    "listened_ms",
                )
                .filter(playback_history_events::Column::TrackKey.is_in(chunk.iter().cloned()))
                .filter(playback_history_events::Column::LocalDate.gte(&sr.start_date))
                .filter(playback_history_events::Column::LocalDate.lte(&sr.end_date))
                .group_by(Expr::col(Alias::new("bin_idx")))
                .order_by(Expr::col(Alias::new("bin_idx")), Order::Asc)
                .into_model::<BinAggRow>()
                .all(db)
                .await?;
            for row in rows {
                let idx = (row.bin_idx.max(0) as u32).min(num_bins - 1);
                let entry = bin_totals.entry(idx).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(row.plays.max(0) as u32);
                entry.1 += row.listened_ms;
            }
        }

        for b in 0..num_bins {
            let bin_start_offset = (i64::from(b) * total_days) / i64::from(num_bins);
            let bin_end_offset = (((i64::from(b + 1) * total_days) / i64::from(num_bins)) - 1)
                .max(bin_start_offset)
                .min(total_days - 1);
            let b_start = format_ymd(start_nd + Duration::days(bin_start_offset));
            let b_end = format_ymd(start_nd + Duration::days(bin_end_offset));
            let (b_plays, b_ms) = bin_totals.get(&b).copied().unwrap_or((0, 0));
            play_strip.push(PlayStripBin {
                bin_index: b,
                start_date: b_start,
                end_date: b_end,
                plays: b_plays,
                listened_ms: b_ms,
            });
        }
    }

    matched_tracks.sort_by(|a, b| {
        b.1.plays
            .cmp(&a.1.plays)
            .then_with(|| b.1.listened_ms.cmp(&a.1.listened_ms))
            .then_with(|| a.0.cmp(&b.0))
    });
    let top_tracks = matched_tracks
        .into_iter()
        .take(10)
        .map(|(tk, agg, m)| RelatedEntityItem {
            key: tk,
            name: m.title,
            plays: agg.plays,
            listened_ms: agg.listened_ms,
        })
        .collect();

    Ok(EntityFlyoutResponse {
        entity: entity.clone(),
        display_name,
        plays,
        listened_ms,
        completed_plays,
        skipped_plays,
        first_played_date,
        last_played_date,
        play_strip,
        top_tracks,
    })
}

/// Settings panel diagnostics for the History subsystem.
pub async fn query_history_diagnostics(db: &DatabaseConnection) -> Result<HistoryDiagnostics> {
    let total_events = playback_history_events::Entity::find().count(db).await?;
    let total_daily_rollups = history_daily_rollups::Entity::find().count(db).await?;
    let total_monthly_rollups = history_monthly_track_rollups::Entity::find()
        .count(db)
        .await?;
    let total_sessions = history_sessions::Entity::find().count(db).await?;
    let dirty_dates_pending = history_dirty_dates::Entity::find().count(db).await?;
    let cosmos_indexed_tracks = media_semantic_map_coords::Entity::find().count(db).await?;

    let rollup_version = history_rollup_meta::Entity::find_by_id("rollup_version".to_owned())
        .one(db)
        .await?
        .and_then(|r| r.value.parse::<u32>().ok())
        .unwrap_or(ROLLUP_VERSION);

    let (earliest_date, latest_date) = playback_history_events::Entity::find()
        .select_only()
        .expr_as(
            Func::min(Expr::col(playback_history_events::Column::LocalDate)),
            "min_d",
        )
        .expr_as(
            Func::max(Expr::col(playback_history_events::Column::LocalDate)),
            "max_d",
        )
        .into_tuple::<(Option<String>, Option<String>)>()
        .one(db)
        .await?
        .unwrap_or((None, None));

    Ok(HistoryDiagnostics {
        total_events,
        total_daily_rollups,
        total_monthly_rollups,
        total_sessions,
        dirty_dates_pending,
        cosmos_indexed_tracks,
        rollup_version,
        earliest_date,
        latest_date,
    })
}
