use requests::NamedLibraries;
use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

/// Local GUI invalidation after a committed history write. No listening
/// metadata is included or forwarded to paired controllers.
#[derive(Deserialize, Serialize, RustSignal)]
pub struct HistoryChanged {
    pub record_id: String,
}

crate::implement_rinf_rust_signal_trait!(HistoryChanged);

// ---------------------------------------------------------------------------
// Shared externally tagged enums & value objects (Rinf 8.11 bincode safe)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece, NamedLibraries)]
pub enum HistoryPeriodScope {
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

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece, NamedLibraries,
)]
pub enum HistoryEntityKindSignal {
    Artist,
    Album,
    Track,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece, NamedLibraries)]
pub struct HistoryEntityRefSignal {
    pub kind: HistoryEntityKindSignal,
    pub key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum HistoryPlayOutcome {
    PlayedThrough,
    Partial,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum HistoryPlaySourceContext {
    Album,
    Playlist,
    Mix,
    Cosmos,
    Search,
    Queue,
    Unknown,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece, NamedLibraries,
)]
pub enum HistoryRecordingPolicy {
    Normal,
    Incognito,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub struct HistoryDateRange {
    pub start_date: String,
    pub end_date: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub struct HistoryComparableRange {
    pub current: Option<HistoryDateRange>,
    pub previous: Option<HistoryDateRange>,
}

// ---------------------------------------------------------------------------
// 1. Jump List
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryJumpListRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
    /// Local day used to compute the same week as the period selector.
    #[serde(default)]
    pub today_local_date: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryJumpListYear {
    pub year: i32,
    pub months: Vec<u8>,
    pub plays: i64,
    pub listened_ms: i64,
    /// January through December, for the month tiles in the period selector.
    pub month_plays: Option<Vec<i64>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryJumpListResponse {
    pub years: Vec<HistoryJumpListYear>,
    pub earliest_date: Option<String>,
    pub latest_date: Option<String>,
    pub total_plays: i64,
    #[serde(default)]
    pub call_id: Option<u64>,
    pub this_week_plays: Option<i64>,
}

// ---------------------------------------------------------------------------
// 2. Overview Core
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryOverviewCoreRequest {
    pub scope: HistoryPeriodScope,
    #[serde(default)]
    pub today_local_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySpreadSummary {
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
    pub new_tracks: u32,
    pub returning_tracks: u32,
    pub new_artists: u32,
    pub returning_artists: u32,
    pub new_artists_pct: f64,
    pub returning_artists_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryArtistChartEntry {
    pub artist_key: String,
    pub name: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub rank: u32,
    pub prev_rank: Option<u32>,
    pub rank_delta: Option<i32>,
    pub is_new_ever: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryAlbumChartEntry {
    pub album_key: String,
    pub title: String,
    pub artist: String,
    pub cover_art_uuid: Option<String>,
    pub plays: i64,
    pub listened_ms: i64,
    pub rank: u32,
    pub prev_rank: Option<u32>,
    pub rank_delta: Option<i32>,
    pub is_new_ever: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryTrackChartEntry {
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_art_uuid: Option<String>,
    pub plays: i64,
    pub listened_ms: i64,
    pub rank: u32,
    pub prev_rank: Option<u32>,
    pub rank_delta: Option<i32>,
    pub is_new_ever: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryOverviewCoreResponse {
    pub resolved_range: HistoryComparableRange,
    pub plays: i64,
    pub listened_ms: i64,
    pub completed_plays: i64,
    pub skipped_plays: i64,
    pub partial_plays: i64,
    pub active_days: u32,
    pub unique_tracks: u32,
    pub unique_artists: u32,
    pub unique_albums: u32,
    pub prev_plays: i64,
    pub prev_listened_ms: i64,
    pub prev_completed_plays: i64,
    pub plays_delta_pct: Option<f64>,
    pub listened_ms_delta_pct: Option<f64>,
    pub top_artists: Vec<HistoryArtistChartEntry>,
    pub top_albums: Vec<HistoryAlbumChartEntry>,
    pub top_tracks: Vec<HistoryTrackChartEntry>,
    pub spread: HistorySpreadSummary,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 3. Overview Lazy
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryOverviewLazyRequest {
    pub scope: HistoryPeriodScope,
    #[serde(default)]
    pub today_local_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryDaypartSummary {
    pub name: String,
    pub start_hour: u8,
    pub end_hour: u8,
    pub plays: i64,
    pub share_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySoundWorldShare {
    pub sector_id: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub share_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryOverviewLazyResponse {
    pub active_days: u32,
    pub longest_streak: u32,
    pub hourly_plays: Vec<u32>,
    pub peak_hour: u8,
    pub previous_peak_hour: Option<u8>,
    pub previous_longest_streak: u32,
    pub previous_sound_world_shares: Vec<HistorySoundWorldShare>,
    pub dayparts: Vec<HistoryDaypartSummary>,
    pub sound_world_shares: Vec<HistorySoundWorldShare>,
    pub sound_world_timeline: Vec<HistorySoundWorldTimeBucket>,
    pub days: Vec<HistoryCalendarDayCell>,
    pub previous_days: Vec<HistoryCalendarDayCell>,
    pub total_sessions: u32,
    pub previous_sessions: u32,
    pub skip_route: Vec<u32>,
    pub completion_rate: f64,
    pub skip_rate: f64,
    pub median_skip_ms: i64,
    pub top_source_context: HistoryPlaySourceContext,
    #[serde(default)]
    pub call_id: Option<u64>,
    pub busiest_artist: Option<String>,
    /// Leading artist among plays that started in the local peak hour.
    pub peak_artist: Option<String>,
    /// Skips by track progress in 40 equal intervals of 2.5 percent.
    #[serde(default)]
    pub skip_band: Vec<u32>,
}

// ---------------------------------------------------------------------------
// 4. Deep Page (Activity, TopCharts, Calendar, Clock, Taste, Habits)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece, NamedLibraries)]
pub enum HistoryArtistGrouping {
    Week,
    Dayparts,
    Seasons,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece, NamedLibraries)]
pub enum HistoryDeepPageKind {
    Activity,
    TopCharts,
    Calendar {
        selected_date: Option<String>,
    },
    Clock {
        selected_hour: Option<u8>,
        #[serde(default)]
        include_period_tone: Option<bool>,
    },
    Taste,
    Habits,
    ArtistLeaders {
        grouping: HistoryArtistGrouping,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryDeepPageRequest {
    pub scope: HistoryPeriodScope,
    pub page: HistoryDeepPageKind,
    #[serde(default)]
    pub today_local_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySessionSegment {
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub started_at: String,
    pub listened_ms: i64,
    pub outcome: HistoryPlayOutcome,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySessionSummary {
    pub session_id: String,
    pub device_id: String,
    pub local_date: String,
    pub started_at: String,
    pub ended_at: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub skipped_plays: i32,
    pub segments: Vec<HistorySessionSegment>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryActivityPayload {
    pub days: Vec<HistoryCalendarDayCell>,
    pub previous_days: Vec<HistoryCalendarDayCell>,
    /// Flattened 7x24 heatmap (row-major: `day_of_week * 24 + hour`).
    pub heatmap_7x24: Vec<u32>,
    pub weekday_plays: i64,
    pub weekend_plays: i64,
    pub weekday_listened_ms: i64,
    pub weekend_listened_ms: i64,
    pub total_sessions: u32,
    pub median_session_ms: i64,
    pub longest_sessions: Vec<HistorySessionSummary>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryTopChartsPayload {
    pub artists: Vec<HistoryArtistChartEntry>,
    pub albums: Vec<HistoryAlbumChartEntry>,
    pub tracks: Vec<HistoryTrackChartEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryCalendarDayCell {
    pub local_date: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub quantile: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryBiggestDayEntry {
    pub local_date: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub top_track_key: Option<String>,
    pub top_album_uuid: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryDayEventEntry {
    pub event_uuid: String,
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub started_at: String,
    pub listened_ms: i64,
    pub outcome: HistoryPlayOutcome,
    pub source_context: HistoryPlaySourceContext,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySelectedDayDetail {
    pub local_date: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub hourly_plays: Vec<u32>,
    pub events: Vec<HistoryDayEventEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryCalendarPayload {
    pub active_days: u32,
    pub previous_active_days: Option<u32>,
    pub longest_streak: u32,
    pub best_gap_days: u32,
    pub gap_end_date: Option<String>,
    pub quantiles: Vec<u32>,
    pub days: Vec<HistoryCalendarDayCell>,
    pub biggest_days: Vec<HistoryBiggestDayEntry>,
    pub selected_day: Option<HistorySelectedDayDetail>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryToneProfile6D {
    pub valence: f64,
    pub arousal: f64,
    pub energy: f64,
    pub danceability: f64,
    pub acousticness: f64,
    pub instrumentalness: f64,
    pub avg_bpm: f64,
    pub analyzed_plays: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySelectedHourDetail {
    pub hour: u8,
    pub plays: i64,
    pub completed_plays: i64,
    pub tone_profile: HistoryToneProfile6D,
    pub top_tracks: Vec<HistoryTrackChartEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryClockPayload {
    pub hourly_plays: Vec<u32>,
    pub dayparts: Vec<HistoryDaypartSummary>,
    pub selected_hour: Option<HistorySelectedHourDetail>,
    pub period_tone: Option<HistoryToneProfile6D>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySoundWorldTimeBucket {
    pub bucket_label: String,
    pub sectors: Vec<HistorySoundWorldShare>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySeasonSummary {
    pub season: String,
    pub plays: i64,
    pub listened_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryReleaseYearBucket {
    pub release_year: i32,
    pub plays: i64,
    pub unique_tracks: u32,
    pub albums: Vec<HistoryRelatedEntityItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryTastePayload {
    pub sound_worlds: Vec<HistorySoundWorldShare>,
    pub previous_sound_worlds: Vec<HistorySoundWorldShare>,
    pub sound_world_timeline: Vec<HistorySoundWorldTimeBucket>,
    pub seasons: Vec<HistorySeasonSummary>,
    pub release_years: Vec<HistoryReleaseYearBucket>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistorySourceWordStat {
    pub context: HistoryPlaySourceContext,
    pub plays: i64,
    pub completed_plays: i64,
    pub completion_rate: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryCoverToCoverAlbum {
    pub album_key: String,
    pub title: String,
    pub artist: String,
    pub plays: i64,
    pub completed_plays: i64,
    pub completion_rate: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryHabitsPayload {
    pub played_through: i64,
    pub partial: i64,
    pub skipped: i64,
    pub previous_played_through: i64,
    pub previous_partial: i64,
    pub previous_skipped: i64,
    pub completion_rate: f64,
    pub skip_rate: f64,
    pub source_words: Vec<HistorySourceWordStat>,
    pub skip_route: Vec<u32>,
    pub median_skip_ms: i64,
    pub skip_stretch_ms: i64,
    pub cover_to_cover_albums: Vec<HistoryCoverToCoverAlbum>,
    /// Skips by track progress in 40 equal intervals of 2.5 percent.
    #[serde(default)]
    pub skip_band: Vec<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub enum HistoryDeepPagePayload {
    Activity(HistoryActivityPayload),
    TopCharts(HistoryTopChartsPayload),
    Calendar(HistoryCalendarPayload),
    Clock(HistoryClockPayload),
    Taste(HistoryTastePayload),
    Habits(HistoryHabitsPayload),
    ArtistLeaders(std::collections::HashMap<u8, HistoryRelatedEntityItem>),
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryDeepPageResponse {
    pub payload: HistoryDeepPagePayload,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 5. Timeline
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryTimelineRequest {
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryTimelineDayEntry {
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

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryTimelineResponse {
    pub year: i32,
    pub available_years: Vec<i32>,
    pub days: Vec<HistoryTimelineDayEntry>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 6. Entity Flyout
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryEntityFlyoutRequest {
    pub entity: HistoryEntityRefSignal,
    pub scope: HistoryPeriodScope,
    #[serde(default)]
    pub today_local_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryPlayStripBin {
    pub bin_index: u32,
    pub start_date: String,
    pub end_date: String,
    pub plays: u32,
    pub listened_ms: i64,
    pub completed_plays: Option<u32>,
    pub skipped_plays: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryRelatedEntityItem {
    pub key: String,
    pub name: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub completed_plays: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryEntityFlyoutResponse {
    pub entity: HistoryEntityRefSignal,
    pub display_name: String,
    pub plays: i64,
    pub listened_ms: i64,
    pub completed_plays: i64,
    pub skipped_plays: i64,
    pub first_played_date: Option<String>,
    pub last_played_date: Option<String>,
    pub play_strip: Vec<HistoryPlayStripBin>,
    pub top_tracks: Vec<HistoryRelatedEntityItem>,
    #[serde(default)]
    pub call_id: Option<u64>,
    pub period_plays: i64,
    pub previous_plays: Option<i64>,
    pub hourly_plays: Vec<u32>,
    pub sources: Vec<HistorySourceWordStat>,
    pub artists: Vec<HistoryRelatedEntityItem>,
    pub albums: Vec<HistoryRelatedEntityItem>,
    pub individual_plays: Vec<HistoryEntityPlay>,
    pub rank: Option<i32>,
    pub sound_world: Option<String>,
    pub overall_peak_hour: Option<i32>,
    pub last_played_time: Option<String>,
    pub skip_median_ms: Option<i64>,
    pub max_skip_ms: Option<i64>,
    pub track_count: Option<i32>,
    pub album_count: Option<i32>,
    pub daily_plays: Option<Vec<HistoryPlayStripBin>>,
}

/// A mark on the short per-play strip, oldest first. Longer strips use date bins.
#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryEntityPlay {
    pub local_date: String,
    pub local_hour: i32,
    pub title: String,
    pub listened_ms: i64,
    pub duration_ms: i64,
    pub outcome: HistoryPlayOutcome,
    pub local_minute: Option<i32>,
}

/// A single visible batch of catalog references and known cover identities.
/// Journey calculations may skip cover IO to resolve just the track IDs.
#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryArtworkRequest {
    pub entities: Vec<HistoryEntityRefSignal>,
    pub cover_art_uuids: Vec<String>,
    pub bake_covers: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// A catalog lookup. Only track items carry a playable file ID.
#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct HistoryArtworkItem {
    pub entity: HistoryEntityRefSignal,
    pub file_id: Option<i32>,
    pub path: Option<String>,
}

/// Artwork and file IDs in request order, plus paths keyed by cover UUID.
#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryArtworkResponse {
    pub items: Vec<HistoryArtworkItem>,
    pub cover_paths: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 7. Cosmos Init (20 B/track packed SoA)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct CosmosInitRequest {
    pub scope: HistoryPeriodScope,
    pub pipeline_sha256: String,
    pub projection_version: i32,
    pub taxonomy_version: i32,
    #[serde(default)]
    pub lens_id: u8,
    #[serde(default)]
    pub today_local_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
    /// The read-only overview samples the local semantic lens. Counts still
    /// refer to the full map, not the number of packed preview records.
    #[serde(default)]
    pub preview_only: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct CosmosInitResponse {
    pub packed_soa_20b: Vec<u8>,
    pub total_tracks: u32,
    pub lit_tracks: u32,
    pub brightest_track_key: Option<String>,
    pub brightest_file_id: Option<i32>,
    pub max_plays: u32,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 8. Cosmos Node Detail
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct CosmosNodeDetailRequest {
    pub file_id: i32,
    pub pipeline_sha256: String,
    pub projection_version: i32,
    pub taxonomy_version: i32,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct CosmosLensCoord {
    pub lens_id: u8,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct CosmosTopAtom {
    pub atom_id: u16,
    pub weight: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct CosmosNeighborEdge {
    pub file_id: u32,
    pub similarity_q16: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct CosmosNodeDetailSignal {
    pub file_id: i32,
    pub track_uuid: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub sector_id: String,
    pub sector_confidence: f64,
    pub coords: Vec<CosmosLensCoord>,
    pub top_atoms: Vec<CosmosTopAtom>,
    pub neighbors: Vec<CosmosNeighborEdge>,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct CosmosNodeDetailResponse {
    pub detail: Option<CosmosNodeDetailSignal>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 9. Cosmos Steer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece, NamedLibraries)]
pub struct CosmosSteerWeight {
    pub concept_index: u32,
    pub weight: i8,
}

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct CosmosSteerRequest {
    pub pipeline_sha256: String,
    pub projection_version: i32,
    pub taxonomy_version: i32,
    pub weights: Vec<CosmosSteerWeight>,
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct CosmosSteerResultSignal {
    pub file_id: i32,
    pub track_uuid: String,
    pub sector_id: String,
    pub score: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct CosmosSteerResponse {
    pub results: Vec<CosmosSteerResultSignal>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Find neighbors of one analyzed track in Rune's local eight-trait projection.
#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct CosmosNearbyRequest {
    pub seed_file_id: i32,
    pub weights: Vec<CosmosSteerWeight>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Up to seven other tracks in descending order of cosine similarity.
#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct CosmosNearbyResponse {
    pub file_ids: Vec<i32>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Monthly centroids and representative tracks for the current map projection.
#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct CosmosMonthlyJourneyRequest {
    pub scope: HistoryPeriodScope,
    pub lens_id: u8,
    pub today_local_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// A stop is weighted by the plays in this month within the requested period.
#[derive(Clone, Debug, Serialize, Deserialize, SignalPiece)]
pub struct CosmosMonthlyStop {
    pub year_month: String,
    pub plays: i64,
    pub file_id: i32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// Chronological stops with at least one track represented on the map.
#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct CosmosMonthlyJourneyResponse {
    pub stops: Vec<CosmosMonthlyStop>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 10. History Delete Event
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryDeleteEventRequest {
    #[serde(default)]
    pub event_uuid: Option<String>,
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub end_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryDeleteEventResponse {
    pub deleted_count: u32,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 11. History Diagnostics
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct HistoryDiagnosticsRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct HistoryDiagnosticsResponse {
    pub total_events: u64,
    pub total_daily_rollups: u64,
    pub total_monthly_rollups: u64,
    pub total_sessions: u64,
    pub dirty_dates_pending: u64,
    pub cosmos_indexed_tracks: u64,
    pub rollup_version: u32,
    pub earliest_date: Option<String>,
    pub latest_date: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

// ---------------------------------------------------------------------------
// 12. Set Recording Policy
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct SetRecordingPolicyRequest {
    pub policy: HistoryRecordingPolicy,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct SetRecordingPolicyResponse {
    pub policy: HistoryRecordingPolicy,
    #[serde(default)]
    pub call_id: Option<u64>,
}
