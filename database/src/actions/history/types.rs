//! Core domain types, date-range resolution, and response DTOs for Rune History.

use std::fmt::Write;

use anyhow::{Result, anyhow, bail};
use chrono::{Datelike, Duration, NaiveDate};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

/// Externally tagged period scope (compatible with Rinf bincode serialization).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeriodScope {
    Year {
        year: i32,
    },
    Month {
        year: i32,
        month: u8,
    },
    Week {
        iso_week_start: String,
    },
    All,
    RollingDays {
        days: u32,
    },
    Custom {
        start_date: String,
        end_date: String,
    },
}

/// Entity kind referenced in History flyouts and drill-downs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HistoryEntityKind {
    Artist,
    Album,
    Track,
}

/// Reference to a specific artist, album, or track in History.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HistoryEntityRef {
    pub kind: HistoryEntityKind,
    pub key: String,
}

/// Origin media source kind for a playback history event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaSourceKind {
    Local,
    Service,
    Independent,
    Online,
}

impl MediaSourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local_file",
            Self::Service => "service",
            Self::Independent => "independent",
            Self::Online => "online",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "local_file" | "local" => Self::Local,
            "service" => Self::Service,
            "independent" => Self::Independent,
            "online" => Self::Online,
            _ => Self::Local,
        }
    }
}

/// Compute a canonical `track_key` for any media source kind.
///
/// Formats:
/// - `Local`: `<uuid>`
/// - `Service`: `svc:<instance>:<remote>`
/// - `Independent`: `ind:<sha256>`
/// - `Online`: `url:<sha256>`
pub fn canonical_track_key(
    kind: MediaSourceKind,
    primary: &str,
    secondary: Option<&str>,
) -> String {
    match kind {
        MediaSourceKind::Local => primary.to_owned(),
        MediaSourceKind::Service => {
            let remote = secondary.unwrap_or_default();
            format!("svc:{primary}:{remote}")
        }
        MediaSourceKind::Independent => format!("ind:{}", sha256_hex(primary.as_bytes())),
        MediaSourceKind::Online => format!("url:{}", sha256_hex(primary.as_bytes())),
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut ctx = Context::new(&SHA256);
    ctx.update(bytes);
    let digest = ctx.finish();
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Outcome classification of a recorded playback event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayOutcome {
    PlayedThrough,
    Partial,
    Skipped,
}

impl PlayOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PlayedThrough => "played_through",
            Self::Partial => "partial",
            Self::Skipped => "skipped",
        }
    }

    /// Forward-compatible lossy parser: unknown strings map to `Partial`.
    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "played_through" | "completed" => Self::PlayedThrough,
            "skipped" => Self::Skipped,
            "partial" => Self::Partial,
            _ => Self::Partial,
        }
    }
}

/// Playback initiation context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaySourceContext {
    Album,
    Playlist,
    Mix,
    Cosmos,
    Search,
    Queue,
    Unknown,
}

impl PlaySourceContext {
    pub const ALL: [Self; 7] = [
        Self::Album,
        Self::Playlist,
        Self::Mix,
        Self::Cosmos,
        Self::Search,
        Self::Queue,
        Self::Unknown,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Album => "album",
            Self::Playlist => "playlist",
            Self::Mix => "mix",
            Self::Cosmos => "cosmos",
            Self::Search => "search",
            Self::Queue => "queue",
            Self::Unknown => "unknown",
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Album => 0,
            Self::Playlist => 1,
            Self::Mix => 2,
            Self::Cosmos => 3,
            Self::Search => 4,
            Self::Queue => 5,
            Self::Unknown => 6,
        }
    }

    /// Forward-compatible lossy parser: unknown strings map to `Unknown`.
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "album" => Self::Album,
            "playlist" => Self::Playlist,
            "mix" => Self::Mix,
            "cosmos" => Self::Cosmos,
            "search" => Self::Search,
            "queue" => Self::Queue,
            _ => Self::Unknown,
        }
    }
}

/// Origin context and optional entity UUID for a playback event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackOrigin {
    pub context: PlaySourceContext,
    pub entity_uuid: Option<String>,
}

impl Default for PlaybackOrigin {
    fn default() -> Self {
        Self {
            context: PlaySourceContext::Unknown,
            entity_uuid: None,
        }
    }
}

/// Recording policy controlling whether playback events are persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingPolicy {
    Normal,
    Incognito,
}

/// Inclusive `YYYY-MM-DD` date range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateRange {
    pub start_date: String,
    pub end_date: String,
}

impl DateRange {
    pub fn new(start: NaiveDate, end: NaiveDate) -> Self {
        Self {
            start_date: format_ymd(start),
            end_date: format_ymd(end),
        }
    }

    pub fn parse_bounds(&self) -> Result<(NaiveDate, NaiveDate)> {
        let start = parse_ymd(&self.start_date)?;
        let end = parse_ymd(&self.end_date)?;
        if start > end {
            bail!(
                "invalid date range: {} > {}",
                self.start_date,
                self.end_date
            );
        }
        Ok((start, end))
    }
}

/// Resolved current and comparable previous date ranges for a `PeriodScope`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparableRange {
    pub current: Option<DateRange>,
    pub previous: Option<DateRange>,
}

impl ComparableRange {
    /// Resolve `scope` relative to `today_local_date`, applying exact YTD/MTD
    /// same-calendar-day truncation, leap-year clamping (`02-29 -> 02-28`),
    /// month-end clamping, and Mon–Sun ISO week alignment.
    pub fn resolve(scope: &PeriodScope, today_local_date: NaiveDate) -> Result<Self> {
        if !(1..=9999).contains(&today_local_date.year()) {
            bail!(
                "today_local_date year out of supported range: {}",
                today_local_date.year()
            );
        }
        match scope {
            PeriodScope::All => Ok(Self {
                current: None,
                previous: None,
            }),
            PeriodScope::Year { year } => {
                if !(2..=9999).contains(year) {
                    bail!("invalid year: {year}");
                }
                let start = NaiveDate::from_ymd_opt(*year, 1, 1)
                    .ok_or_else(|| anyhow!("invalid year: {year}"))?;
                let is_current_year = *year == today_local_date.year();
                let end = if is_current_year {
                    today_local_date
                } else {
                    NaiveDate::from_ymd_opt(*year, 12, 31)
                        .ok_or_else(|| anyhow!("invalid year end: {year}"))?
                };
                let prev_year = year - 1;
                let prev_start = NaiveDate::from_ymd_opt(prev_year, 1, 1)
                    .ok_or_else(|| anyhow!("invalid previous year: {prev_year}"))?;
                let prev_end = if is_current_year {
                    clamp_ymd(prev_year, today_local_date.month(), today_local_date.day())?
                } else {
                    NaiveDate::from_ymd_opt(prev_year, 12, 31)
                        .ok_or_else(|| anyhow!("invalid previous year end: {prev_year}"))?
                };
                Ok(Self {
                    current: Some(DateRange::new(start, end)),
                    previous: Some(DateRange::new(prev_start, prev_end)),
                })
            }
            PeriodScope::Month { year, month } => {
                if !(1..=9999).contains(year) {
                    bail!("invalid year: {year}");
                }
                if !(1..=12).contains(month) {
                    bail!("invalid month: {month}");
                }
                let m = u32::from(*month);
                let start = NaiveDate::from_ymd_opt(*year, m, 1)
                    .ok_or_else(|| anyhow!("invalid year-month: {year}-{month}"))?;
                let is_current_month =
                    *year == today_local_date.year() && m == today_local_date.month();
                let end = if is_current_month {
                    today_local_date
                } else {
                    last_day_of_month(*year, m)?
                };
                let (prev_year, prev_month) = if m == 1 {
                    (year - 1, 12)
                } else {
                    (*year, m - 1)
                };
                if !(1..=9999).contains(&prev_year) {
                    bail!("invalid previous year: {prev_year}");
                }
                let prev_start = NaiveDate::from_ymd_opt(prev_year, prev_month, 1)
                    .ok_or_else(|| anyhow!("invalid previous month"))?;
                let prev_end = if is_current_month {
                    clamp_ymd(prev_year, prev_month, today_local_date.day())?
                } else {
                    last_day_of_month(prev_year, prev_month)?
                };
                Ok(Self {
                    current: Some(DateRange::new(start, end)),
                    previous: Some(DateRange::new(prev_start, prev_end)),
                })
            }
            PeriodScope::Week { iso_week_start } => {
                let parsed = parse_ymd(iso_week_start)?;
                let offset_from_monday = i64::from(parsed.weekday().num_days_from_monday());
                let monday = checked_shift_days(parsed, -offset_from_monday)?;
                let sunday = checked_shift_days(monday, 6)?;
                let end = if today_local_date >= monday && today_local_date <= sunday {
                    today_local_date
                } else {
                    sunday
                };
                let prev_start = checked_shift_days(monday, -7)?;
                let prev_end = checked_shift_days(end, -7)?;
                Ok(Self {
                    current: Some(DateRange::new(monday, end)),
                    previous: Some(DateRange::new(prev_start, prev_end)),
                })
            }
            PeriodScope::RollingDays { days } => {
                let count = i64::from((*days).max(1));
                let start = checked_shift_days(today_local_date, -(count - 1))?;
                let end = today_local_date;
                let prev_end = checked_shift_days(start, -1)?;
                let prev_start = checked_shift_days(prev_end, -(count - 1))?;
                Ok(Self {
                    current: Some(DateRange::new(start, end)),
                    previous: Some(DateRange::new(prev_start, prev_end)),
                })
            }
            PeriodScope::Custom {
                start_date,
                end_date,
            } => {
                let start = parse_ymd(start_date)?;
                let end = parse_ymd(end_date)?;
                if start > end {
                    bail!("custom range start_date {start_date} is after end_date {end_date}");
                }
                let span_days = (end - start).num_days() + 1;
                let prev_end = checked_shift_days(start, -1)?;
                let prev_start = checked_shift_days(prev_end, -(span_days - 1))?;
                Ok(Self {
                    current: Some(DateRange::new(start, end)),
                    previous: Some(DateRange::new(prev_start, prev_end)),
                })
            }
        }
    }
}

fn checked_shift_days(date: NaiveDate, delta_days: i64) -> Result<NaiveDate> {
    let duration = Duration::try_days(delta_days)
        .ok_or_else(|| anyhow!("date offset out of range: {delta_days} days"))?;
    let shifted = date
        .checked_add_signed(duration)
        .ok_or_else(|| anyhow!("date arithmetic overflow for {date} + {delta_days} days"))?;
    if !(1..=9999).contains(&shifted.year()) {
        bail!(
            "date out of supported YYYY-MM-DD range: year {}",
            shifted.year()
        );
    }
    Ok(shifted)
}

pub fn parse_ymd(value: &str) -> Result<NaiveDate> {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        bail!("invalid YYYY-MM-DD date '{value}'");
    }
    let parsed = NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|err| anyhow!("invalid YYYY-MM-DD date '{value}': {err}"))?;
    if !(1..=9999).contains(&parsed.year()) {
        bail!("invalid YYYY-MM-DD date '{value}': year out of range");
    }
    Ok(parsed)
}

pub fn format_ymd(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

pub fn last_day_of_month(year: i32, month: u32) -> Result<NaiveDate> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        bail!("invalid year-month: {year}-{month}");
    }
    if month == 12 {
        return NaiveDate::from_ymd_opt(year, 12, 31)
            .ok_or_else(|| anyhow!("invalid December end for {year}"));
    }
    let first_next = NaiveDate::from_ymd_opt(year, month + 1, 1)
        .ok_or_else(|| anyhow!("invalid next month for {year}-{month}"))?;
    first_next
        .checked_sub_signed(Duration::days(1))
        .ok_or_else(|| anyhow!("invalid month end for {year}-{month}"))
}

pub fn clamp_ymd(year: i32, month: u32, day: u32) -> Result<NaiveDate> {
    let last = last_day_of_month(year, month)?;
    let clamped_day = day.min(last.day());
    NaiveDate::from_ymd_opt(year, month, clamped_day)
        .ok_or_else(|| anyhow!("invalid clamped date {year}-{month}-{clamped_day}"))
}

// ---------------------------------------------------------------------------
// Query DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JumpListYear {
    pub year: i32,
    pub months: Vec<u8>,
    pub plays: i64,
    pub listened_ms: i64,
    pub month_plays: [i64; 12],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JumpListResponse {
    pub years: Vec<JumpListYear>,
    pub earliest_date: Option<String>,
    pub latest_date: Option<String>,
    pub total_plays: i64,
    pub this_week_plays: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpreadSummary {
    /// A collaboration contributes one credit per artist, but still just one play.
    pub artist_credits: i64,
    /// Plays featuring at least one artist first heard during the period.
    pub new_artist_plays_pct: Option<f64>,
    /// Same measure for the comparable period, when it had any plays.
    pub prev_new_artist_plays_pct: Option<f64>,
    /// Previous top five's share of all artist credits.
    pub prev_top_five_artists_pct: Option<f64>,
    pub new_plays: i64,
    pub returning_plays: i64,
    pub new_plays_pct: f64,
    pub returning_plays_pct: f64,
    pub new_tracks: usize,
    pub returning_tracks: usize,
    pub new_artists: usize,
    pub returning_artists: usize,
    pub new_artists_pct: f64,
    pub returning_artists_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverviewCoreResponse {
    pub resolved_range: ComparableRange,
    pub plays: i64,
    pub listened_ms: i64,
    pub completed_plays: i64,
    pub skipped_plays: i64,
    pub partial_plays: i64,
    pub active_days: usize,
    pub unique_tracks: usize,
    pub unique_artists: usize,
    pub unique_albums: usize,
    pub prev_plays: i64,
    pub prev_listened_ms: i64,
    pub prev_completed_plays: i64,
    pub plays_delta_pct: Option<f64>,
    pub listened_ms_delta_pct: Option<f64>,
    pub top_artists: Vec<ArtistChartEntry>,
    pub top_albums: Vec<AlbumChartEntry>,
    pub top_tracks: Vec<TrackChartEntry>,
    pub spread: SpreadSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverviewLazyResponse {
    pub active_days: usize,
    pub longest_streak: usize,
    pub hourly_plays: [u32; 24],
    pub peak_hour: u8,
    pub previous_peak_hour: Option<u8>,
    pub previous_longest_streak: usize,
    pub previous_sound_world_shares: Vec<SoundWorldShare>,
    pub dayparts: Vec<DaypartSummary>,
    pub sound_world_shares: Vec<SoundWorldShare>,
    pub sound_world_timeline: Vec<SoundWorldTimeBucket>,
    pub days: Vec<CalendarDayCell>,
    pub previous_days: Vec<CalendarDayCell>,
    pub total_sessions: u32,
    pub previous_sessions: u32,
    pub skip_route: Vec<u32>,
    pub completion_rate: f64,
    pub skip_rate: f64,
    pub median_skip_ms: i64,
    pub top_source_context: PlaySourceContext,
    /// Leading artist within the peak volume bucket.
    pub busiest_artist: Option<String>,
    /// Leading artist among plays that started in the local peak hour.
    pub peak_artist: Option<String>,
    /// Skips by track progress in 40 equal intervals, excluding unknown durations.
    #[serde(default)]
    pub skip_band: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSegment {
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub started_at: String,
    pub listened_ms: i64,
    pub outcome: PlayOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub device_id: String,
    pub local_date: String,
    pub started_at: String,
    pub ended_at: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub skipped_plays: i32,
    pub segments: Vec<SessionSegment>,
}

/// Group IDs match the two week categories, five dayparts or four seasons
/// shown on the respective reports, in display order, starting at zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistGrouping {
    Week,
    Dayparts,
    Seasons,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityResponse {
    pub days: Vec<CalendarDayCell>,
    pub previous_days: Vec<CalendarDayCell>,
    pub heatmap_7x24: [[u32; 24]; 7],
    pub weekday_plays: i64,
    pub weekend_plays: i64,
    pub weekday_listened_ms: i64,
    pub weekend_listened_ms: i64,
    pub total_sessions: usize,
    pub median_session_ms: i64,
    pub longest_sessions: Vec<SessionSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistChartEntry {
    pub artist_key: String,
    pub name: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub rank: usize,
    pub prev_rank: Option<usize>,
    pub rank_delta: Option<i32>,
    pub is_new_ever: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumChartEntry {
    pub album_key: String,
    pub title: String,
    pub artist: String,
    pub cover_art_uuid: Option<String>,
    pub plays: i64,
    pub listened_ms: i64,
    pub rank: usize,
    pub prev_rank: Option<usize>,
    pub rank_delta: Option<i32>,
    pub is_new_ever: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackChartEntry {
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_art_uuid: Option<String>,
    pub plays: i64,
    pub listened_ms: i64,
    pub rank: usize,
    pub prev_rank: Option<usize>,
    pub rank_delta: Option<i32>,
    pub is_new_ever: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopChartsResponse {
    pub artists: Vec<ArtistChartEntry>,
    pub albums: Vec<AlbumChartEntry>,
    pub tracks: Vec<TrackChartEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarDayCell {
    pub local_date: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub quantile: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BiggestDayEntry {
    pub local_date: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub top_track_key: Option<String>,
    pub top_album_uuid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayEventEntry {
    pub event_uuid: String,
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub started_at: String,
    pub listened_ms: i64,
    pub outcome: PlayOutcome,
    pub source_context: PlaySourceContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedDayDetail {
    pub local_date: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub hourly_plays: [u32; 24],
    pub events: Vec<DayEventEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarResponse {
    pub active_days: usize,
    pub previous_active_days: Option<usize>,
    pub longest_streak: usize,
    pub best_gap_days: usize,
    pub gap_end_date: Option<String>,
    pub quantiles: [u32; 4],
    pub days: Vec<CalendarDayCell>,
    pub biggest_days: Vec<BiggestDayEntry>,
    pub selected_day: Option<SelectedDayDetail>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaypartSummary {
    pub name: String,
    pub start_hour: u8,
    pub end_hour: u8,
    pub plays: i64,
    pub share_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToneProfile6D {
    pub valence: f64,
    pub arousal: f64,
    pub energy: f64,
    pub danceability: f64,
    pub acousticness: f64,
    pub instrumentalness: f64,
    pub avg_bpm: f64,
    pub analyzed_plays: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectedHourDetail {
    pub hour: u8,
    pub plays: i64,
    pub completed_plays: i64,
    pub tone_profile: ToneProfile6D,
    pub top_tracks: Vec<TrackChartEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockResponse {
    pub hourly_plays: [u32; 24],
    pub dayparts: Vec<DaypartSummary>,
    pub selected_hour: Option<SelectedHourDetail>,
    /// Calculated once on entering the clock, not on every change of hour.
    pub period_tone: Option<ToneProfile6D>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundWorldShare {
    pub sector_id: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub share_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundWorldTimeBucket {
    pub bucket_label: String,
    pub sectors: Vec<SoundWorldShare>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonSummary {
    pub season: String,
    pub plays: i64,
    pub listened_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseYearBucket {
    pub release_year: i32,
    pub plays: i64,
    pub unique_tracks: usize,
    pub albums: Vec<RelatedEntityItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TasteResponse {
    pub sound_worlds: Vec<SoundWorldShare>,
    pub previous_sound_worlds: Vec<SoundWorldShare>,
    pub sound_world_timeline: Vec<SoundWorldTimeBucket>,
    pub seasons: Vec<SeasonSummary>,
    pub release_years: Vec<ReleaseYearBucket>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceWordStat {
    pub context: PlaySourceContext,
    pub plays: i64,
    pub completed_plays: i64,
    pub completion_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoverToCoverAlbum {
    pub album_key: String,
    pub title: String,
    pub artist: String,
    pub plays: i64,
    pub completed_plays: i64,
    pub completion_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HabitsResponse {
    pub played_through: i64,
    pub partial: i64,
    pub skipped: i64,
    pub previous_played_through: i64,
    pub previous_partial: i64,
    pub previous_skipped: i64,
    pub completion_rate: f64,
    pub skip_rate: f64,
    pub source_words: Vec<SourceWordStat>,
    pub skip_route: Vec<u32>,
    pub median_skip_ms: i64,
    pub skip_stretch_ms: i64,
    pub cover_to_cover_albums: Vec<CoverToCoverAlbum>,
    /// Skips by track progress in 40 equal intervals, excluding unknown durations.
    #[serde(default)]
    pub skip_band: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineDayEntry {
    pub local_date: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub top_album_uuid: Option<String>,
    pub top_album_title: Option<String>,
    pub top_album_cover_art_uuid: Option<String>,
    pub top_track_key: Option<String>,
    pub top_track_title: Option<String>,
    pub top_track_artist: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelinePageResponse {
    pub year: i32,
    pub available_years: Vec<i32>,
    pub days: Vec<TimelineDayEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayStripBin {
    pub bin_index: u32,
    pub start_date: String,
    pub end_date: String,
    pub plays: u32,
    pub listened_ms: i64,
    pub completed_plays: u32,
    pub skipped_plays: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedEntityItem {
    pub key: String,
    pub name: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub completed_plays: Option<i64>,
}

/// An individual mark on the entity play strip, including the recorded local
/// hour and the elapsed fraction of the track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityPlay {
    pub local_date: String,
    pub local_hour: i32,
    pub title: String,
    pub listened_ms: i64,
    pub duration_ms: i64,
    pub outcome: PlayOutcome,
    pub local_minute: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityFlyoutResponse {
    pub entity: HistoryEntityRef,
    pub display_name: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub completed_plays: i64,
    pub skipped_plays: i64,
    pub first_played_date: Option<String>,
    pub last_played_date: Option<String>,
    pub play_strip: Vec<PlayStripBin>,
    pub top_tracks: Vec<RelatedEntityItem>,
    pub period_plays: i64,
    pub previous_plays: Option<i64>,
    pub hourly_plays: [u32; 24],
    pub sources: Vec<SourceWordStat>,
    pub artists: Vec<RelatedEntityItem>,
    pub albums: Vec<RelatedEntityItem>,
    /// Limited to small result sets. Longer histories use the date bins.
    pub individual_plays: Vec<EntityPlay>,
    /// One-based chart rank, including entries below the chart display limit.
    pub rank: Option<i32>,
    /// Sound world of the leading track, when mapped.
    pub sound_world: Option<String>,
    pub overall_peak_hour: Option<i32>,
    pub last_played_time: Option<String>,
    pub skip_median_ms: Option<i64>,
    pub max_skip_ms: Option<i64>,
    pub track_count: i32,
    pub album_count: i32,
    /// Nonempty days in order, independent of the bounded play strip.
    pub daily_plays: Vec<PlayStripBin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CosmosInitPayload {
    pub packed_soa_20b: Vec<u8>,
    pub total_tracks: usize,
    pub lit_tracks: usize,
    pub brightest_track_key: Option<String>,
    pub brightest_file_id: Option<i32>,
    pub max_plays: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CosmosNodeDetail {
    pub file_id: i32,
    pub track_uuid: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub sector_id: String,
    pub sector_confidence: f64,
    pub coords: Vec<(u8, [f32; 3])>,
    pub top_atoms: Vec<(u16, f32)>,
    pub neighbors: Vec<(u32, u16)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CosmosRoute {
    pub hops: Vec<i32>,
    pub total_similarity: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CosmosJourneyMode {
    ByMonth,
    BySession,
    ByDate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CosmosJourneyPoint {
    pub label: String,
    pub centroid: [f32; 3],
    pub plays: i64,
    /// Most played mapped track, with file ID breaking ties.
    pub representative_file_id: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CosmosJourney {
    pub mode: CosmosJourneyMode,
    pub points: Vec<CosmosJourneyPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CosmosSteerResult {
    pub file_id: i32,
    pub track_uuid: String,
    pub sector_id: String,
    pub score: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryDiagnostics {
    pub total_events: u64,
    pub total_daily_rollups: u64,
    pub total_monthly_rollups: u64,
    pub total_sessions: u64,
    pub dirty_dates_pending: u64,
    pub cosmos_indexed_tracks: u64,
    pub rollup_version: u32,
    pub earliest_date: Option<String>,
    pub latest_date: Option<String>,
}
