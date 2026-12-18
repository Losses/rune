//! Query engine Q1-Q12 for Rune History built on SeaORM and SeaQuery.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Result, anyhow};
use chrono::{Datelike, Duration, NaiveDate};
use futures::TryStreamExt;
use sea_orm::sea_query::{Alias, Expr, Func};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, FromQueryResult, JoinType,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
};
use serde::Deserialize;

use crate::actions::history::codec::{ROLLUP_VERSION, decode_hourly_plays, decode_source_counts};
use crate::actions::history::cosmos::{current_world_condition, ensure_played_projections};
use crate::actions::history::rollup::drain_dirty_dates_for_range;
use crate::actions::history::types::{
    ActivityResponse, AlbumChartEntry, ArtistChartEntry, ArtistGrouping, BiggestDayEntry,
    CalendarDayCell, CalendarResponse, ClockResponse, ComparableRange, CoverToCoverAlbum,
    DateRange, DayEventEntry, DaypartSummary, EntityFlyoutResponse, EntityPlay, HabitsResponse,
    HistoryDiagnostics, HistoryEntityKind, HistoryEntityRef, JumpListResponse, JumpListYear,
    OverviewCoreResponse, OverviewLazyResponse, PeriodScope, PlayOutcome, PlaySourceContext,
    PlayStripBin, RelatedEntityItem, ReleaseYearBucket, SeasonSummary, SelectedDayDetail,
    SelectedHourDetail, SessionSegment, SessionSummary, SoundWorldShare, SoundWorldTimeBucket,
    SourceWordStat, SpreadSummary, TasteResponse, TimelineDayEntry, TimelinePageResponse,
    ToneProfile6D, TopChartsResponse, TrackChartEntry, format_ymd, last_day_of_month, parse_ymd,
};
use crate::actions::semantic_tone::current_semantic_tone_condition;
use crate::entities::{
    audio_artists, history_daily_rollups, history_dirty_dates, history_monthly_track_rollups,
    history_rollup_meta, history_sessions, media_analysis_semantic_tone, media_files,
    media_semantic_map_coords, music_metadata, playback_history_events, portable_albums,
    portable_artists, track_album_sources,
};

mod credits;
mod entity;

pub use entity::query_entity_flyout;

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

async fn has_dirty_dates_for_comparable(
    db: &impl ConnectionTrait,
    range: &ComparableRange,
) -> Result<bool> {
    let mut query = history_dirty_dates::Entity::find()
        .select_only()
        .column(history_dirty_dates::Column::LocalDate);
    match (&range.current, &range.previous) {
        (None, _) => {}
        (Some(cur), Some(prev)) => {
            let start = cur.start_date.as_str().min(prev.start_date.as_str());
            let end = cur.end_date.as_str().max(prev.end_date.as_str());
            query = query
                .filter(history_dirty_dates::Column::LocalDate.gte(start))
                .filter(history_dirty_dates::Column::LocalDate.lte(end));
        }
        (Some(cur), None) => {
            query = query
                .filter(history_dirty_dates::Column::LocalDate.gte(&cur.start_date))
                .filter(history_dirty_dates::Column::LocalDate.lte(&cur.end_date));
        }
    }
    Ok(query.into_tuple::<String>().one(db).await?.is_some())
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
    db: &impl ConnectionTrait,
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
    db: &impl ConnectionTrait,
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
    // Compare monthly and boundary snapshots in the same local-month-first
    // domain (`year_month || '|~'` vs `substr(local_date, 1, 7) || '|' || started_at`).
    let ts_key = format!("{}|~", row.latest_ym);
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
    let ym = local_date.get(..7).unwrap_or(&local_date);
    let ts_key = format!("{ym}|{started_at}");
    map.entry(track_key)
        .and_modify(|acc| {
            acc.plays += 1;
            acc.listened_ms += listened_ms;
            acc.completed_plays += completed;
            acc.skipped_plays += skipped;
            if local_date < acc.first_local_date {
                acc.first_local_date = local_date.clone();
            }
            if ts_key >= acc.latest_ts {
                acc.latest_ts = ts_key.clone();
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
            latest_ts: ts_key,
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

/// Earliest listens to any release by an artist, or to any track on an album.
/// A song that is new this month can belong to an artist heard years earlier.
#[derive(Default)]
struct FirstListens {
    tracks: HashMap<String, String>,
    artists: HashMap<String, String>,
    albums: HashMap<String, String>,
}

impl FirstListens {
    fn new_artist_share(
        &self,
        tracks: &HashMap<String, TrackAgg>,
        meta: &HashMap<String, ResolvedTrackMeta>,
        start: &str,
    ) -> Option<f64> {
        let mut new = 0_i64;
        let mut total = 0_i64;
        for (track, agg) in tracks {
            total += agg.plays;
            // A collaboration with at least one newly heard artist contributes
            // once, regardless of how many of the artists were discoveries.
            if meta.get(track).is_some_and(|m| {
                m.artist_entries.iter().any(|(key, _)| {
                    self.artists
                        .get(key)
                        .is_none_or(|date| date.as_str() >= start)
                })
            }) {
                new += agg.plays;
            }
        }
        (total > 0).then(|| 100.0 * new as f64 / total as f64)
    }
}

async fn load_first_listens(
    db: &DatabaseConnection,
    current: &HashMap<String, TrackAgg>,
    cur_meta: &HashMap<String, ResolvedTrackMeta>,
    prev_meta: &HashMap<String, ResolvedTrackMeta>,
    range: &ComparableRange,
) -> Result<FirstListens> {
    use audio_artists::{Column as A, Entity as Artists};
    use history_monthly_track_rollups::{Column as R, Entity as Rollups};
    use playback_history_events::{Column as E, Entity as Events};
    use track_album_sources::{Column as L, Entity as Albums};

    let Some(period) = &range.current else {
        return Ok(FirstListens::default());
    };
    // Artist discovery is compared for both periods. Even if the current
    // period is silent, the previous one can still contain returning artists.
    if cur_meta.is_empty() && prev_meta.is_empty() {
        return Ok(FirstListens::default());
    }
    let keys: Vec<_> = current.keys().cloned().collect();
    let mut first = FirstListens {
        tracks: fetch_ever_first_dates(db, &keys).await?,
        ..Default::default()
    };

    // Restrict catalog joins to artists/albums in this comparison. Each join
    // reaches monthly rows via the track-key index, not the event log.
    let mut artists = BTreeSet::new();
    let mut albums = BTreeSet::new();
    let mut snap_artists = false;
    let mut snap_albums = false;
    for m in cur_meta.values().chain(prev_meta.values()) {
        for (key, _) in &m.artist_entries {
            if key.starts_with("snap_artist:") {
                snap_artists = true;
            } else {
                artists.insert(key.as_str());
            }
        }
        if let Some(key) = &m.album_key {
            if key.starts_with("snap_album:") {
                snap_albums = true;
            } else {
                albums.insert(key.as_str());
            }
        }
    }
    let before = &period.start_date;
    let earliest = || Func::min(Expr::col((Rollups, R::FirstLocalDate)));
    for chunk in artists
        .into_iter()
        .collect::<Vec<_>>()
        .chunks(SQLITE_IN_CHUNK)
    {
        let rows = Artists::find()
            .select_only()
            .column(A::ArtistUuid)
            .expr_as(earliest(), "min_date")
            .join(
                JoinType::InnerJoin,
                Artists::belongs_to(Rollups)
                    .from(A::TrackUuid)
                    .to(R::TrackKey)
                    .into(),
            )
            .filter(A::ArtistUuid.is_in(chunk.iter().copied()))
            .filter(R::FirstLocalDate.lt(before))
            .group_by(A::ArtistUuid)
            .into_tuple::<(String, String)>()
            .all(db)
            .await?;
        first.artists.extend(rows);
    }
    for chunk in albums
        .into_iter()
        .collect::<Vec<_>>()
        .chunks(SQLITE_IN_CHUNK)
    {
        let rows = Albums::find()
            .select_only()
            .column(L::AlbumUuid)
            .expr_as(earliest(), "min_date")
            .join(
                JoinType::InnerJoin,
                Albums::belongs_to(Rollups)
                    .from(L::TrackUuid)
                    .to(R::TrackKey)
                    .into(),
            )
            .filter(L::AlbumUuid.is_in(chunk.iter().copied()))
            .filter(R::FirstLocalDate.lt(before))
            .group_by(L::AlbumUuid)
            .into_tuple::<(String, String)>()
            .all(db)
            .await?;
        first.albums.extend(rows);
    }

    // Deleted and non-local items use the same snapshot keys as chart entries.
    // Query events directly so each snapshot name gets its own earliest date
    // even when a track's snapshot changed mid-month.
    for (needed, col, prefix, dates) in [
        (
            snap_artists,
            E::SnapArtist,
            "snap_artist:",
            &mut first.artists,
        ),
        (snap_albums, E::SnapAlbum, "snap_album:", &mut first.albums),
    ] {
        if !needed {
            continue;
        }
        let rows = Events::find()
            .select_only()
            .column(col)
            .expr_as(Func::min(Expr::col((Events, E::LocalDate))), "min_date")
            .filter(E::LocalDate.lt(before))
            .group_by(col)
            .into_tuple::<(String, String)>()
            .all(db)
            .await?;
        for (mut name, date) in rows {
            if name.is_empty() {
                if matches!(col, E::SnapAlbum) {
                    continue;
                }
                name = "Unknown Artist".into();
            }
            dates
                .entry(format!("{prefix}{name}"))
                .and_modify(|existing| {
                    if date < *existing {
                        *existing = date.clone();
                    }
                })
                .or_insert(date);
        }
    }
    Ok(first)
}

struct LiveCatalogMeta {
    file_by_uuid: HashMap<String, (i32, String, Option<String>)>,
    title_by_file_id: HashMap<i32, String>,
    artists_by_track: HashMap<String, Vec<(String, String)>>,
    album_by_track: HashMap<String, (String, String)>,
}

async fn load_live_catalog_meta(
    db: &impl ConnectionTrait,
    keys: &[&str],
) -> Result<LiveCatalogMeta> {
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
    for list in artists_by_track.values_mut() {
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list.dedup_by(|a, b| a.0 == b.0);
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

    Ok(LiveCatalogMeta {
        file_by_uuid,
        title_by_file_id,
        artists_by_track,
        album_by_track,
    })
}

async fn resolve_period_metadata(
    db: &impl ConnectionTrait,
    tracks: &HashMap<String, TrackAgg>,
    live: &LiveCatalogMeta,
    range: Option<&DateRange>,
) -> Result<HashMap<String, ResolvedTrackMeta>> {
    if tracks.is_empty() {
        return Ok(HashMap::new());
    }

    // 5a. Lazy fallback snap_artist / snap_album from history_monthly_track_rollups ONLY
    //     for tracks missing live artist/album whose latest aggregation came from monthly rollups.
    let mut monthly_snap_targets: HashMap<&str, &str> = HashMap::new();
    for (tk, agg) in tracks {
        let needs_artist =
            !live.artists_by_track.contains_key(tk.as_str()) && agg.snap_artist.is_empty();
        let needs_album =
            !live.album_by_track.contains_key(tk.as_str()) && agg.snap_album.is_empty();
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
    let missing_snap_keys: Vec<&str> = tracks
        .iter()
        .filter(|(k, agg)| {
            let needs_title =
                !live.file_by_uuid.contains_key(k.as_str()) && agg.snap_title.is_empty();
            let needs_artist = !live.artists_by_track.contains_key(k.as_str())
                && agg.snap_artist.is_empty()
                && !monthly_snap_by_track.contains_key(k.as_str());
            let needs_album = !live.album_by_track.contains_key(k.as_str())
                && agg.snap_album.is_empty()
                && !monthly_snap_by_track.contains_key(k.as_str());
            needs_title || needs_artist || needs_album
        })
        .map(|(k, _)| k.as_str())
        .collect();
    let mut snap_event_by_track: HashMap<String, (String, String, String)> = HashMap::new();
    for chunk in missing_snap_keys.chunks(SQLITE_IN_CHUNK) {
        let mut query = playback_history_events::Entity::find()
            .select_only()
            .column(playback_history_events::Column::TrackKey)
            .column(playback_history_events::Column::SnapTitle)
            .column(playback_history_events::Column::SnapArtist)
            .column(playback_history_events::Column::SnapAlbum)
            .expr_as(
                Func::max(Expr::col(playback_history_events::Column::LocalDate)),
                "max_date",
            )
            .filter(playback_history_events::Column::TrackKey.is_in(chunk.iter().copied()));
        if let Some(r) = range {
            query = query
                .filter(playback_history_events::Column::LocalDate.gte(r.start_date.as_str()))
                .filter(playback_history_events::Column::LocalDate.lte(r.end_date.as_str()));
        }
        let rows: Vec<(String, String, String, String, String)> = query
            .group_by(playback_history_events::Column::TrackKey)
            .into_tuple()
            .all(db)
            .await?;
        for (track_key, snap_title, snap_artist, snap_album, _) in rows {
            snap_event_by_track.insert(track_key, (snap_title, snap_artist, snap_album));
        }
    }

    let mut out = HashMap::with_capacity(tracks.len());
    for (track_key, agg) in tracks {
        let event_snap = snap_event_by_track.get(track_key);
        let (title, cover_art_uuid) =
            if let Some((fid, file_name, cover)) = live.file_by_uuid.get(track_key) {
                let resolved_title = live
                    .title_by_file_id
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
        } else if let Some((a, _)) = monthly_snap {
            a.as_str()
        } else {
            event_snap.map(|(_, a, _)| a.as_str()).unwrap_or("")
        };
        let fallback_album = if !agg.snap_album.is_empty() {
            agg.snap_album.as_str()
        } else if let Some((_, alb)) = monthly_snap {
            alb.as_str()
        } else {
            event_snap.map(|(_, _, alb)| alb.as_str()).unwrap_or("")
        };

        let artist_entries = match live.artists_by_track.get(track_key) {
            Some(list) if !list.is_empty() => list.clone(),
            _ => {
                let name = if fallback_artist.is_empty() {
                    "Unknown Artist".to_owned()
                } else {
                    fallback_artist.to_owned()
                };
                vec![(format!("snap_artist:{name}"), name)]
            }
        };

        let (album_key, album_title) =
            if let Some((aid, aname)) = live.album_by_track.get(track_key) {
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

/// Resolve live catalog metadata for `tracks`, falling back to `snap_*` when
/// a track was deleted or originates from a non-local source.
async fn resolve_track_metadata(
    db: &impl ConnectionTrait,
    tracks: &HashMap<String, TrackAgg>,
    range: Option<&DateRange>,
) -> Result<HashMap<String, ResolvedTrackMeta>> {
    let (cur, _) = resolve_track_metadata_pair(db, tracks, range, None, None).await?;
    Ok(cur)
}

/// Resolve live catalog metadata once across `primary` and optional `secondary`,
/// while keeping period-specific snapshot fallbacks bounded to each period.
async fn resolve_track_metadata_pair(
    db: &impl ConnectionTrait,
    primary: &HashMap<String, TrackAgg>,
    primary_range: Option<&DateRange>,
    secondary: Option<&HashMap<String, TrackAgg>>,
    secondary_range: Option<&DateRange>,
) -> Result<(
    HashMap<String, ResolvedTrackMeta>,
    HashMap<String, ResolvedTrackMeta>,
)> {
    let mut keys: Vec<&str> = Vec::with_capacity(primary.len() + secondary.map_or(0, HashMap::len));
    for k in primary.keys() {
        keys.push(k.as_str());
    }
    if let Some(sec) = secondary {
        for k in sec.keys() {
            if !primary.contains_key(k) {
                keys.push(k.as_str());
            }
        }
    }
    if keys.is_empty() {
        return Ok((HashMap::new(), HashMap::new()));
    }
    let live = load_live_catalog_meta(db, &keys).await?;
    let primary_meta = resolve_period_metadata(db, primary, &live, primary_range).await?;
    let secondary_meta = match secondary {
        Some(sec) if !sec.is_empty() => {
            resolve_period_metadata(db, sec, &live, secondary_range).await?
        }
        _ => HashMap::new(),
    };
    Ok((primary_meta, secondary_meta))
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

/// Artist highlights load independently of the charts. Count each track once
/// per time bucket before joining its credits, so frequently replayed tracks
/// do not require a catalog lookup for every play.
pub async fn query_artist_leaders(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    grouping: ArtistGrouping,
) -> Result<HashMap<u8, RelatedEntityItem>> {
    use crate::actions::resolved_metadata::query_models;
    use audio_artists::{Column as Link, Entity as Links};
    use history_daily_rollups::{Column as Day, Entity as Days};
    use playback_history_events::{Column as Event, Entity as Events};
    use portable_artists::{Column as Artist, Entity as Artists};
    use sea_orm::{ExprTrait, QueryTrait, sea_query::Query};

    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    let range = resolved.current.as_ref();
    // Only local weekday/month need the daily index. Dayparts read the
    // recorded local hour directly, even across timezone changes.
    if !matches!(grouping, ArtistGrouping::Dayparts) {
        drain_dirty_dates_for_range(
            db,
            range.map(|r| r.start_date.as_str()),
            range.map(|r| r.end_date.as_str()),
        )
        .await?;
    }
    let group = match grouping {
        ArtistGrouping::Week => Expr::case(Day::LocalDow.lt(5), 0).finally(1),
        ArtistGrouping::Dayparts => Expr::case(Event::LocalHour.lt(5), 0)
            .case(Event::LocalHour.lt(12), 1)
            .case(Event::LocalHour.lt(17), 2)
            .case(Event::LocalHour.lt(21), 3)
            .finally(4),
        ArtistGrouping::Seasons => Expr::case(Day::LocalMonth.between(3, 5), 0)
            .case(Day::LocalMonth.between(6, 8), 1)
            .case(Day::LocalMonth.between(9, 11), 2)
            .finally(3),
    };
    let mut query = Events::find()
        .select_only()
        .expr_as(group, "artist_period")
        .column(Event::TrackKey)
        .expr_as(Func::count(Expr::col((Events, Event::TrackKey))), "plays")
        .expr_as(
            Func::sum(Expr::col((Events, Event::ListenedMs))),
            "duration",
        );
    let mut latest_snap_query = Events::find()
        .select_only()
        .column(Event::TrackKey)
        .column(Event::SnapArtist)
        .expr_as(
            Func::max(Expr::cust("substr(local_date, 1, 7) || '|' || started_at")),
            "last_at",
        );
    if !matches!(grouping, ArtistGrouping::Dayparts) {
        query = query.join(
            JoinType::InnerJoin,
            Events::belongs_to(Days)
                .from(Event::LocalDate)
                .to(Day::LocalDate)
                .into(),
        );
    }
    if let Some(r) = range {
        query = query.filter(Event::LocalDate.between(&r.start_date, &r.end_date));
        latest_snap_query =
            latest_snap_query.filter(Event::LocalDate.between(&r.start_date, &r.end_date));
    }
    let grouped = query
        .group_by(Expr::col(Alias::new("artist_period")))
        .group_by(Event::TrackKey)
        .into_query();
    let latest_snap = latest_snap_query.group_by(Event::TrackKey).into_query();

    #[derive(FromQueryResult)]
    struct Total {
        artist_period: u8,
        artist_key: Option<String>,
        artist_name: String,
        plays: i64,
        listened_ms: i64,
    }
    let field = |name: &str| Expr::col((Alias::new("grouped"), Alias::new(name)));
    let snap_field = |name: &str| Expr::col((Alias::new("latest_snap"), Alias::new(name)));
    let totals = Query::select()
        .expr_as(field("artist_period"), "artist_period")
        .expr_as(Expr::col((Artists, Artist::SourceUuid)), "artist_key")
        .expr_as(
            Func::coalesce([
                Expr::col((Artists, Artist::Name)),
                snap_field("snap_artist"),
                Expr::val(""),
            ]),
            "artist_name",
        )
        .expr_as(Func::sum(field("plays")), "plays")
        .expr_as(Func::sum(field("duration")), "listened_ms")
        .from_subquery(grouped, "grouped")
        .join_subquery(
            JoinType::LeftJoin,
            latest_snap,
            Alias::new("latest_snap"),
            snap_field("track_key").eq(field("track_key")),
        )
        .left_join(
            Links,
            Expr::col((Links, Link::TrackUuid)).eq(field("track_key")),
        )
        .left_join(
            Artists,
            Expr::col((Artists, Artist::SourceUuid)).eq(Expr::col((Links, Link::ArtistUuid))),
        )
        .group_by_columns(["artist_period", "artist_key", "artist_name"].map(Alias::new))
        .to_owned();
    let mut leaders = HashMap::<u8, RelatedEntityItem>::new();
    for row in query_models::<Total>(db, &totals).await? {
        let Total {
            artist_period: period,
            artist_key: id,
            artist_name: name,
            plays,
            listened_ms,
        } = row;
        if name.is_empty() {
            continue;
        }
        let key = id.unwrap_or_else(|| format!("snap_artist:{name}"));
        if leaders
            .get(&period)
            .is_none_or(|old| (plays, listened_ms, &old.key) > (old.plays, old.listened_ms, &key))
        {
            leaders.insert(
                period,
                RelatedEntityItem {
                    key,
                    name,
                    plays,
                    listened_ms,
                    completed_plays: None,
                },
            );
        }
    }
    Ok(leaders)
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

// A compilation can have a different artist and cover for every track.
// Use the same tie-breakers as the track chart in both album views.
type TrackScore<'a> = (i64, i64, std::cmp::Reverse<&'a str>);

#[derive(Default)]
struct AlbumAcc<'a> {
    title: &'a str,
    artist: &'a str,
    lead: Option<TrackScore<'a>>,
    cover: Option<(TrackScore<'a>, &'a str)>,
    plays: i64,
    listened_ms: i64,
    completed_plays: i64,
}

impl<'a> AlbumAcc<'a> {
    fn add(&mut self, key: &'a str, track: &TrackAgg, meta: &'a ResolvedTrackMeta) {
        self.plays += track.plays;
        self.listened_ms += track.listened_ms;
        self.completed_plays += track.completed_plays;
        let score = (track.plays, track.listened_ms, std::cmp::Reverse(key));
        if self.lead.is_none_or(|best| score > best) {
            self.lead = Some(score);
            self.title = meta.album_title.as_deref().unwrap_or_default();
            self.artist = meta
                .artist_entries
                .first()
                .map(|(_, name)| name.as_str())
                .unwrap_or_default();
        }
        if let Some(cover) = meta.cover_art_uuid.as_deref()
            && self.cover.is_none_or(|(best, _)| score > best)
        {
            self.cover = Some((score, cover));
        }
    }
}

/// Build artist, album, and track charts along with spread metrics.
fn build_charts_and_spread(
    current_tracks: &HashMap<String, TrackAgg>,
    prev_tracks: &HashMap<String, TrackAgg>,
    meta: &HashMap<String, ResolvedTrackMeta>,
    prev_meta: &HashMap<String, ResolvedTrackMeta>,
    first: &FirstListens,
    range: &ComparableRange,
    limits: ChartLimits,
) -> (TopChartsResponse, SpreadSummary, usize, usize) {
    let current_start_date = range.current.as_ref().map(|r| r.start_date.as_str());
    let ever_first = &first.tracks;
    let mut cur_artists: HashMap<String, (String, i64, i64)> = HashMap::new();
    let mut cur_albums: HashMap<&str, AlbumAcc<'_>> = HashMap::new();

    for (tk, agg) in current_tracks {
        let Some(m) = meta.get(tk) else { continue };
        for (akey, aname) in &m.artist_entries {
            let entry = cur_artists
                .entry(akey.clone())
                .or_insert_with(|| (aname.clone(), 0, 0));
            entry.1 += agg.plays;
            entry.2 += agg.listened_ms;
        }

        if let Some(key) = m.album_key.as_deref() {
            cur_albums.entry(key).or_default().add(tk, agg, m);
        }
    }

    // Previous period rankings for delta calculation
    let mut prev_artist_scores: HashMap<String, (i64, i64)> = HashMap::new();
    let mut prev_album_scores: HashMap<String, (i64, i64)> = HashMap::new();
    let mut prev_track_scores: Vec<(String, i64, i64)> = Vec::new();
    for (tk, agg) in prev_tracks {
        prev_track_scores.push((tk.clone(), agg.plays, agg.listened_ms));
        if let Some(m) = prev_meta.get(tk) {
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

    let prev_artist_credits: i64 = prev_artist_scores.values().map(|(n, _)| *n).sum();
    let prev_top_five_artists_pct = (prev_artist_credits > 0).then(|| {
        let mut plays: Vec<_> = prev_artist_scores.values().map(|(n, _)| *n).collect();
        partial_top_k(&mut plays, 5, |a, b| b.cmp(a));
        100.0 * plays.into_iter().sum::<i64>() as f64 / prev_artist_credits as f64
    });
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

    let returning_artists = cur_artists
        .keys()
        .filter(|k| first.artists.contains_key(*k))
        .count();
    let new_artists = unique_artists - returning_artists;
    let new_artist_plays_pct =
        current_start_date.and_then(|start| first.new_artist_share(current_tracks, meta, start));
    let prev_new_artist_plays_pct = range
        .previous
        .as_ref()
        .and_then(|prev| first.new_artist_share(prev_tracks, prev_meta, &prev.start_date));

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
        artist_credits: cur_artists.values().map(|entry| entry.1).sum(),
        new_artist_plays_pct,
        prev_new_artist_plays_pct,
        prev_top_five_artists_pct,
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
        .map(|(idx, (akey, (name, plays, listened_ms)))| {
            let rank = idx + 1;
            let prev_rank = prev_artist_rank.get(&akey).copied();
            let rank_delta = prev_rank.map(|pr| pr as i32 - rank as i32);
            let is_new_ever = !first.artists.contains_key(&akey);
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
            let prev_rank = prev_album_rank.get(alb_key).copied();
            let rank_delta = prev_rank.map(|pr| pr as i32 - rank as i32);
            let is_new_ever = !first.albums.contains_key(alb_key);
            AlbumChartEntry {
                album_key: alb_key.to_owned(),
                title: acc.title.to_owned(),
                artist: acc.artist.to_owned(),
                cover_art_uuid: acc.cover.map(|(_, uuid)| uuid.to_owned()),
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

/// Q1: Available years/months and the week through the listener's local date.
pub async fn query_jump_list(
    db: &DatabaseConnection,
    today: NaiveDate,
) -> Result<JumpListResponse> {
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

    let week_start =
        format_ymd(today - Duration::days(i64::from(today.weekday().num_days_from_monday())));
    let week_end = format_ymd(today);
    let mut by_year: BTreeMap<i32, ([i64; 12], i64, i64)> = BTreeMap::new();
    let mut total_plays = 0_i64;
    let mut this_week_plays = 0_i64;
    for (date, local_year, local_month, plays, listened_ms) in rows {
        total_plays += i64::from(plays);
        if date >= week_start && date <= week_end {
            this_week_plays += i64::from(plays);
        }
        let entry = by_year.entry(local_year).or_default();
        if (1..=12).contains(&local_month) {
            entry.0[local_month as usize - 1] += i64::from(plays);
        }
        entry.1 += i64::from(plays);
        entry.2 += listened_ms;
    }

    let years = by_year
        .into_iter()
        .rev()
        .map(|(year, (month_plays, plays, listened_ms))| JumpListYear {
            year,
            months: (1..=12)
                .filter(|&m| month_plays[m as usize - 1] > 0)
                .collect(),
            plays,
            listened_ms,
            month_plays,
        })
        .collect();

    Ok(JumpListResponse {
        years,
        earliest_date,
        latest_date,
        total_plays,
        this_week_plays,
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
    // First-listen badges also depend on pending changes before both periods.
    drain_dirty_dates_for_range(
        db,
        None,
        resolved.current.as_ref().map(|r| r.end_date.as_str()),
    )
    .await?;

    let (plays, listened_ms, completed_plays, skipped_plays, partial_plays, active_days) =
        load_daily_kpi_totals(db, resolved.current.as_ref()).await?;
    let (prev_plays, prev_listened_ms, prev_completed_plays) = match resolved.previous.as_ref() {
        Some(prev) => {
            let (p, ms, completed, _, _, _) = load_daily_kpi_totals(db, Some(prev)).await?;
            (p, ms, completed)
        }
        None => (0, 0, 0),
    };

    let cur_tracks = aggregate_tracks_hybrid(db, resolved.current.as_ref()).await?;
    let prev_tracks = match resolved.previous.as_ref() {
        Some(prev) => aggregate_tracks_hybrid(db, Some(prev)).await?,
        None => HashMap::new(),
    };

    let (meta, prev_meta) = resolve_track_metadata_pair(
        db,
        &cur_tracks,
        resolved.current.as_ref(),
        (!prev_tracks.is_empty()).then_some(&prev_tracks),
        resolved.previous.as_ref(),
    )
    .await?;
    let first = load_first_listens(db, &cur_tracks, &meta, &prev_meta, &resolved).await?;
    let (charts, spread, unique_artists, unique_albums) = build_charts_and_spread(
        &cur_tracks,
        &prev_tracks,
        &meta,
        &prev_meta,
        &first,
        &resolved,
        ChartLimits {
            // The distribution groups ranks 1, 2–5, 6–20 and the long tail.
            artists: 20,
            albums: 5,
            tracks: 10,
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
        prev_completed_plays,
        plays_delta_pct: delta_pct(plays, prev_plays),
        listened_ms_delta_pct: delta_pct(listened_ms, prev_listened_ms),
        top_artists: charts.artists,
        top_albums: charts.albums,
        top_tracks: charts.tracks,
        spread,
    })
}

fn calendar_cells(
    rows: impl Iterator<Item = (String, i32, i64)>,
) -> ([u32; 4], Vec<CalendarDayCell>) {
    let mut days: Vec<_> = rows
        .map(|(local_date, plays, listened_ms)| CalendarDayCell {
            local_date,
            plays,
            listened_ms,
            quantile: 0,
        })
        .collect();
    let mut play_counts: Vec<u32> = days.iter().map(|r| r.plays.max(0) as u32).collect();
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

    for day in &mut days {
        let plays = day.plays.max(0) as u32;
        if plays > 0 {
            day.quantile = 1 + quantiles[..3].partition_point(|q| *q < plays) as u8;
        }
    }
    (quantiles, days)
}

// Comparison bars only need dates and totals. Avoid loading hourly and source
// blobs or fetching individual plays for the previous period.
async fn comparison_days(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<Vec<CalendarDayCell>> {
    let Some(prev) = range else {
        return Ok(Vec::new());
    };
    let rows: Vec<(String, i32, i64)> = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalDate)
        .column(history_daily_rollups::Column::Plays)
        .column(history_daily_rollups::Column::ListenedMs)
        .filter(history_daily_rollups::Column::LocalDate.gte(&prev.start_date))
        .filter(history_daily_rollups::Column::LocalDate.lte(&prev.end_date))
        .order_by_asc(history_daily_rollups::Column::LocalDate)
        .into_tuple()
        .all(db)
        .await?;
    Ok(calendar_cells(rows.into_iter()).1)
}

async fn count_sessions(db: &DatabaseConnection, range: Option<&DateRange>) -> Result<u32> {
    let mut query = history_sessions::Entity::find();
    if let Some(r) = range {
        query = query
            .filter(history_sessions::Column::LocalDate.gte(&r.start_date))
            .filter(history_sessions::Column::LocalDate.lte(&r.end_date));
    }
    Ok(query.count(db).await?.min(u64::from(u32::MAX)) as u32)
}

// Prefer the earliest hour on ties. Midnight is a real value, distinct from
// a period with no plays.
fn busiest_hour(hourly: &[u32; 24]) -> Option<u8> {
    let peak = *hourly.iter().max()?;
    hourly
        .iter()
        .position(|&n| n > 0 && n == peak)
        .map(|h| h as u8)
}

fn add_hourly_plays(total: &mut [u32; 24], hourly_blob: &[u8]) {
    for (value, n) in total.iter_mut().zip(decode_hourly_plays(hourly_blob)) {
        *value = value.saturating_add(n);
    }
}

#[derive(Default)]
struct PreviousOverview {
    days: Vec<CalendarDayCell>,
    longest_streak: usize,
    peak_hour: Option<u8>,
    sessions: u32,
    worlds: Vec<SoundWorldShare>,
}

async fn previous_overview(
    db: &DatabaseConnection,
    previous: Option<&DateRange>,
) -> Result<PreviousOverview> {
    use history_daily_rollups::{Column as Day, Entity as Days};
    let Some(prev) = previous else {
        return Ok(PreviousOverview::default());
    };
    let rows: Vec<(String, i32, i64, Vec<u8>)> = Days::find()
        .select_only()
        .columns([
            Day::LocalDate,
            Day::Plays,
            Day::ListenedMs,
            Day::HourlyPlaysBlob,
        ])
        .filter(Day::LocalDate.between(&prev.start_date, &prev.end_date))
        .order_by_asc(Day::LocalDate)
        .into_tuple()
        .all(db)
        .await?;
    if rows.is_empty() {
        return Ok(PreviousOverview::default());
    }
    let dates = rows
        .iter()
        .map(|(date, ..)| date.clone())
        .collect::<Vec<_>>();
    let mut hourly = [0_u32; 24];
    let (_, days) = calendar_cells(rows.into_iter().map(|(date, plays, time, blob)| {
        add_hourly_plays(&mut hourly, &blob);
        (date, plays, time)
    }));
    Ok(PreviousOverview {
        days,
        longest_streak: compute_streaks_and_gaps(&dates).0,
        peak_hour: busiest_hour(&hourly),
        sessions: count_sessions(db, previous).await?,
        worlds: sound_world_history(db, previous).await?.0,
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
        add_hourly_plays(&mut hourly_plays, &row.hourly_plays_blob);
        let s = decode_source_counts(&row.source_counts_blob);
        for (i, &(p, c)) in s.iter().enumerate() {
            source_totals[i].0 += u64::from(p);
            source_totals[i].1 += u64::from(c);
        }
    }

    let peak_hour = busiest_hour(&hourly_plays).unwrap_or(0);
    let dayparts = build_dayparts(&hourly_plays);

    let top_source_context = PlaySourceContext::ALL
        .iter()
        .copied()
        .max_by_key(|ctx| source_totals[ctx.index()].0)
        .unwrap_or(PlaySourceContext::Unknown);

    let (_, days) = calendar_cells(
        daily
            .iter()
            .map(|r| (r.local_date.clone(), r.plays, r.listened_ms)),
    );
    // Use at most two connections. Keep both periods' projection work in
    // sequence, overlapping only the independent, read-only queries.
    let range = resolved.current.as_ref();
    let periods = async {
        let worlds = if daily.is_empty() {
            Default::default()
        } else {
            sound_world_history(db, range).await?
        };
        let previous = previous_overview(db, resolved.previous.as_ref()).await?;
        Ok::<_, anyhow::Error>((worlds, previous))
    };
    let activity = async {
        if daily.is_empty() {
            return Ok((0, SkipDistribution::empty(), None, None));
        }
        let sessions = count_sessions(db, range).await?;
        let skips = if total_skipped == 0 {
            SkipDistribution::empty()
        } else {
            query_skip_distribution(db, range).await?
        };
        let busiest = credits::busiest_artist(db, scope, &days).await?;
        let peak = if total_plays > 0 {
            credits::leading_artist(db, range, Some(peak_hour)).await?
        } else {
            None
        };
        Ok((sessions, skips, busiest, peak))
    };
    let ((worlds, previous), activity) = tokio::try_join!(periods, activity)?;
    let (sound_world_shares, sound_world_timeline) = worlds;
    let (total_sessions, skips, busiest_artist, peak_artist) = activity;
    let SkipDistribution {
        mut skipped_ms,
        skip_route,
        skip_band,
    } = skips;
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
        busiest_artist,
        peak_artist,
        active_days: daily.len(),
        longest_streak,
        hourly_plays,
        peak_hour,
        dayparts,
        sound_world_shares,
        sound_world_timeline,
        days,
        previous_days: previous.days,
        previous_longest_streak: previous.longest_streak,
        previous_peak_hour: previous.peak_hour,
        previous_sound_world_shares: previous.worlds,
        total_sessions,
        previous_sessions: previous.sessions,
        skip_route,
        skip_band,
        completion_rate,
        skip_rate,
        median_skip_ms,
        top_source_context,
    })
}

// Keep the original instant and expose its recorded wall clock, matching the
// date and hour rollups after a time zone change or sync to another device.
fn recorded_timestamp(timestamp: String, offset_minutes: i32) -> String {
    if let Some(offset) = chrono::FixedOffset::east_opt(offset_minutes.saturating_mul(60))
        && let Ok(time) = chrono::DateTime::parse_from_rfc3339(&timestamp)
    {
        return time.with_timezone(&offset).to_rfc3339();
    }
    timestamp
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
    let mut longest_sessions: Vec<SessionSummary> = top_sessions
        .into_iter()
        .map(|s| SessionSummary {
            session_id: s.session_id,
            device_id: s.device_id,
            local_date: s.local_date,
            started_at: s.started_at,
            ended_at: s.ended_at,
            plays: s.plays,
            listened_ms: s.listened_ms,
            skipped_plays: s.skipped_plays,
            segments: Vec::new(),
        })
        .collect();

    if !longest_sessions.is_empty() {
        use playback_history_events::Column as Event;
        let index: HashMap<_, _> = longest_sessions
            .iter()
            .enumerate()
            .map(|(i, s)| (s.session_id.clone(), i))
            .collect();
        let events = playback_history_events::Entity::find()
            .select_only()
            .columns([
                Event::SessionId,
                Event::TrackKey,
                Event::SnapTitle,
                Event::SnapArtist,
                Event::StartedAt,
                Event::EndedAt,
                Event::LocalTzOffsetMin,
                Event::ListenedMs,
                Event::Outcome,
            ])
            .filter(Event::SessionId.is_in(index.keys().cloned()))
            .order_by_asc(Event::StartedAt)
            .into_tuple::<(
                String,
                String,
                String,
                String,
                String,
                String,
                i32,
                i64,
                String,
            )>()
            .all(db)
            .await?;
        for (session_id, track_key, title, artist, start, end, offset, listened_ms, outcome) in
            events
        {
            let Some(&i) = index.get(&session_id) else {
                continue;
            };
            let session = &mut longest_sessions[i];
            // The first and last events may have different offsets on a DST boundary.
            let first = session.started_at == start;
            let started_at = recorded_timestamp(start, offset);
            if first {
                session.started_at.clone_from(&started_at);
            }
            if session.ended_at == end {
                session.ended_at = recorded_timestamp(end, offset);
            }
            session.segments.push(SessionSegment {
                track_key,
                title,
                artist,
                started_at,
                listened_ms,
                outcome: PlayOutcome::from_str_lossy(&outcome),
            });
        }
    }

    let (_, days) = calendar_cells(
        daily
            .into_iter()
            .map(|r| (r.local_date, r.plays, r.listened_ms)),
    );
    let previous_days = comparison_days(db, resolved.previous.as_ref()).await?;
    Ok(ActivityResponse {
        days,
        previous_days,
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
    // First-listen badges also depend on pending changes before both periods.
    drain_dirty_dates_for_range(
        db,
        None,
        resolved.current.as_ref().map(|r| r.end_date.as_str()),
    )
    .await?;

    let cur_tracks = aggregate_tracks_hybrid(db, resolved.current.as_ref()).await?;
    let prev_tracks = match resolved.previous.as_ref() {
        Some(prev) => aggregate_tracks_hybrid(db, Some(prev)).await?,
        None => HashMap::new(),
    };

    let (meta, prev_meta) = resolve_track_metadata_pair(
        db,
        &cur_tracks,
        resolved.current.as_ref(),
        (!prev_tracks.is_empty()).then_some(&prev_tracks),
        resolved.previous.as_ref(),
    )
    .await?;
    let first = load_first_listens(db, &cur_tracks, &meta, &prev_meta, &resolved).await?;
    let (charts, _, _, _) = build_charts_and_spread(
        &cur_tracks,
        &prev_tracks,
        &meta,
        &prev_meta,
        &first,
        &resolved,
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

    let (quantiles, days) = calendar_cells(
        daily
            .iter()
            .map(|r| (r.local_date.clone(), r.plays, r.listened_ms)),
    );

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

    // The initial calendar opens on its latest active day. Selecting another
    // day can use a single-day scope without reloading the entire year.
    let selected_date = selected_date.or_else(|| daily.last().map(|r| r.local_date.as_str()));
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
                    started_at: recorded_timestamp(ev.started_at, ev.local_tz_offset_min),
                    listened_ms: ev.listened_ms,
                    outcome: PlayOutcome::from_str_lossy(&ev.outcome),
                    source_context: PlaySourceContext::from_str_lossy(&ev.source_context),
                })
                .collect(),
        })
    } else {
        None
    };

    let previous_active_days = if let Some(previous) = resolved.previous.as_ref() {
        Some(load_daily_kpi_totals(db, Some(previous)).await?.5)
    } else {
        None
    };
    Ok(CalendarResponse {
        active_days: daily.len(),
        previous_active_days,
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
    completed_plays: i64,
    listened_ms: i64,
}

#[derive(Debug, FromQueryResult)]
struct ToneCoveringRow {
    source_uuid: String,
    bpm: f64,
    tones_json: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ToneJson {
    valence: f64,
    arousal: f64,
    energy: f64,
    danceability: f64,
    acousticness: f64,
    instrumentalness: f64,
}

#[derive(Default)]
struct WeightedTone {
    sums: [f64; 7],
    plays: i64,
}

impl WeightedTone {
    fn add(&mut self, scores: &[f64; 7], plays: i64) {
        for (sum, score) in self.sums.iter_mut().zip(scores) {
            *sum += score * plays as f64;
        }
        self.plays += plays;
    }

    fn profile(self) -> ToneProfile6D {
        let [
            valence,
            arousal,
            energy,
            danceability,
            acousticness,
            instrumentalness,
            avg_bpm,
        ] = self.sums.map(|sum| sum / self.plays.max(1) as f64);
        ToneProfile6D {
            valence,
            arousal,
            energy,
            danceability,
            acousticness,
            instrumentalness,
            avg_bpm,
            analyzed_plays: self.plays,
        }
    }
}

// One bounded pass over played tracks supplies both profiles. The full-period
// weights are requested only on entry; changing the hour reads its tracks only.
async fn clock_tones(
    db: &DatabaseConnection,
    hour: &[HourTrackCountRow],
    range: Option<&DateRange>,
    include_period: bool,
) -> Result<(ToneProfile6D, Option<ToneProfile6D>)> {
    let mut hour_tone = WeightedTone::default();
    let mut period_tone = WeightedTone::default();
    if (!include_period && hour.is_empty())
        || media_analysis_semantic_tone::Entity::find()
            .select_only()
            .column(media_analysis_semantic_tone::Column::Id)
            .into_tuple::<i32>()
            .one(db)
            .await?
            .is_none()
    {
        return Ok((hour_tone.profile(), None));
    }
    let weights: HashMap<_, _> = hour
        .iter()
        .map(|r| (r.track_key.as_str(), r.plays))
        .collect();
    let period = if include_period {
        Some(aggregate_track_plays_hybrid(db, range).await?)
    } else {
        None
    };
    let keys: Vec<&str> = if let Some(all) = &period {
        let mut union: Vec<&str> = all.keys().map(String::as_str).collect();
        for &key in weights.keys() {
            if !all.contains_key(key) {
                union.push(key);
            }
        }
        union
    } else {
        weights.keys().copied().collect()
    };
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        use media_analysis_semantic_tone::{Column as T, Entity as Tone};
        let rows = media_files::Entity::find()
            .select_only()
            .column(media_files::Column::SourceUuid)
            .column_as(Expr::col((Tone, T::Bpm)), "bpm")
            .column_as(Expr::col((Tone, T::TonesJson)), "tones_json")
            .join(
                JoinType::InnerJoin,
                media_files::Entity::belongs_to(Tone)
                    .from(media_files::Column::Id)
                    .to(T::FileId)
                    .into(),
            )
            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().copied()))
            .filter(current_semantic_tone_condition())
            .into_model::<ToneCoveringRow>()
            .all(db)
            .await?;
        for row in rows {
            let Ok(tone) = serde_json::from_str::<ToneJson>(&row.tones_json) else {
                continue;
            };
            let scores = [
                tone.valence,
                tone.arousal,
                tone.energy,
                tone.danceability,
                tone.acousticness,
                tone.instrumentalness,
                row.bpm,
            ];
            if !scores.iter().all(|n| n.is_finite()) {
                continue;
            }
            if let Some(&plays) = weights.get(row.source_uuid.as_str()) {
                hour_tone.add(&scores, plays);
            }
            if let Some(agg) = period.as_ref().and_then(|all| all.get(&row.source_uuid)) {
                period_tone.add(&scores, agg.plays);
            }
        }
    }
    Ok((
        hour_tone.profile(),
        include_period.then(|| period_tone.profile()),
    ))
}

/// Q7: The initial clock opens at its busiest hour with a period baseline.
/// Explicit selections return just that hour's tone and top tracks unless
/// `include_period_tone` is requested via `query_deep_clock_with_baseline`.
pub async fn query_deep_clock(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    selected_hour: Option<u8>,
) -> Result<ClockResponse> {
    query_deep_clock_with_baseline(
        db,
        scope,
        today_local_date,
        selected_hour,
        selected_hour.is_none(),
    )
    .await
}

/// Q7 variant allowing full Clock report loads to request `period_tone` even
/// when `selected_hour` is preserved across refreshes or has zero plays.
pub async fn query_deep_clock_with_baseline(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
    selected_hour: Option<u8>,
    include_period_tone: bool,
) -> Result<ClockResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let daily = load_daily_rollups(db, resolved.current.as_ref()).await?;
    let mut hourly_plays = [0_u32; 24];
    for row in &daily {
        add_hourly_plays(&mut hourly_plays, &row.hourly_plays_blob);
    }
    let dayparts = build_dayparts(&hourly_plays);

    let mut period_tone = None;
    let requested = selected_hour.or_else(|| busiest_hour(&hourly_plays));
    let selected_hour_detail = if let Some(hour) = requested.filter(|&h| h < 24) {
        // Restrict by indexed local hour and date before grouping by track.
        let mut q = playback_history_events::Entity::find()
            .select_only()
            .column(playback_history_events::Column::TrackKey)
            .expr_as(
                Func::count(Expr::col(playback_history_events::Column::TrackKey)),
                "plays",
            )
            .expr_as(
                Func::sum(
                    Expr::case(
                        playback_history_events::Column::Outcome
                            .is_in(["played_through", "completed"]),
                        1,
                    )
                    .finally(0),
                ),
                "completed_plays",
            )
            .expr_as(
                Func::sum(Expr::col(playback_history_events::Column::ListenedMs)),
                "listened_ms",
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
        let completed_plays = hour_rows.iter().map(|r| r.completed_plays).sum();
        let (tone_profile, baseline) = clock_tones(
            db,
            &hour_rows,
            resolved.current.as_ref(),
            include_period_tone,
        )
        .await?;
        period_tone = baseline;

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
                        listened_ms: r.listened_ms,
                        completed_plays: r.completed_plays,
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
        let meta = resolve_track_metadata(db, &top_agg, resolved.current.as_ref()).await?;

        let top_tracks = top_keys
            .into_iter()
            .enumerate()
            .map(|(idx, tk)| {
                let plays = top_agg.get(&tk).map(|a| a.plays).unwrap_or(0);
                let m = meta.get(&tk);
                TrackChartEntry {
                    track_key: tk.clone(),
                    title: m.map(|x| x.title.clone()).unwrap_or_else(|| tk.clone()),
                    artist: m
                        .and_then(|x| x.artist_entries.first().map(|(_, n)| n.clone()))
                        .unwrap_or_default(),
                    album: m.and_then(|x| x.album_title.clone()).unwrap_or_default(),
                    cover_art_uuid: m.and_then(|x| x.cover_art_uuid.clone()),
                    plays,
                    listened_ms: top_agg.get(&tk).map_or(0, |a| a.listened_ms),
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
            completed_plays,
            tone_profile,
            top_tracks,
        })
    } else {
        None
    };

    if period_tone.is_none() && include_period_tone && hourly_plays.iter().any(|&c| c > 0) {
        let (_, baseline) = clock_tones(db, &[], resolved.current.as_ref(), true).await?;
        period_tone = baseline;
    }

    Ok(ClockResponse {
        hourly_plays,
        dayparts,
        selected_hour: selected_hour_detail,
        period_tone,
    })
}

fn world_shares(
    by_sector: impl IntoIterator<Item = (String, (i64, i64))>,
    total_plays: i64,
) -> Vec<SoundWorldShare> {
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

#[derive(Debug, FromQueryResult)]
struct SoundWorldBucketRow {
    year_month: String,
    sector_id: String,
    plays: i64,
    listened_ms: i64,
}

// One grouped read supplies both levels of the overview. Avoid materializing
// every played track and issuing another sector lookup per batch of track IDs.
async fn sound_world_history(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<(Vec<SoundWorldShare>, Vec<SoundWorldTimeBucket>)> {
    // Keep projection candidates and the chart on the exact same boundaries.
    // A monthly band would hide changes within a week or month, so short
    // periods group by the event's recorded local day.
    let daily = if let Some(r) = range {
        let (start, end) = r.parse_bounds()?;
        (end - start).num_days() < 31
    } else {
        false
    };
    let parts = match range {
        Some(r) if daily => Some(HybridRangeParts {
            interior: None,
            boundaries: vec![r.clone()],
        }),
        Some(r) => Some(split_hybrid_range(r)?),
        None => None,
    };
    ensure_played_projections(db, parts.as_ref()).await?;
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
            )
            .filter(current_world_condition());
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

    match parts {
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
        Some(HybridRangeParts {
            interior,
            boundaries,
        }) => {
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
                let b_rows: Vec<(String, String, i64, i64)> =
                    playback_history_events::Entity::find()
                        .select_only()
                        .column(playback_history_events::Column::LocalDate)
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
                        .filter(current_world_condition())
                        .filter(playback_history_events::Column::LocalDate.gte(&b.start_date))
                        .filter(playback_history_events::Column::LocalDate.lte(&b.end_date))
                        .group_by(playback_history_events::Column::LocalDate)
                        .group_by(Expr::col((
                            media_semantic_map_coords::Entity,
                            media_semantic_map_coords::Column::SectorId,
                        )))
                        .into_tuple()
                        .all(db)
                        .await?;
                for (date, sector_id, plays, listened_ms) in b_rows {
                    let bucket = if daily {
                        date
                    } else {
                        b.start_date[..7].to_owned()
                    };
                    let entry = bucket_map
                        .entry(bucket)
                        .or_default()
                        .entry(sector_id)
                        .or_insert((0, 0));
                    entry.0 += plays;
                    entry.1 += listened_ms;
                }
            }
        }
    }

    let mut totals = BTreeMap::<String, (i64, i64)>::new();
    let sound_world_timeline = bucket_map
        .into_iter()
        .map(|(bucket_label, entries)| {
            for (sector, (plays, ms)) in &entries {
                let sum = totals.entry(sector.clone()).or_default();
                sum.0 += *plays;
                sum.1 += *ms;
            }
            let total: i64 = entries.values().map(|(p, _)| *p).sum();
            let sectors = world_shares(entries, total);
            SoundWorldTimeBucket {
                bucket_label,
                sectors,
            }
        })
        .collect();

    let total = totals.values().map(|(plays, _)| *plays).sum();
    Ok((world_shares(totals, total), sound_world_timeline))
}

#[derive(Debug, FromQueryResult)]
struct ReleaseRecord {
    source_uuid: String,
    original_release_date: Option<String>,
    release_date: Option<String>,
    album_uuid: Option<String>,
    album_title: Option<String>,
}

#[derive(Default)]
struct ReleaseTotals {
    plays: i64,
    unique_tracks: usize,
    albums: HashMap<String, RelatedEntityItem>,
}

// Dates and the album assignment come from one indexed query per chunk of
// played tracks. Left joins preserve tracks that no longer belong to an album.
async fn release_history(
    db: &DatabaseConnection,
    tracks: &HashMap<String, TrackPlayAgg>,
    current_year: i32,
) -> Result<Vec<ReleaseYearBucket>> {
    use music_metadata::audio::{Column as A, Entity as Audio};
    use portable_albums::{Column as Album, Entity as Albums};
    use track_album_sources::{Column as Link, Entity as Links};
    let keys: Vec<&str> = tracks.keys().map(String::as_str).collect();
    let mut totals = BTreeMap::<i32, ReleaseTotals>::new();
    for chunk in keys.chunks(SQLITE_IN_CHUNK) {
        let rows = media_files::Entity::find()
            .select_only()
            .column(media_files::Column::SourceUuid)
            .column_as(
                Expr::col((Audio, A::OriginalReleaseDate)),
                "original_release_date",
            )
            .column_as(Expr::col((Audio, A::ReleaseDate)), "release_date")
            .column_as(Expr::col((Links, Link::AlbumUuid)), "album_uuid")
            .column_as(Expr::col((Albums, Album::Name)), "album_title")
            .join(
                JoinType::InnerJoin,
                media_files::Entity::belongs_to(Audio)
                    .from(media_files::Column::Id)
                    .to(A::FileId)
                    .into(),
            )
            .join(
                JoinType::LeftJoin,
                media_files::Entity::belongs_to(Links)
                    .from(media_files::Column::SourceUuid)
                    .to(Link::TrackUuid)
                    .into(),
            )
            .join(
                JoinType::LeftJoin,
                Links::belongs_to(Albums)
                    .from(Link::AlbumUuid)
                    .to(Album::SourceUuid)
                    .into(),
            )
            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().copied()))
            .into_model::<ReleaseRecord>()
            .all(db)
            .await?;
        for row in rows {
            let valid_year = |raw: Option<&str>| {
                raw.and_then(extract_year)
                    .filter(|year| (1..=current_year).contains(year))
            };
            let year = valid_year(row.original_release_date.as_deref())
                .or_else(|| valid_year(row.release_date.as_deref()));
            if let Some(year) = year
                && let Some(agg) = tracks.get(&row.source_uuid)
            {
                let entry = totals.entry(year).or_default();
                entry.plays += agg.plays;
                entry.unique_tracks += 1;
                if let (Some(key), Some(name)) = (row.album_uuid, row.album_title) {
                    let album = entry
                        .albums
                        .entry(key.clone())
                        .or_insert(RelatedEntityItem {
                            completed_plays: None,
                            key,
                            name,
                            plays: 0,
                            listened_ms: 0,
                        });
                    album.plays += agg.plays;
                    album.listened_ms += agg.listened_ms;
                }
            }
        }
    }
    Ok(totals
        .into_iter()
        .map(|(release_year, year)| {
            let mut albums = year.albums.into_values().collect();
            partial_top_k(&mut albums, 3, |a, b| {
                b.plays
                    .cmp(&a.plays)
                    .then_with(|| b.listened_ms.cmp(&a.listened_ms))
                    .then_with(|| a.key.cmp(&b.key))
            });
            ReleaseYearBucket {
                release_year,
                plays: year.plays,
                unique_tracks: year.unique_tracks,
                albums,
            }
        })
        .collect())
}

/// Q8: Deep Taste page (sound worlds, four seasons and dated releases).
pub async fn query_deep_taste(
    db: &DatabaseConnection,
    scope: &PeriodScope,
    today_local_date: NaiveDate,
) -> Result<TasteResponse> {
    let resolved = ComparableRange::resolve(scope, today_local_date)?;
    drain_for_comparable(db, &resolved).await?;

    let tracks = aggregate_track_plays_hybrid(db, resolved.current.as_ref()).await?;
    let (sound_worlds, sound_world_timeline) =
        sound_world_history(db, resolved.current.as_ref()).await?;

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

    let release_years = release_history(db, &tracks, today_local_date.year()).await?;
    let previous_sound_worlds = if let Some(previous) = resolved.previous.as_ref() {
        sound_world_history(db, Some(previous)).await?.0
    } else {
        Vec::new()
    };
    Ok(TasteResponse {
        sound_worlds,
        previous_sound_worlds,
        sound_world_timeline,
        seasons,
        release_years,
    })
}

fn extract_year(date_str: &str) -> Option<i32> {
    date_str.get(..4)?.parse::<i32>().ok()
}

struct SkipDistribution {
    skipped_ms: Vec<i64>,
    skip_route: Vec<u32>,
    skip_band: Vec<u32>,
}

impl SkipDistribution {
    fn empty() -> Self {
        Self {
            skipped_ms: Vec::new(),
            skip_route: vec![0; 36],
            skip_band: vec![0; 40],
        }
    }
}

/// Read each skip once and retain only the times needed for the median and IQR.
/// The recorded duration survives edits and removal of a track from the library.
async fn query_skip_distribution(
    db: &DatabaseConnection,
    range: Option<&DateRange>,
) -> Result<SkipDistribution> {
    let mut q = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::ListenedMs)
        .column(playback_history_events::Column::TrackDurationMs)
        .filter(playback_history_events::Column::Outcome.eq("skipped"));
    if let Some(r) = range {
        q = q
            .filter(playback_history_events::Column::LocalDate.gte(&r.start_date))
            .filter(playback_history_events::Column::LocalDate.lte(&r.end_date));
    }
    let mut rows = q.into_tuple::<(i64, i64)>().stream(db).await?;
    let mut distribution = SkipDistribution::empty();
    while let Some((ms, duration_ms)) = rows.try_next().await? {
        distribution.skipped_ms.push(ms);
        let bucket = (ms.max(0) / 5_000).min(35) as usize;
        let route = &mut distribution.skip_route[bucket];
        *route = route.saturating_add(1);
        if duration_ms > 0 {
            // Integer division gives floor at each 2.5% boundary. A skip at
            // or past the end of the recording belongs in the final interval.
            let progress = i128::from(ms.max(0)) * 40 / i128::from(duration_ms);
            let bucket = progress.min(39) as usize;
            let band = &mut distribution.skip_band[bucket];
            *band = band.saturating_add(1);
        }
    }
    Ok(distribution)
}

fn source_stats(source_totals: &[(i64, i64); 7]) -> Vec<SourceWordStat> {
    PlaySourceContext::ALL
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
        .collect()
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

    let source_words = source_stats(&source_totals);

    let SkipDistribution {
        mut skipped_ms,
        skip_route,
        skip_band,
    } = query_skip_distribution(db, resolved.current.as_ref()).await?;
    let median_skip_ms = compute_median_i64(&mut skipped_ms);
    let skip_stretch_ms = compute_iqr_i64(&mut skipped_ms);

    // Cover-to-Cover albums (`plays >= 8`)
    let tracks = aggregate_tracks_hybrid(db, resolved.current.as_ref()).await?;
    let meta = resolve_track_metadata(db, &tracks, resolved.current.as_ref()).await?;
    let mut album_acc: HashMap<&str, AlbumAcc<'_>> = HashMap::new();
    for (tk, agg) in &tracks {
        if let Some(m) = meta.get(tk)
            && let Some(key) = m.album_key.as_deref()
        {
            album_acc.entry(key).or_default().add(tk, agg, m);
        }
    }

    let mut cover_to_cover_albums: Vec<CoverToCoverAlbum> = album_acc
        .into_iter()
        .filter(|(_, album)| album.plays >= 8)
        .map(|(key, album)| CoverToCoverAlbum {
            album_key: key.to_owned(),
            title: album.title.to_owned(),
            artist: album.artist.to_owned(),
            plays: album.plays,
            completed_plays: album.completed_plays,
            completion_rate: album.completed_plays as f64 / album.plays as f64 * 100.0,
        })
        .collect();
    cover_to_cover_albums.sort_by(|a, b| {
        b.completion_rate
            .total_cmp(&a.completion_rate)
            .then_with(|| b.plays.cmp(&a.plays))
            .then_with(|| a.album_key.cmp(&b.album_key))
    });

    let (previous_played_through, previous_skipped, previous_partial) =
        if let Some(previous) = resolved.previous.as_ref() {
            let (_, _, completed, skipped, partial, _) =
                load_daily_kpi_totals(db, Some(previous)).await?;
            (completed, skipped, partial)
        } else {
            (0, 0, 0)
        };
    Ok(HabitsResponse {
        previous_played_through,
        previous_skipped,
        previous_partial,
        played_through,
        partial,
        skipped,
        completion_rate,
        skip_rate,
        source_words,
        skip_route,
        skip_band,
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

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ConnectionTrait, Database};

    async fn setup_history_test_db() -> Result<DatabaseConnection> {
        use migration::{Migrator, MigratorTrait};
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        Ok(db)
    }

    #[tokio::test]
    async fn previous_period_event_fallback_stays_within_period_bounds() -> Result<()> {
        let db = setup_history_test_db().await?;
        // Deleted track (not in media_files): prior period play had blank artist/album,
        // while a later play in the current period recorded non-empty artist/album snapshots.
        db.execute_unprepared(
            "INSERT INTO playback_history_events
                (event_uuid, media_source_kind, track_key, device_id, started_at, ended_at, local_tz_offset_min, local_date, local_hour, listened_ms, track_duration_ms, outcome, source_context, session_id, snap_title, snap_artist, snap_album)
             VALUES
                ('ev-prev', 'local', 'deleted-track', 'dev-1', '2026-01-10T09:57:00Z', '2026-01-10T10:00:00Z', 0, '2026-01-10', 10, 180000, 180000, 'completed', 'unknown', 'sess-1', 'Old Title', '', ''),
                ('ev-curr', 'local', 'deleted-track', 'dev-1', '2026-02-10T09:57:00Z', '2026-02-10T10:00:00Z', 0, '2026-02-10', 10, 180000, 180000, 'completed', 'unknown', 'sess-2', 'New Title', 'Later Artist', 'Later Album');",
        )
        .await?;

        let prev_range = DateRange {
            start_date: "2026-01-01".to_owned(),
            end_date: "2026-01-31".to_owned(),
        };
        let curr_range = DateRange {
            start_date: "2026-02-01".to_owned(),
            end_date: "2026-02-28".to_owned(),
        };
        let blank_agg = TrackAgg {
            plays: 1,
            listened_ms: 180_000,
            completed_plays: 1,
            skipped_plays: 0,
            first_local_date: "2026-01-10".to_owned(),
            latest_ts: "2026-01-10T10:00:00Z".to_owned(),
            latest_monthly_ym: None,
            snap_title: String::new(),
            snap_artist: String::new(),
            snap_album: String::new(),
        };
        let curr_tracks = HashMap::from([("deleted-track".to_owned(), blank_agg.clone())]);
        let prev_tracks = HashMap::from([("deleted-track".to_owned(), blank_agg)]);

        let (curr_meta, prev_meta) = resolve_track_metadata_pair(
            &db,
            &curr_tracks,
            Some(&curr_range),
            Some(&prev_tracks),
            Some(&prev_range),
        )
        .await?;

        let curr = &curr_meta["deleted-track"];
        assert_eq!(curr.title, "New Title");
        assert_eq!(
            curr.artist_entries,
            vec![(
                "snap_artist:Later Artist".to_owned(),
                "Later Artist".to_owned()
            )]
        );
        assert_eq!(curr.album_title.as_deref(), Some("Later Album"));

        let prev = &prev_meta["deleted-track"];
        assert_eq!(prev.title, "Old Title");
        assert_eq!(
            prev.artist_entries,
            vec![(
                "snap_artist:Unknown Artist".to_owned(),
                "Unknown Artist".to_owned()
            )]
        );
        assert_eq!(prev.album_title, None);
        Ok(())
    }

    #[tokio::test]
    async fn clock_tones_includes_selected_hour_track_missing_from_period_rollup() -> Result<()> {
        let db = setup_history_test_db().await?;
        let version = semantic_tone::CURRENT_ANALYSIS_VERSION;
        let tones_json = r#"{"valence":0.8,"arousal":0.7,"energy":0.6,"danceability":0.5,"acousticness":0.4,"instrumentalness":0.3}"#;
        db.execute_unprepared(&format!(
            "INSERT INTO media_files (id, directory, file_name, extension, file_hash, last_modified, sample_rate, duration, local_available, source_uuid, content_hash, content_size)
             VALUES (1, '', 'hour.flac', 'flac', 'h1', '2026-03-01', 44100, 180.0, 1, 'track-hour-only', 'h1', 100);
             INSERT INTO media_analysis_semantic_tone (id, file_id, analysis_version, source_hash, source_size, source_uuid, model_sha256, bpm, bpm_confidence, feel_hz, key_id, tones_json, channels_json, tags_json, embedding_dim, embedding_blob, updated_at)
             VALUES (1, 1, {version}, 'h1', 100, 'tone-hour-only', 'sha', 120.0, 0.9, 2.0, 0, '{tones_json}', '{{}}', '[]', 0, X'', '2026-03-01T00:00:00Z');"
        ))
        .await?;

        let hour_rows = vec![HourTrackCountRow {
            track_key: "track-hour-only".to_owned(),
            plays: 2,
            listened_ms: 360_000,
            completed_plays: 2,
        }];
        // Range has no events or rollups (simulating a play committed after the rollup drain
        // that appears in the selected hour but not in the period aggregate).
        let range = DateRange {
            start_date: "2026-03-01".to_owned(),
            end_date: "2026-03-31".to_owned(),
        };
        let (hour_tone, period_tone) = clock_tones(&db, &hour_rows, Some(&range), true).await?;

        assert_eq!(hour_tone.analyzed_plays, 2);
        assert!((hour_tone.valence - 0.8).abs() < 1e-6);
        assert!((hour_tone.avg_bpm - 120.0).abs() < 1e-6);
        let period_tone = period_tone.expect("period tone should be returned");
        assert_eq!(period_tone.analyzed_plays, 0);
        Ok(())
    }
}
