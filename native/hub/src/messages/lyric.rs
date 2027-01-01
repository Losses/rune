use requests::NamedLibraries;
use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

use super::playback::PlayingItemRef;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub struct LyricContentLine {
    pub start_time: i32,
    pub end_time: i32,
    pub sections: Vec<LyricContentLineSection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub struct LyricContentLineSection {
    pub start_time: i32,
    pub end_time: i32,
    pub content: String,
}

#[derive(Clone, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct GetLyricByTrackIdRequest {
    pub item: Option<PlayingItemRef>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, RustSignal)]
pub struct GetLyricByTrackIdResponse {
    pub item: PlayingItemRef,
    pub lines: Vec<LyricContentLine>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Reads whether this device may look up lyrics online when a track has none of its own.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct GetOnlineLyricsRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Whether this device may look up lyrics online and the current disk cache usage.
#[derive(Clone, Deserialize, Serialize, RustSignal)]
pub struct GetOnlineLyricsResponse {
    pub enabled: bool,
    #[serde(default)]
    pub cached_tracks: u64,
    #[serde(default)]
    pub cache_entries: u64,
    #[serde(default)]
    pub cache_size_bytes: u64,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Allows or stops looking up lyrics at an online lyrics database on this device.
/// When `clear_cache` is set with `enabled == false`, also deletes the kept consent
/// and cache folder on disk (as a factory reset does).
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SetOnlineLyricsRequest {
    pub enabled: bool,
    #[serde(default)]
    pub clear_cache: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Sent once the choice is kept. A failure is a typed request failure.
#[derive(Clone, Deserialize, Serialize, RustSignal)]
pub struct SetOnlineLyricsResponse {
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Clears cached online lyrics on this device while keeping the user's opt-in preference.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct ClearOnlineLyricsCacheRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Cache usage remaining after clearing cached online lyrics (all zeros on success).
#[derive(Clone, Deserialize, Serialize, RustSignal)]
pub struct ClearOnlineLyricsCacheResponse {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub cached_tracks: u64,
    #[serde(default)]
    pub cache_entries: u64,
    #[serde(default)]
    pub cache_size_bytes: u64,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Broadcast whenever this device's online lyrics setting or cache changes (toggle, clear cache,
/// or factory reset).
#[derive(Clone, Deserialize, Serialize, RustSignal)]
pub struct OnlineLyricsSettingsUpdated {
    pub enabled: bool,
    #[serde(default)]
    pub cached_tracks: u64,
    #[serde(default)]
    pub cache_entries: u64,
    #[serde(default)]
    pub cache_size_bytes: u64,
    #[serde(default)]
    pub cache_generation: u64,
}

crate::implement_rinf_rust_signal_trait!(OnlineLyricsSettingsUpdated);
