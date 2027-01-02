use std::sync::{Arc, LazyLock};

use anyhow::{Result, anyhow};
use chrono::{Local, NaiveDate};
use database::actions::history::{
    ActiveCosmosPipeline, ActivityResponse, AlbumChartEntry, ArtistChartEntry, ArtistGrouping,
    BiggestDayEntry, CalendarDayCell, CalendarResponse, ClockResponse, ComparableRange,
    CosmosJourneyMode, CosmosMemoryIndex, CosmosNearbyIndex, CosmosNodeDetail, CosmosSteerResult,
    CoverToCoverAlbum, DateRange, DayEventEntry, DaypartSummary, HabitsResponse, HistoryEntityKind,
    HistoryEntityRef, LOCAL_COSMOS_PIPELINE, PeriodScope, PlayOutcome, PlaySourceContext,
    PlayStripBin, RecordingPolicy, RelatedEntityItem, ReleaseYearBucket, SeasonSummary,
    SelectedDayDetail, SelectedHourDetail, SessionSegment, SessionSummary, SoundWorldShare,
    SoundWorldTimeBucket, SourceWordStat, SpreadSummary, TasteResponse, TimelineDayEntry,
    ToneProfile6D, TopChartsResponse, TrackChartEntry, delete_playback_event,
    delete_playback_events_in_range, parse_ymd, query_artist_leaders, query_cosmos_init,
    query_cosmos_journeys, query_cosmos_node_detail, query_cosmos_preview_cached,
    query_deep_activity, query_deep_calendar, query_deep_clock_with_baseline, query_deep_habits,
    query_deep_taste, query_deep_top_charts, query_entity_flyout, query_history_diagnostics,
    query_jump_list, query_local_cosmos_map, query_overview_core, query_overview_lazy,
    query_timeline_page,
};
use database::library_registry::LibraryAccess;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
    Session, Signal,
    library_pool::LibraryHandle,
    messages::*,
    node::NodeContext,
    request_error::ExpectedRequestError,
    utils::{GlobalParams, ParamsExtractor, require_library},
};

/// Invalidate only the local UI's views of the library that changed.
pub(crate) fn notify_history_changed(node: &NodeContext, library: &LibraryHandle) {
    node.gui_broadcaster.broadcast(&HistoryChanged {
        record_id: library.descriptor.record_id.0.to_string(),
    });
}

static HISTORY_READ_SEMAPHORE: LazyLock<Semaphore> = LazyLock::new(|| {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    const PERMITS: usize = 1;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    const PERMITS: usize = 2;
    Semaphore::new(PERMITS)
});

async fn acquire_read_permit() -> Result<tokio::sync::SemaphorePermit<'static>> {
    HISTORY_READ_SEMAPHORE
        .acquire()
        .await
        .map_err(|_| anyhow!("History read semaphore closed"))
}

pub(super) const MAX_ENTITY_KEY_LEN: usize = 1024;
const MAX_PIPELINE_SHA256_LEN: usize = 128;
const MAX_COSMOS_STEER_WEIGHTS: usize = 1024;

fn resolve_today(today_local_date: Option<&str>) -> Result<NaiveDate> {
    match today_local_date {
        Some(raw) if !raw.trim().is_empty() => parse_ymd(raw).map_err(|error| {
            ExpectedRequestError::invalid_input(format!("Invalid today_local_date: {error}")).into()
        }),
        _ => Ok(Local::now().date_naive()),
    }
}

fn validate_scope(scope: &PeriodScope, today: NaiveDate) -> Result<()> {
    ComparableRange::resolve(scope, today)
        .map(|_| ())
        .map_err(|error| {
            ExpectedRequestError::invalid_input(format!("Invalid history scope: {error}")).into()
        })
}

fn validate_pipeline(pipeline_sha256: &str) -> Result<()> {
    if pipeline_sha256.trim().is_empty() {
        return Err(
            ExpectedRequestError::invalid_input("pipeline_sha256 must not be empty").into(),
        );
    }
    if pipeline_sha256.len() > MAX_PIPELINE_SHA256_LEN {
        return Err(ExpectedRequestError::invalid_input(format!(
            "pipeline_sha256 exceeds {MAX_PIPELINE_SHA256_LEN} bytes"
        ))
        .into());
    }
    Ok(())
}

fn to_u32_clamped(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn finite_f64(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

fn finite_opt_f64(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite())
}

fn finite_f32(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

// ---------------------------------------------------------------------------
// Conversion helpers: Rinf DTOs <-> database::actions::history domain types
// ---------------------------------------------------------------------------

impl From<&HistoryPeriodScope> for PeriodScope {
    fn from(scope: &HistoryPeriodScope) -> Self {
        match scope {
            HistoryPeriodScope::Year { year } => Self::Year { year: *year },
            HistoryPeriodScope::Month { year, month } => Self::Month {
                year: *year,
                month: *month,
            },
            HistoryPeriodScope::Week { iso_week_start } => Self::Week {
                iso_week_start: iso_week_start.clone(),
            },
            HistoryPeriodScope::All => Self::All,
            HistoryPeriodScope::RollingDays { days } => Self::RollingDays { days: *days },
            HistoryPeriodScope::Custom {
                start_date,
                end_date,
            } => Self::Custom {
                start_date: start_date.clone(),
                end_date: end_date.clone(),
            },
        }
    }
}

impl From<HistoryEntityKindSignal> for HistoryEntityKind {
    fn from(kind: HistoryEntityKindSignal) -> Self {
        match kind {
            HistoryEntityKindSignal::Artist => Self::Artist,
            HistoryEntityKindSignal::Album => Self::Album,
            HistoryEntityKindSignal::Track => Self::Track,
        }
    }
}

impl From<HistoryEntityKind> for HistoryEntityKindSignal {
    fn from(kind: HistoryEntityKind) -> Self {
        match kind {
            HistoryEntityKind::Artist => Self::Artist,
            HistoryEntityKind::Album => Self::Album,
            HistoryEntityKind::Track => Self::Track,
        }
    }
}

impl From<&HistoryEntityRefSignal> for HistoryEntityRef {
    fn from(entity: &HistoryEntityRefSignal) -> Self {
        Self {
            kind: entity.kind.into(),
            key: entity.key.clone(),
        }
    }
}

impl From<HistoryEntityRef> for HistoryEntityRefSignal {
    fn from(entity: HistoryEntityRef) -> Self {
        Self {
            kind: entity.kind.into(),
            key: entity.key,
        }
    }
}

impl From<PlayOutcome> for HistoryPlayOutcome {
    fn from(outcome: PlayOutcome) -> Self {
        match outcome {
            PlayOutcome::PlayedThrough => Self::PlayedThrough,
            PlayOutcome::Partial => Self::Partial,
            PlayOutcome::Skipped => Self::Skipped,
        }
    }
}

impl From<PlaySourceContext> for HistoryPlaySourceContext {
    fn from(context: PlaySourceContext) -> Self {
        match context {
            PlaySourceContext::Album => Self::Album,
            PlaySourceContext::Playlist => Self::Playlist,
            PlaySourceContext::Mix => Self::Mix,
            PlaySourceContext::Cosmos => Self::Cosmos,
            PlaySourceContext::Search => Self::Search,
            PlaySourceContext::Queue => Self::Queue,
            PlaySourceContext::Unknown => Self::Unknown,
        }
    }
}

impl From<HistoryRecordingPolicy> for RecordingPolicy {
    fn from(policy: HistoryRecordingPolicy) -> Self {
        match policy {
            HistoryRecordingPolicy::Normal => Self::Normal,
            HistoryRecordingPolicy::Incognito => Self::Incognito,
        }
    }
}

impl From<RecordingPolicy> for HistoryRecordingPolicy {
    fn from(policy: RecordingPolicy) -> Self {
        match policy {
            RecordingPolicy::Normal => Self::Normal,
            RecordingPolicy::Incognito => Self::Incognito,
        }
    }
}

impl From<DateRange> for HistoryDateRange {
    fn from(range: DateRange) -> Self {
        Self {
            start_date: range.start_date,
            end_date: range.end_date,
        }
    }
}

impl From<ComparableRange> for HistoryComparableRange {
    fn from(range: ComparableRange) -> Self {
        Self {
            current: range.current.map(Into::into),
            previous: range.previous.map(Into::into),
        }
    }
}

impl From<SpreadSummary> for HistorySpreadSummary {
    fn from(s: SpreadSummary) -> Self {
        Self {
            artist_credits: s.artist_credits,
            new_artist_plays_pct: s.new_artist_plays_pct.map(finite_f64),
            prev_new_artist_plays_pct: s.prev_new_artist_plays_pct.map(finite_f64),
            prev_top_five_artists_pct: s.prev_top_five_artists_pct.map(finite_f64),
            new_plays: s.new_plays,
            returning_plays: s.returning_plays,
            new_plays_pct: finite_f64(s.new_plays_pct),
            returning_plays_pct: finite_f64(s.returning_plays_pct),
            new_tracks: to_u32_clamped(s.new_tracks),
            returning_tracks: to_u32_clamped(s.returning_tracks),
            new_artists: to_u32_clamped(s.new_artists),
            returning_artists: to_u32_clamped(s.returning_artists),
            new_artists_pct: finite_f64(s.new_artists_pct),
            returning_artists_pct: finite_f64(s.returning_artists_pct),
        }
    }
}

impl From<ArtistChartEntry> for HistoryArtistChartEntry {
    fn from(e: ArtistChartEntry) -> Self {
        Self {
            artist_key: e.artist_key,
            name: e.name,
            plays: e.plays,
            listened_ms: e.listened_ms,
            rank: to_u32_clamped(e.rank),
            prev_rank: e.prev_rank.map(to_u32_clamped),
            rank_delta: e.rank_delta,
            is_new_ever: e.is_new_ever,
        }
    }
}

impl From<AlbumChartEntry> for HistoryAlbumChartEntry {
    fn from(e: AlbumChartEntry) -> Self {
        Self {
            album_key: e.album_key,
            title: e.title,
            artist: e.artist,
            cover_art_uuid: e.cover_art_uuid,
            plays: e.plays,
            listened_ms: e.listened_ms,
            rank: to_u32_clamped(e.rank),
            prev_rank: e.prev_rank.map(to_u32_clamped),
            rank_delta: e.rank_delta,
            is_new_ever: e.is_new_ever,
        }
    }
}

impl From<TrackChartEntry> for HistoryTrackChartEntry {
    fn from(e: TrackChartEntry) -> Self {
        Self {
            track_key: e.track_key,
            title: e.title,
            artist: e.artist,
            album: e.album,
            cover_art_uuid: e.cover_art_uuid,
            plays: e.plays,
            listened_ms: e.listened_ms,
            rank: to_u32_clamped(e.rank),
            prev_rank: e.prev_rank.map(to_u32_clamped),
            rank_delta: e.rank_delta,
            is_new_ever: e.is_new_ever,
        }
    }
}

impl From<DaypartSummary> for HistoryDaypartSummary {
    fn from(d: DaypartSummary) -> Self {
        Self {
            name: d.name,
            start_hour: d.start_hour,
            end_hour: d.end_hour,
            plays: d.plays,
            share_pct: finite_f64(d.share_pct),
        }
    }
}

impl From<SoundWorldShare> for HistorySoundWorldShare {
    fn from(s: SoundWorldShare) -> Self {
        Self {
            sector_id: s.sector_id,
            plays: s.plays,
            listened_ms: s.listened_ms,
            share_pct: finite_f64(s.share_pct),
        }
    }
}

impl From<SessionSegment> for HistorySessionSegment {
    fn from(s: SessionSegment) -> Self {
        Self {
            track_key: s.track_key,
            title: s.title,
            artist: s.artist,
            started_at: s.started_at,
            listened_ms: s.listened_ms,
            outcome: s.outcome.into(),
        }
    }
}

impl From<SessionSummary> for HistorySessionSummary {
    fn from(s: SessionSummary) -> Self {
        Self {
            session_id: s.session_id,
            device_id: s.device_id,
            local_date: s.local_date,
            started_at: s.started_at,
            ended_at: s.ended_at,
            plays: s.plays,
            listened_ms: s.listened_ms,
            skipped_plays: s.skipped_plays,
            segments: s.segments.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<ActivityResponse> for HistoryActivityPayload {
    fn from(a: ActivityResponse) -> Self {
        let mut heatmap = Vec::with_capacity(7 * 24);
        for row in a.heatmap_7x24 {
            heatmap.extend_from_slice(&row);
        }
        Self {
            heatmap_7x24: heatmap,
            days: a.days.into_iter().map(Into::into).collect(),
            previous_days: a.previous_days.into_iter().map(Into::into).collect(),
            weekday_plays: a.weekday_plays,
            weekend_plays: a.weekend_plays,
            weekday_listened_ms: a.weekday_listened_ms,
            weekend_listened_ms: a.weekend_listened_ms,
            total_sessions: to_u32_clamped(a.total_sessions),
            median_session_ms: a.median_session_ms,
            longest_sessions: a.longest_sessions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<TopChartsResponse> for HistoryTopChartsPayload {
    fn from(t: TopChartsResponse) -> Self {
        Self {
            artists: t.artists.into_iter().map(Into::into).collect(),
            albums: t.albums.into_iter().map(Into::into).collect(),
            tracks: t.tracks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<CalendarDayCell> for HistoryCalendarDayCell {
    fn from(c: CalendarDayCell) -> Self {
        Self {
            local_date: c.local_date,
            plays: c.plays,
            listened_ms: c.listened_ms,
            quantile: c.quantile,
        }
    }
}

impl From<BiggestDayEntry> for HistoryBiggestDayEntry {
    fn from(b: BiggestDayEntry) -> Self {
        Self {
            local_date: b.local_date,
            plays: b.plays,
            listened_ms: b.listened_ms,
            top_track_key: b.top_track_key,
            top_album_uuid: b.top_album_uuid,
        }
    }
}

impl From<DayEventEntry> for HistoryDayEventEntry {
    fn from(e: DayEventEntry) -> Self {
        Self {
            event_uuid: e.event_uuid,
            track_key: e.track_key,
            title: e.title,
            artist: e.artist,
            album: e.album,
            started_at: e.started_at,
            listened_ms: e.listened_ms,
            outcome: e.outcome.into(),
            source_context: e.source_context.into(),
        }
    }
}

impl From<SelectedDayDetail> for HistorySelectedDayDetail {
    fn from(d: SelectedDayDetail) -> Self {
        Self {
            local_date: d.local_date,
            plays: d.plays,
            listened_ms: d.listened_ms,
            hourly_plays: d.hourly_plays.to_vec(),
            events: d.events.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<CalendarResponse> for HistoryCalendarPayload {
    fn from(c: CalendarResponse) -> Self {
        Self {
            active_days: to_u32_clamped(c.active_days),
            previous_active_days: c.previous_active_days.map(to_u32_clamped),
            longest_streak: to_u32_clamped(c.longest_streak),
            best_gap_days: to_u32_clamped(c.best_gap_days),
            gap_end_date: c.gap_end_date,
            quantiles: c.quantiles.to_vec(),
            days: c.days.into_iter().map(Into::into).collect(),
            biggest_days: c.biggest_days.into_iter().map(Into::into).collect(),
            selected_day: c.selected_day.map(Into::into),
        }
    }
}

impl From<ToneProfile6D> for HistoryToneProfile6D {
    fn from(t: ToneProfile6D) -> Self {
        Self {
            valence: finite_f64(t.valence),
            arousal: finite_f64(t.arousal),
            energy: finite_f64(t.energy),
            danceability: finite_f64(t.danceability),
            acousticness: finite_f64(t.acousticness),
            instrumentalness: finite_f64(t.instrumentalness),
            avg_bpm: finite_f64(t.avg_bpm),
            analyzed_plays: t.analyzed_plays,
        }
    }
}

impl From<SelectedHourDetail> for HistorySelectedHourDetail {
    fn from(h: SelectedHourDetail) -> Self {
        Self {
            hour: h.hour,
            plays: h.plays,
            completed_plays: h.completed_plays,
            tone_profile: h.tone_profile.into(),
            top_tracks: h.top_tracks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<ClockResponse> for HistoryClockPayload {
    fn from(c: ClockResponse) -> Self {
        Self {
            hourly_plays: c.hourly_plays.to_vec(),
            dayparts: c.dayparts.into_iter().map(Into::into).collect(),
            selected_hour: c.selected_hour.map(Into::into),
            period_tone: c.period_tone.map(Into::into),
        }
    }
}

impl From<SoundWorldTimeBucket> for HistorySoundWorldTimeBucket {
    fn from(b: SoundWorldTimeBucket) -> Self {
        Self {
            bucket_label: b.bucket_label,
            sectors: b.sectors.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<SeasonSummary> for HistorySeasonSummary {
    fn from(s: SeasonSummary) -> Self {
        Self {
            season: s.season,
            plays: s.plays,
            listened_ms: s.listened_ms,
        }
    }
}

impl From<ReleaseYearBucket> for HistoryReleaseYearBucket {
    fn from(r: ReleaseYearBucket) -> Self {
        Self {
            release_year: r.release_year,
            plays: r.plays,
            unique_tracks: to_u32_clamped(r.unique_tracks),
            albums: r.albums.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<TasteResponse> for HistoryTastePayload {
    fn from(t: TasteResponse) -> Self {
        Self {
            sound_worlds: t.sound_worlds.into_iter().map(Into::into).collect(),
            previous_sound_worlds: t
                .previous_sound_worlds
                .into_iter()
                .map(Into::into)
                .collect(),
            sound_world_timeline: t.sound_world_timeline.into_iter().map(Into::into).collect(),
            seasons: t.seasons.into_iter().map(Into::into).collect(),
            release_years: t.release_years.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<SourceWordStat> for HistorySourceWordStat {
    fn from(s: SourceWordStat) -> Self {
        Self {
            context: s.context.into(),
            plays: s.plays,
            completed_plays: s.completed_plays,
            completion_rate: finite_f64(s.completion_rate),
        }
    }
}

impl From<CoverToCoverAlbum> for HistoryCoverToCoverAlbum {
    fn from(a: CoverToCoverAlbum) -> Self {
        Self {
            album_key: a.album_key,
            title: a.title,
            artist: a.artist,
            plays: a.plays,
            completed_plays: a.completed_plays,
            completion_rate: finite_f64(a.completion_rate),
        }
    }
}

impl From<HabitsResponse> for HistoryHabitsPayload {
    fn from(h: HabitsResponse) -> Self {
        Self {
            played_through: h.played_through,
            partial: h.partial,
            skipped: h.skipped,
            previous_played_through: h.previous_played_through,
            previous_partial: h.previous_partial,
            previous_skipped: h.previous_skipped,
            completion_rate: finite_f64(h.completion_rate),
            skip_rate: finite_f64(h.skip_rate),
            source_words: h.source_words.into_iter().map(Into::into).collect(),
            skip_route: h.skip_route,
            skip_band: h.skip_band,
            median_skip_ms: h.median_skip_ms,
            skip_stretch_ms: h.skip_stretch_ms,
            cover_to_cover_albums: h
                .cover_to_cover_albums
                .into_iter()
                .map(Into::into)
                .collect(),
        }
    }
}

impl From<TimelineDayEntry> for HistoryTimelineDayEntry {
    fn from(d: TimelineDayEntry) -> Self {
        Self {
            local_date: d.local_date,
            plays: d.plays,
            listened_ms: d.listened_ms,
            top_album_uuid: d.top_album_uuid,
            top_album_title: d.top_album_title,
            top_album_cover_art_uuid: d.top_album_cover_art_uuid,
            top_track_key: d.top_track_key,
            top_track_title: d.top_track_title,
            top_track_artist: d.top_track_artist,
        }
    }
}

impl From<PlayStripBin> for HistoryPlayStripBin {
    fn from(b: PlayStripBin) -> Self {
        Self {
            bin_index: b.bin_index,
            start_date: b.start_date,
            end_date: b.end_date,
            plays: b.plays,
            listened_ms: b.listened_ms,
            completed_plays: Some(b.completed_plays),
            skipped_plays: Some(b.skipped_plays),
        }
    }
}

impl From<RelatedEntityItem> for HistoryRelatedEntityItem {
    fn from(r: RelatedEntityItem) -> Self {
        Self {
            key: r.key,
            name: r.name,
            plays: r.plays,
            listened_ms: r.listened_ms,
            completed_plays: r.completed_plays,
        }
    }
}

impl From<CosmosNodeDetail> for CosmosNodeDetailSignal {
    fn from(d: CosmosNodeDetail) -> Self {
        Self {
            file_id: d.file_id,
            track_uuid: d.track_uuid,
            title: d.title,
            artist: d.artist,
            album: d.album,
            sector_id: d.sector_id,
            sector_confidence: finite_f64(d.sector_confidence),
            coords: d
                .coords
                .into_iter()
                .map(|(lens_id, xyz)| CosmosLensCoord {
                    lens_id,
                    x: finite_f32(xyz[0]),
                    y: finite_f32(xyz[1]),
                    z: finite_f32(xyz[2]),
                })
                .collect(),
            top_atoms: d
                .top_atoms
                .into_iter()
                .map(|(atom_id, weight)| CosmosTopAtom {
                    atom_id,
                    weight: finite_f32(weight),
                })
                .collect(),
            neighbors: d
                .neighbors
                .into_iter()
                .map(|(file_id, similarity_q16)| CosmosNeighborEdge {
                    file_id,
                    similarity_q16,
                })
                .collect(),
        }
    }
}

impl From<CosmosSteerResult> for CosmosSteerResultSignal {
    fn from(r: CosmosSteerResult) -> Self {
        Self {
            file_id: r.file_id,
            track_uuid: r.track_uuid,
            sector_id: r.sector_id,
            score: finite_f32(r.score),
        }
    }
}

// ---------------------------------------------------------------------------
// 1. HistoryJumpListRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryJumpListRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryJumpListRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryJumpListResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let today = resolve_today(request.today_local_date.as_deref())?;
        let _permit = acquire_read_permit().await?;
        let res = query_jump_list(&library.main_db, today).await?;
        Ok(Some(HistoryJumpListResponse {
            years: res
                .years
                .into_iter()
                .map(|y| HistoryJumpListYear {
                    year: y.year,
                    months: y.months,
                    plays: y.plays,
                    listened_ms: y.listened_ms,
                    month_plays: Some(y.month_plays.to_vec()),
                })
                .collect(),
            earliest_date: res.earliest_date,
            latest_date: res.latest_date,
            total_plays: res.total_plays,
            this_week_plays: Some(res.this_week_plays),
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 2. HistoryOverviewCoreRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryOverviewCoreRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryOverviewCoreRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryOverviewCoreResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let scope = PeriodScope::from(&request.scope);
        let today = resolve_today(request.today_local_date.as_deref())?;
        validate_scope(&scope, today)?;
        let _permit = acquire_read_permit().await?;
        let res = query_overview_core(&library.main_db, &scope, today).await?;
        Ok(Some(HistoryOverviewCoreResponse {
            resolved_range: res.resolved_range.into(),
            plays: res.plays,
            listened_ms: res.listened_ms,
            completed_plays: res.completed_plays,
            skipped_plays: res.skipped_plays,
            partial_plays: res.partial_plays,
            active_days: to_u32_clamped(res.active_days),
            unique_tracks: to_u32_clamped(res.unique_tracks),
            unique_artists: to_u32_clamped(res.unique_artists),
            unique_albums: to_u32_clamped(res.unique_albums),
            prev_plays: res.prev_plays,
            prev_listened_ms: res.prev_listened_ms,
            prev_completed_plays: res.prev_completed_plays,
            plays_delta_pct: finite_opt_f64(res.plays_delta_pct),
            listened_ms_delta_pct: finite_opt_f64(res.listened_ms_delta_pct),
            top_artists: res.top_artists.into_iter().map(Into::into).collect(),
            top_albums: res.top_albums.into_iter().map(Into::into).collect(),
            top_tracks: res.top_tracks.into_iter().map(Into::into).collect(),
            spread: res.spread.into(),
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 3. HistoryOverviewLazyRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryOverviewLazyRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryOverviewLazyRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryOverviewLazyResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let scope = PeriodScope::from(&request.scope);
        let today = resolve_today(request.today_local_date.as_deref())?;
        validate_scope(&scope, today)?;
        let _permit = acquire_read_permit().await?;
        let res = query_overview_lazy(&library.main_db, &scope, today).await?;
        Ok(Some(HistoryOverviewLazyResponse {
            active_days: to_u32_clamped(res.active_days),
            busiest_artist: res.busiest_artist,
            peak_artist: res.peak_artist,
            longest_streak: to_u32_clamped(res.longest_streak),
            hourly_plays: res.hourly_plays.to_vec(),
            peak_hour: res.peak_hour,
            previous_peak_hour: res.previous_peak_hour,
            previous_longest_streak: to_u32_clamped(res.previous_longest_streak),
            previous_sound_world_shares: res
                .previous_sound_world_shares
                .into_iter()
                .map(Into::into)
                .collect(),
            dayparts: res.dayparts.into_iter().map(Into::into).collect(),
            sound_world_shares: res.sound_world_shares.into_iter().map(Into::into).collect(),
            completion_rate: finite_f64(res.completion_rate),
            skip_rate: finite_f64(res.skip_rate),
            median_skip_ms: res.median_skip_ms,
            top_source_context: res.top_source_context.into(),
            sound_world_timeline: res
                .sound_world_timeline
                .into_iter()
                .map(Into::into)
                .collect(),
            days: res.days.into_iter().map(Into::into).collect(),
            previous_days: res.previous_days.into_iter().map(Into::into).collect(),
            total_sessions: res.total_sessions,
            previous_sessions: res.previous_sessions,
            skip_route: res.skip_route,
            skip_band: res.skip_band,
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 4. HistoryDeepPageRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryDeepPageRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryDeepPageRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryDeepPageResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let scope = PeriodScope::from(&request.scope);
        let today = resolve_today(request.today_local_date.as_deref())?;
        validate_scope(&scope, today)?;
        match &request.page {
            HistoryDeepPageKind::Calendar {
                selected_date: Some(raw_date),
            } => {
                parse_ymd(raw_date).map_err(|error| {
                    ExpectedRequestError::invalid_input(format!("Invalid selected_date: {error}"))
                })?;
            }
            HistoryDeepPageKind::Clock {
                selected_hour: Some(hour),
                ..
            } if *hour >= 24 => {
                return Err(ExpectedRequestError::invalid_input(format!(
                    "Invalid selected_hour {hour}: expected 0..=23"
                ))
                .into());
            }
            _ => {}
        }
        let _permit = acquire_read_permit().await?;

        let payload = match &request.page {
            HistoryDeepPageKind::ArtistLeaders { grouping } => {
                let group = match grouping {
                    HistoryArtistGrouping::Week => ArtistGrouping::Week,
                    HistoryArtistGrouping::Dayparts => ArtistGrouping::Dayparts,
                    HistoryArtistGrouping::Seasons => ArtistGrouping::Seasons,
                };
                let artists = query_artist_leaders(&library.main_db, &scope, today, group).await?;
                HistoryDeepPagePayload::ArtistLeaders(
                    artists.into_iter().map(|(k, v)| (k, v.into())).collect(),
                )
            }
            HistoryDeepPageKind::Activity => HistoryDeepPagePayload::Activity(
                query_deep_activity(&library.main_db, &scope, today)
                    .await?
                    .into(),
            ),
            HistoryDeepPageKind::TopCharts => HistoryDeepPagePayload::TopCharts(
                query_deep_top_charts(&library.main_db, &scope, today)
                    .await?
                    .into(),
            ),
            HistoryDeepPageKind::Calendar { selected_date } => HistoryDeepPagePayload::Calendar(
                query_deep_calendar(&library.main_db, &scope, today, selected_date.as_deref())
                    .await?
                    .into(),
            ),
            HistoryDeepPageKind::Clock {
                selected_hour,
                include_period_tone,
            } => HistoryDeepPagePayload::Clock(
                query_deep_clock_with_baseline(
                    &library.main_db,
                    &scope,
                    today,
                    *selected_hour,
                    include_period_tone.unwrap_or(selected_hour.is_none()),
                )
                .await?
                .into(),
            ),
            HistoryDeepPageKind::Taste => HistoryDeepPagePayload::Taste(
                query_deep_taste(&library.main_db, &scope, today)
                    .await?
                    .into(),
            ),
            HistoryDeepPageKind::Habits => HistoryDeepPagePayload::Habits(
                query_deep_habits(&library.main_db, &scope, today)
                    .await?
                    .into(),
            ),
        };

        Ok(Some(HistoryDeepPageResponse {
            payload,
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 5. HistoryTimelineRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryTimelineRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryTimelineRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryTimelineResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        if let Some(year) = request.year
            && !(1..=9999).contains(&year)
        {
            return Err(ExpectedRequestError::invalid_input(format!(
                "Invalid timeline year {year}: expected 1..=9999"
            ))
            .into());
        }
        let _permit = acquire_read_permit().await?;
        let res = query_timeline_page(&library.main_db, request.year).await?;
        Ok(Some(HistoryTimelineResponse {
            year: res.year,
            available_years: res.available_years,
            days: res.days.into_iter().map(Into::into).collect(),
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 6. HistoryEntityFlyoutRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryEntityFlyoutRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryEntityFlyoutRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryEntityFlyoutResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        if request.entity.key.trim().is_empty() {
            return Err(ExpectedRequestError::invalid_input("entity.key must not be empty").into());
        }
        if request.entity.key.len() > MAX_ENTITY_KEY_LEN {
            return Err(ExpectedRequestError::invalid_input(format!(
                "entity.key exceeds {MAX_ENTITY_KEY_LEN} bytes"
            ))
            .into());
        }
        let entity = HistoryEntityRef::from(&request.entity);
        let scope = PeriodScope::from(&request.scope);
        let today = resolve_today(request.today_local_date.as_deref())?;
        validate_scope(&scope, today)?;
        let _permit = acquire_read_permit().await?;
        let res = query_entity_flyout(&library.main_db, &entity, &scope, today).await?;
        Ok(Some(HistoryEntityFlyoutResponse {
            entity: res.entity.into(),
            display_name: res.display_name,
            plays: res.plays,
            listened_ms: res.listened_ms,
            completed_plays: res.completed_plays,
            skipped_plays: res.skipped_plays,
            first_played_date: res.first_played_date,
            last_played_date: res.last_played_date,
            play_strip: res.play_strip.into_iter().map(Into::into).collect(),
            top_tracks: res.top_tracks.into_iter().map(Into::into).collect(),
            call_id: None,
            period_plays: res.period_plays,
            rank: res.rank,
            sound_world: res.sound_world,
            overall_peak_hour: res.overall_peak_hour,
            last_played_time: res.last_played_time,
            skip_median_ms: res.skip_median_ms,
            max_skip_ms: res.max_skip_ms,
            track_count: Some(res.track_count),
            album_count: Some(res.album_count),
            daily_plays: Some(res.daily_plays.into_iter().map(Into::into).collect()),
            previous_plays: res.previous_plays,
            hourly_plays: res.hourly_plays.to_vec(),
            sources: res.sources.into_iter().map(Into::into).collect(),
            artists: res.artists.into_iter().map(Into::into).collect(),
            albums: res.albums.into_iter().map(Into::into).collect(),
            individual_plays: res
                .individual_plays
                .into_iter()
                .map(|event| HistoryEntityPlay {
                    local_minute: event.local_minute,
                    local_date: event.local_date,
                    local_hour: event.local_hour,
                    title: event.title,
                    listened_ms: event.listened_ms,
                    duration_ms: event.duration_ms,
                    outcome: event.outcome.into(),
                })
                .collect(),
        }))
    }
}

// ---------------------------------------------------------------------------
// 7. CosmosInitRequest
// ---------------------------------------------------------------------------

// The built-in projector is versioned by Rust. Explicit pipelines remain
// addressable without baking model hashes into the UI.
fn cosmos_pipeline(
    hash: &str,
    projection_version: i32,
    taxonomy_version: i32,
) -> ActiveCosmosPipeline {
    if hash == "@local" {
        return LOCAL_COSMOS_PIPELINE.clone();
    }
    ActiveCosmosPipeline {
        pipeline_sha256: hash.to_owned(),
        projection_version,
        taxonomy_version,
    }
}

fn validate_preview_lens(pipeline: &ActiveCosmosPipeline, lens_id: u8) -> Result<()> {
    if pipeline != &*LOCAL_COSMOS_PIPELINE || lens_id != 0 {
        return Err(ExpectedRequestError::invalid_input(
            "The overview uses the local semantic lens",
        )
        .into());
    }
    Ok(())
}

impl ParamsExtractor for CosmosInitRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for CosmosInitRequest {
    type Params = Option<LibraryHandle>;
    type Response = CosmosInitResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        validate_pipeline(&request.pipeline_sha256)?;
        let scope = PeriodScope::from(&request.scope);
        let today = resolve_today(request.today_local_date.as_deref())?;
        validate_scope(&scope, today)?;
        let pipeline = cosmos_pipeline(
            &request.pipeline_sha256,
            request.projection_version,
            request.taxonomy_version,
        );
        if request.preview_only {
            validate_preview_lens(&pipeline, request.lens_id)?;
        }
        let _permit = acquire_read_permit().await?;
        let res = if request.preview_only {
            let index = library
                .cosmos
                .nearby
                .try_lock()
                .ok()
                .and_then(|entry| entry.clone());
            query_cosmos_preview_cached(
                &library.main_db,
                &scope,
                today,
                &library.cosmos.preview,
                index.as_deref(),
            )
            .await?
        } else if pipeline == *LOCAL_COSMOS_PIPELINE {
            let (map, index) =
                query_local_cosmos_map(&library.main_db, &scope, today, request.lens_id).await?;
            *library.cosmos.nearby.lock().await = Some(Arc::new(index));
            map
        } else {
            query_cosmos_init(&library.main_db, &scope, today, &pipeline, request.lens_id).await?
        };
        Ok(Some(CosmosInitResponse {
            packed_soa_20b: res.packed_soa_20b,
            total_tracks: to_u32_clamped(res.total_tracks),
            lit_tracks: to_u32_clamped(res.lit_tracks),
            brightest_track_key: res.brightest_track_key,
            brightest_file_id: res.brightest_file_id,
            max_plays: res.max_plays,
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 8. CosmosNodeDetailRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for CosmosNodeDetailRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for CosmosNodeDetailRequest {
    type Params = Option<LibraryHandle>;
    type Response = CosmosNodeDetailResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        if request.file_id <= 0 {
            return Err(ExpectedRequestError::invalid_input(format!(
                "Invalid file_id {}: expected positive id",
                request.file_id
            ))
            .into());
        }
        validate_pipeline(&request.pipeline_sha256)?;
        let pipeline = cosmos_pipeline(
            &request.pipeline_sha256,
            request.projection_version,
            request.taxonomy_version,
        );
        let _permit = acquire_read_permit().await?;
        let detail = query_cosmos_node_detail(&library.main_db, request.file_id, &pipeline).await?;
        Ok(Some(CosmosNodeDetailResponse {
            detail: detail.map(Into::into),
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 9. CosmosSteerRequest and CosmosNearbyRequest
// ---------------------------------------------------------------------------

const MAX_COSMOS_STEER_LIMIT: usize = 500;
const MAX_COSMOS_INDEX_CACHE_ENTRIES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CosmosCacheKey {
    library_id: Uuid,
    pipeline: ActiveCosmosPipeline,
}

struct CachedCosmosIndex {
    fingerprint: (u64, Option<i32>, Option<String>, u64),
    index: Arc<CosmosMemoryIndex>,
    last_used: u64,
}

struct CosmosCacheState {
    access_clock: u64,
    entries: std::collections::HashMap<CosmosCacheKey, CachedCosmosIndex>,
}

fn cosmos_index_cache() -> &'static std::sync::Mutex<CosmosCacheState> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<CosmosCacheState>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        std::sync::Mutex::new(CosmosCacheState {
            access_clock: 0,
            entries: std::collections::HashMap::new(),
        })
    })
}

fn cosmos_build_locks()
-> &'static std::sync::Mutex<std::collections::HashMap<CosmosCacheKey, Arc<tokio::sync::Mutex<()>>>>
{
    static LOCKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<CosmosCacheKey, Arc<tokio::sync::Mutex<()>>>>,
    > = std::sync::OnceLock::new();
    LOCKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

struct CosmosBuildLockGuard {
    key: CosmosCacheKey,
    lock: Option<Arc<tokio::sync::Mutex<()>>>,
}

impl CosmosBuildLockGuard {
    fn acquire(key: &CosmosCacheKey) -> Self {
        let mut locks = cosmos_build_locks()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lock = locks
            .entry(key.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        Self {
            key: key.clone(),
            lock: Some(lock),
        }
    }

    async fn lock(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        match self.lock.as_ref() {
            Some(mutex) => Some(mutex.lock().await),
            None => None,
        }
    }
}

impl Drop for CosmosBuildLockGuard {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            drop(lock);
            let mut locks = cosmos_build_locks()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = locks.get(&self.key)
                && Arc::strong_count(existing) == 1
            {
                locks.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
fn cosmos_build_lock_contains(key: &CosmosCacheKey) -> bool {
    let locks = cosmos_build_locks()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.contains_key(key)
}

fn cosmos_weights(weights: &[CosmosSteerWeight]) -> Result<Vec<(usize, i8)>> {
    if weights.len() > MAX_COSMOS_STEER_WEIGHTS {
        return Err(ExpectedRequestError::invalid_input(format!(
            "weights count {} exceeds maximum {MAX_COSMOS_STEER_WEIGHTS}",
            weights.len()
        ))
        .into());
    }
    Ok(weights
        .iter()
        .map(|w| (w.concept_index as usize, w.weight))
        .collect())
}

async fn get_or_load_cosmos_index(
    library: &LibraryHandle,
    pipeline: &ActiveCosmosPipeline,
) -> Result<Arc<CosmosMemoryIndex>> {
    let key = CosmosCacheKey {
        library_id: library.library_id,
        pipeline: pipeline.clone(),
    };
    let fingerprint = CosmosMemoryIndex::pipeline_fingerprint(&library.main_db, pipeline).await?;
    {
        let mut state = cosmos_index_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.access_clock = state.access_clock.wrapping_add(1);
        let now = state.access_clock;
        if let Some(cached) = state.entries.get_mut(&key)
            && cached.fingerprint == fingerprint
        {
            cached.last_used = now;
            return Ok(Arc::clone(&cached.index));
        }
    }

    let build_lock = CosmosBuildLockGuard::acquire(&key);
    let _guard = build_lock.lock().await;
    let fingerprint = CosmosMemoryIndex::pipeline_fingerprint(&library.main_db, pipeline).await?;
    {
        let mut state = cosmos_index_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.access_clock = state.access_clock.wrapping_add(1);
        let now = state.access_clock;
        if let Some(cached) = state.entries.get_mut(&key)
            && cached.fingerprint == fingerprint
        {
            cached.last_used = now;
            return Ok(Arc::clone(&cached.index));
        }
    }

    let loaded = Arc::new(CosmosMemoryIndex::load(&library.main_db, pipeline).await?);
    let mut state = cosmos_index_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.access_clock = state.access_clock.wrapping_add(1);
    let now = state.access_clock;
    if state.entries.len() >= MAX_COSMOS_INDEX_CACHE_ENTRIES
        && !state.entries.contains_key(&key)
        && let Some(lru_key) = state
            .entries
            .iter()
            .min_by_key(|(_, e)| e.last_used)
            .map(|(k, _)| k.clone())
    {
        state.entries.remove(&lru_key);
    }
    state.entries.insert(
        key,
        CachedCosmosIndex {
            fingerprint,
            index: Arc::clone(&loaded),
            last_used: now,
        },
    );
    Ok(loaded)
}

impl ParamsExtractor for CosmosSteerRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for CosmosSteerRequest {
    type Params = Option<LibraryHandle>;
    type Response = CosmosSteerResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        validate_pipeline(&request.pipeline_sha256)?;
        let weights = cosmos_weights(&request.weights)?;
        let pipeline = cosmos_pipeline(
            &request.pipeline_sha256,
            request.projection_version,
            request.taxonomy_version,
        );
        let _permit = acquire_read_permit().await?;
        let index = get_or_load_cosmos_index(&library, &pipeline).await?;
        let limit = if request.limit == 0 {
            50
        } else {
            (request.limit as usize).min(MAX_COSMOS_STEER_LIMIT)
        };
        let results = index
            .steer(&weights, limit)
            .into_iter()
            .map(Into::into)
            .collect();
        Ok(Some(CosmosSteerResponse {
            results,
            call_id: None,
        }))
    }
}

impl ParamsExtractor for CosmosNearbyRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for CosmosNearbyRequest {
    type Params = Option<LibraryHandle>;
    type Response = CosmosNearbyResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let weights = cosmos_weights(&request.weights)?;
        let _permit = acquire_read_permit().await?;
        let index = {
            let mut snapshot = library.cosmos.nearby.lock().await;
            // A caller can request neighbors before the first interactive map.
            // Coalesce concurrent cold reads, then rank outside the lock.
            if let Some(index) = snapshot.as_ref()
                && index.is_current(library.main_db.as_ref()).await?
            {
                Arc::clone(index)
            } else {
                let index = Arc::new(
                    CosmosNearbyIndex::load(&library.main_db, &LOCAL_COSMOS_PIPELINE).await?,
                );
                *snapshot = Some(Arc::clone(&index));
                index
            }
        };
        let seed = request.seed_file_id;
        let neighbors = tokio::task::spawn_blocking(move || index.nearby(seed, &weights)).await?;
        Ok(Some(CosmosNearbyResponse {
            file_ids: neighbors
                .into_iter()
                .map(|neighbor| neighbor.file_id)
                .collect(),
            call_id: None,
        }))
    }
}

impl ParamsExtractor for CosmosMonthlyJourneyRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for CosmosMonthlyJourneyRequest {
    type Params = Option<LibraryHandle>;
    type Response = CosmosMonthlyJourneyResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let scope = PeriodScope::from(&request.scope);
        let today = resolve_today(request.today_local_date.as_deref())?;
        validate_scope(&scope, today)?;
        let _permit = acquire_read_permit().await?;
        let journey = query_cosmos_journeys(
            &library.main_db,
            &scope,
            today,
            CosmosJourneyMode::ByMonth,
            &LOCAL_COSMOS_PIPELINE,
            request.lens_id,
        )
        .await?;
        let stops = journey
            .points
            .into_iter()
            .map(|point| CosmosMonthlyStop {
                year_month: point.label,
                plays: point.plays,
                file_id: point.representative_file_id,
                x: point.centroid[0],
                y: point.centroid[1],
                z: point.centroid[2],
            })
            .collect();
        Ok(Some(CosmosMonthlyJourneyResponse {
            stops,
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 10. HistoryDeleteEventRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryDeleteEventRequest {
    type Params = (Option<LibraryHandle>, Arc<NodeContext>);

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        (all_params.library.clone(), all_params.node.clone())
    }
}

impl Signal for HistoryDeleteEventRequest {
    type Params = (Option<LibraryHandle>, Arc<NodeContext>);
    type Response = HistoryDeleteEventResponse;

    async fn handle(
        &self,
        (library, node): Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        if library.descriptor.access_level() == Some(LibraryAccess::Read) {
            return Err(ExpectedRequestError::Unavailable {
                what: "write access to playback history",
            }
            .into());
        }
        let store = library.library_sync.record_store();

        let deleted_count = if let Some(raw_uuid) = request.event_uuid.as_deref() {
            let uuid = Uuid::parse_str(raw_uuid).map_err(|error| {
                ExpectedRequestError::invalid_input(format!("Invalid event_uuid: {error}"))
            })?;
            u32::from(delete_playback_event(&library.main_db, &store, uuid).await?)
        } else if let (Some(start), Some(end)) =
            (request.start_date.as_deref(), request.end_date.as_deref())
        {
            let start_nd = parse_ymd(start).map_err(|error| {
                ExpectedRequestError::invalid_input(format!("Invalid start_date: {error}"))
            })?;
            let end_nd = parse_ymd(end).map_err(|error| {
                ExpectedRequestError::invalid_input(format!("Invalid end_date: {error}"))
            })?;
            if start_nd > end_nd {
                return Err(ExpectedRequestError::invalid_input(format!(
                    "Invalid date range: start_date {start} is after end_date {end}"
                ))
                .into());
            }
            to_u32_clamped(
                delete_playback_events_in_range(&library.main_db, &store, start, end).await?,
            )
        } else {
            return Err(ExpectedRequestError::invalid_input(
                "HistoryDeleteEventRequest requires either event_uuid or start_date and end_date",
            )
            .into());
        };

        if deleted_count > 0 {
            notify_history_changed(&node, &library);
        }
        Ok(Some(HistoryDeleteEventResponse {
            deleted_count,
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 11. HistoryDiagnosticsRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for HistoryDiagnosticsRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryDiagnosticsRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryDiagnosticsResponse;

    async fn handle(
        &self,
        library: Self::Params,
        _session: Option<Session>,
        _request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let _permit = acquire_read_permit().await?;
        let diag = query_history_diagnostics(&library.main_db).await?;
        Ok(Some(HistoryDiagnosticsResponse {
            total_events: diag.total_events,
            total_daily_rollups: diag.total_daily_rollups,
            total_monthly_rollups: diag.total_monthly_rollups,
            total_sessions: diag.total_sessions,
            dirty_dates_pending: diag.dirty_dates_pending,
            cosmos_indexed_tracks: diag.cosmos_indexed_tracks,
            rollup_version: diag.rollup_version,
            earliest_date: diag.earliest_date,
            latest_date: diag.latest_date,
            call_id: None,
        }))
    }
}

// ---------------------------------------------------------------------------
// 12. SetRecordingPolicyRequest
// ---------------------------------------------------------------------------

impl ParamsExtractor for SetRecordingPolicyRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.node.clone()
    }
}

impl Signal for SetRecordingPolicyRequest {
    type Params = Arc<NodeContext>;
    type Response = SetRecordingPolicyResponse;

    async fn handle(
        &self,
        node: Self::Params,
        _session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let policy = RecordingPolicy::from(request.policy);
        let session = node.session()?;
        session.set_recording_policy(policy);
        Ok(Some(SetRecordingPolicyResponse {
            policy: session.recording_policy().into(),
            call_id: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip<T>(value: &T) -> T
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let bytes = rinf::serialize(value).expect("rinf::serialize must succeed");
        rinf::deserialize(&bytes).expect("rinf::deserialize must succeed")
    }

    #[test]
    fn bincode_roundtrip_all_history_requests_and_scopes() {
        let scopes = vec![
            HistoryPeriodScope::Year { year: 2026 },
            HistoryPeriodScope::Month {
                year: 2026,
                month: 12,
            },
            HistoryPeriodScope::Week {
                iso_week_start: "2026-12-14".to_string(),
            },
            HistoryPeriodScope::All,
            HistoryPeriodScope::RollingDays { days: 30 },
            HistoryPeriodScope::Custom {
                start_date: "2026-01-01".to_string(),
                end_date: "2026-12-15".to_string(),
            },
        ];

        for scope in &scopes {
            let core_req = roundtrip(&HistoryOverviewCoreRequest {
                scope: scope.clone(),
                today_local_date: Some("2026-12-15".to_string()),
                call_id: Some(7),
            });
            assert_eq!(core_req.scope, *scope);
            assert_eq!(core_req.call_id, Some(7));

            let lazy_req = roundtrip(&HistoryOverviewLazyRequest {
                scope: scope.clone(),
                today_local_date: None,
                call_id: None,
            });
            assert_eq!(lazy_req.scope, *scope);
        }

        let jump = roundtrip(&HistoryJumpListRequest {
            call_id: Some(1),
            today_local_date: Some("2026-12-15".to_string()),
        });
        assert_eq!(jump.call_id, Some(1));
        assert_eq!(jump.today_local_date.as_deref(), Some("2026-12-15"));

        for page in [
            HistoryDeepPageKind::Activity,
            HistoryDeepPageKind::TopCharts,
            HistoryDeepPageKind::Calendar {
                selected_date: Some("2026-12-15".to_string()),
            },
            HistoryDeepPageKind::Clock {
                selected_hour: Some(21),
                include_period_tone: Some(true),
            },
            HistoryDeepPageKind::Taste,
            HistoryDeepPageKind::Habits,
            HistoryDeepPageKind::ArtistLeaders {
                grouping: HistoryArtistGrouping::Dayparts,
            },
        ] {
            let deep = roundtrip(&HistoryDeepPageRequest {
                scope: HistoryPeriodScope::All,
                page,
                today_local_date: None,
                call_id: Some(42),
            });
            assert_eq!(deep.call_id, Some(42));
        }

        let tl = roundtrip(&HistoryTimelineRequest {
            year: Some(2026),
            call_id: Some(5),
        });
        assert_eq!(tl.year, Some(2026));

        let flyout = roundtrip(&HistoryEntityFlyoutRequest {
            entity: HistoryEntityRefSignal {
                kind: HistoryEntityKindSignal::Artist,
                key: "artist-1".to_string(),
            },
            scope: HistoryPeriodScope::All,
            today_local_date: None,
            call_id: Some(6),
        });
        assert_eq!(flyout.entity.key, "artist-1");

        let cosmos_init = roundtrip(&CosmosInitRequest {
            scope: HistoryPeriodScope::All,
            pipeline_sha256: "abc123".to_string(),
            projection_version: 1,
            taxonomy_version: 2,
            lens_id: 3,
            today_local_date: None,
            call_id: Some(8),
            preview_only: false,
        });
        assert_eq!(cosmos_init.lens_id, 3);

        let cosmos_detail = roundtrip(&CosmosNodeDetailRequest {
            file_id: 99,
            pipeline_sha256: "abc123".to_string(),
            projection_version: 1,
            taxonomy_version: 2,
            call_id: Some(9),
        });
        assert_eq!(cosmos_detail.file_id, 99);

        let cosmos_steer = roundtrip(&CosmosSteerRequest {
            pipeline_sha256: "abc123".to_string(),
            projection_version: 1,
            taxonomy_version: 2,
            weights: vec![CosmosSteerWeight {
                concept_index: 4,
                weight: -1,
            }],
            limit: 50,
            call_id: Some(10),
        });
        assert_eq!(cosmos_steer.weights.len(), 1);

        let nearby = roundtrip(&CosmosNearbyRequest {
            seed_file_id: 42,
            weights: cosmos_steer.weights,
            call_id: Some(14),
        });
        assert_eq!(nearby.seed_file_id, 42);
        assert_eq!(cosmos_weights(&nearby.weights).unwrap(), vec![(4, -1)]);
        assert_eq!(nearby.call_id, Some(14));

        let del = roundtrip(&HistoryDeleteEventRequest {
            event_uuid: Some("00000000-0000-0000-0000-000000000000".to_string()),
            start_date: None,
            end_date: None,
            call_id: Some(11),
        });
        assert_eq!(del.call_id, Some(11));

        let diag = roundtrip(&HistoryDiagnosticsRequest { call_id: Some(12) });
        assert_eq!(diag.call_id, Some(12));

        let policy = roundtrip(&SetRecordingPolicyRequest {
            policy: HistoryRecordingPolicy::Incognito,
            call_id: Some(13),
        });
        assert_eq!(policy.policy, HistoryRecordingPolicy::Incognito);
    }

    #[test]
    fn bincode_roundtrip_all_history_responses_and_deep_payloads() {
        let lazy = roundtrip(&HistoryOverviewLazyResponse {
            active_days: 1,
            longest_streak: 1,
            hourly_plays: vec![0; 24],
            peak_hour: 0,
            previous_peak_hour: None,
            previous_longest_streak: 0,
            previous_sound_world_shares: vec![],
            dayparts: vec![],
            sound_world_shares: vec![],
            sound_world_timeline: vec![],
            days: vec![],
            previous_days: vec![],
            total_sessions: 1,
            previous_sessions: 0,
            skip_route: vec![2; 36],
            completion_rate: 0.5,
            skip_rate: 0.25,
            median_skip_ms: 12_000,
            top_source_context: HistoryPlaySourceContext::Queue,
            call_id: Some(98),
            busiest_artist: None,
            peak_artist: Some("Artist".into()),
            skip_band: (0..40).collect(),
        });
        assert_eq!(lazy.skip_band, (0..40).collect::<Vec<_>>());
        assert_eq!(lazy.skip_route, vec![2; 36]);
        assert_eq!(lazy.call_id, Some(98));
        let mut legacy = serde_json::to_value(&lazy).unwrap();
        legacy.as_object_mut().unwrap().remove("skip_band");
        let legacy: HistoryOverviewLazyResponse = serde_json::from_value(legacy).unwrap();
        assert!(legacy.skip_band.is_empty());
        assert_eq!(legacy.skip_route, lazy.skip_route);

        let payloads = vec![
            HistoryDeepPagePayload::Activity(HistoryActivityPayload {
                days: vec![],
                previous_days: vec![],
                heatmap_7x24: vec![0; 168],
                weekday_plays: 10,
                weekend_plays: 4,
                weekday_listened_ms: 1000,
                weekend_listened_ms: 400,
                total_sessions: 2,
                median_session_ms: 500,
                longest_sessions: vec![HistorySessionSummary {
                    session_id: "s1".to_string(),
                    device_id: "d1".to_string(),
                    local_date: "2026-12-15".to_string(),
                    started_at: "2026-12-15T10:00:00Z".to_string(),
                    ended_at: "2026-12-15T10:05:00Z".to_string(),
                    plays: 1,
                    listened_ms: 300_000,
                    skipped_plays: 0,
                    segments: vec![HistorySessionSegment {
                        track_key: "t1".to_string(),
                        title: "Track".to_string(),
                        artist: "Artist".to_string(),
                        started_at: "2026-12-15T10:00:00Z".to_string(),
                        listened_ms: 300_000,
                        outcome: HistoryPlayOutcome::PlayedThrough,
                    }],
                }],
            }),
            HistoryDeepPagePayload::TopCharts(HistoryTopChartsPayload {
                artists: vec![],
                albums: vec![],
                tracks: vec![],
            }),
            HistoryDeepPagePayload::Calendar(HistoryCalendarPayload {
                active_days: 1,
                previous_active_days: Some(4),
                longest_streak: 1,
                best_gap_days: 0,
                gap_end_date: None,
                quantiles: vec![1, 2, 3, 4],
                days: vec![],
                biggest_days: vec![],
                selected_day: None,
            }),
            HistoryDeepPagePayload::Clock(HistoryClockPayload {
                period_tone: None,
                hourly_plays: vec![0; 24],
                dayparts: vec![],
                selected_hour: Some(HistorySelectedHourDetail {
                    hour: 20,
                    plays: 3,
                    completed_plays: 2,
                    tone_profile: HistoryToneProfile6D {
                        valence: 0.5,
                        arousal: 0.5,
                        energy: 0.5,
                        danceability: 0.5,
                        acousticness: 0.5,
                        instrumentalness: 0.5,
                        avg_bpm: 120.0,
                        analyzed_plays: 3,
                    },
                    top_tracks: vec![],
                }),
            }),
            HistoryDeepPagePayload::Taste(HistoryTastePayload {
                sound_worlds: vec![],
                previous_sound_worlds: vec![],
                sound_world_timeline: vec![],
                seasons: vec![],
                release_years: vec![],
            }),
            HistoryDeepPagePayload::ArtistLeaders(Default::default()),
            HistoryDeepPagePayload::Habits(HistoryHabitsPayload {
                played_through: 5,
                partial: 1,
                skipped: 2,
                previous_played_through: 4,
                previous_partial: 3,
                previous_skipped: 2,
                completion_rate: 0.625,
                skip_rate: 0.25,
                source_words: vec![HistorySourceWordStat {
                    context: HistoryPlaySourceContext::Cosmos,
                    plays: 8,
                    completed_plays: 5,
                    completion_rate: 0.625,
                }],
                skip_route: vec![1, 2],
                skip_band: (0..40).collect(),
                median_skip_ms: 12_000,
                skip_stretch_ms: 24_000,
                cover_to_cover_albums: vec![],
            }),
        ];

        for payload in payloads {
            let res = roundtrip(&HistoryDeepPageResponse {
                payload,
                call_id: Some(99),
            });
            assert_eq!(res.call_id, Some(99));
            if let HistoryDeepPagePayload::Habits(habits) = res.payload {
                assert_eq!(habits.skip_band, (0..40).collect::<Vec<_>>());
                let mut legacy = serde_json::to_value(&habits).unwrap();
                legacy.as_object_mut().unwrap().remove("skip_band");
                let legacy: HistoryHabitsPayload = serde_json::from_value(legacy).unwrap();
                assert!(legacy.skip_band.is_empty());
                assert_eq!(legacy.skip_route, habits.skip_route);
            }
        }

        let node_detail = roundtrip(&CosmosNodeDetailResponse {
            detail: Some(CosmosNodeDetailSignal {
                file_id: 1,
                track_uuid: "u1".to_string(),
                title: "T".to_string(),
                artist: "A".to_string(),
                album: "Al".to_string(),
                sector_id: "sec".to_string(),
                sector_confidence: 0.9,
                coords: vec![CosmosLensCoord {
                    lens_id: 0,
                    x: 0.1,
                    y: 0.2,
                    z: 0.3,
                }],
                top_atoms: vec![CosmosTopAtom {
                    atom_id: 7,
                    weight: 0.8,
                }],
                neighbors: vec![CosmosNeighborEdge {
                    file_id: 2,
                    similarity_q16: 60000,
                }],
            }),
            call_id: Some(1),
        });
        assert!(node_detail.detail.is_some());

        let steer = roundtrip(&CosmosSteerResponse {
            results: vec![CosmosSteerResultSignal {
                file_id: 1,
                track_uuid: "u1".to_string(),
                sector_id: "sec".to_string(),
                score: 0.75,
            }],
            call_id: Some(2),
        });
        assert_eq!(steer.results.len(), 1);
        let nearby = roundtrip(&CosmosNearbyResponse {
            file_ids: vec![1, 2, 9],
            call_id: Some(3),
        });
        assert_eq!(nearby.file_ids, [1, 2, 9]);
        assert_eq!(nearby.call_id, Some(3));
    }

    #[test]
    fn boundary_validation_maps_invalid_inputs_to_expected_request_error() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        assert!(validate_preview_lens(&LOCAL_COSMOS_PIPELINE, 0).is_ok());
        for invalid in [
            validate_preview_lens(&LOCAL_COSMOS_PIPELINE, 1),
            validate_preview_lens(&cosmos_pipeline("imported", 1, 1), 0),
        ] {
            assert!(matches!(
                invalid.unwrap_err().downcast_ref::<ExpectedRequestError>(),
                Some(ExpectedRequestError::InvalidInput { .. })
            ));
        }
        let weights = vec![
            CosmosSteerWeight {
                concept_index: 2,
                weight: 1
            };
            MAX_COSMOS_STEER_WEIGHTS + 1
        ];
        let err = cosmos_weights(&weights).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));

        let err = validate_scope(
            &PeriodScope::Month {
                year: 2026,
                month: 13,
            },
            today,
        )
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));

        let err = validate_scope(&PeriodScope::RollingDays { days: u32::MAX }, today).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));

        let err = validate_scope(
            &PeriodScope::Custom {
                start_date: "2026-12-20".to_string(),
                end_date: "2026-12-10".to_string(),
            },
            today,
        )
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));

        assert!(matches!(
            validate_pipeline("")
                .unwrap_err()
                .downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));
        assert!(matches!(
            validate_pipeline(&"a".repeat(MAX_PIPELINE_SHA256_LEN + 1))
                .unwrap_err()
                .downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));

        assert!(matches!(
            resolve_today(Some("not-a-date"))
                .unwrap_err()
                .downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));
    }

    #[test]
    fn float_sanitization_strips_nan_and_infinity() {
        assert_eq!(finite_f64(f64::NAN), 0.0);
        assert_eq!(finite_f64(f64::INFINITY), 0.0);
        assert_eq!(finite_f64(f64::NEG_INFINITY), 0.0);
        assert_eq!(finite_f64(0.42), 0.42);

        assert_eq!(finite_opt_f64(Some(f64::NAN)), None);
        assert_eq!(finite_opt_f64(Some(f64::INFINITY)), None);
        assert_eq!(finite_opt_f64(Some(-12.5)), Some(-12.5));

        assert_eq!(finite_f32(f32::NAN), 0.0);
        assert_eq!(finite_f32(f32::INFINITY), 0.0);
        assert_eq!(finite_f32(0.75), 0.75);
    }

    #[tokio::test]
    async fn cosmos_build_lock_guard_cleans_up_on_drop_and_cancel() {
        let key = CosmosCacheKey {
            library_id: uuid::Uuid::from_u128(999_001),
            pipeline: ActiveCosmosPipeline {
                pipeline_sha256: "sha-cancel".to_owned(),
                projection_version: 1,
                taxonomy_version: 1,
            },
        };
        assert!(!cosmos_build_lock_contains(&key));

        let holder = CosmosBuildLockGuard::acquire(&key);
        let holder_mutex = holder.lock().await;
        assert!(cosmos_build_lock_contains(&key));

        let waiter_key = key.clone();
        let timed = tokio::time::timeout(std::time::Duration::from_millis(10), async move {
            let waiter = CosmosBuildLockGuard::acquire(&waiter_key);
            let _waiter_guard = waiter.lock().await;
        })
        .await;
        assert!(timed.is_err(), "waiter must block while holder owns lock");
        // Waiter future was dropped on timeout; holder still owns the lock entry.
        assert!(cosmos_build_lock_contains(&key));

        drop(holder_mutex);
        drop(holder);
        assert!(
            !cosmos_build_lock_contains(&key),
            "dropping cancelled waiter and holder must prune lock map entry"
        );
    }
}
