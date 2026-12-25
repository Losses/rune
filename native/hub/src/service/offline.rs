//! Generic offline download cache, streaming download worker, and reachability tracking for
//! streaming service libraries.
//!
//! Files live under `<config>/service-libraries/<library_id>/offline/` so removing the library
//! cleans them up automatically. All directories and files are created private to the owner
//! via [`crate::service::store::{create_private_dir, create_private_file}`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use database::playing_item::PlayingItemMetadataSummary;
use futures::StreamExt;
use futures::future::BoxFuture;
use playback::player::PlayingItem;
use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs as tokio_fs;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::sync::{Mutex as AsyncMutex, Notify, Semaphore};
use tokio::task::JoinHandle;
use tokio::time as tokio_time;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::messages::{LibraryContentChanged, LyricContentLine};
use crate::service::covers::MAX_COVER_BYTES;
use crate::service::folder::service_library_folder;
use crate::service::store::{create_private_dir, create_private_file};
use crate::utils::Broadcaster;

/// On-disk state format version.
pub(crate) const OFFLINE_STATE_FORMAT: u32 = 1;

/// Marker written when a cache directory purge fails so revocation survives restarts.
pub(crate) const PURGE_TOMBSTONE_FILE: &str = ".purge-pending";

/// Maximum concurrent streaming audio downloads.
const MAX_CONCURRENT_DOWNLOADS: usize = 2;

/// Streaming buffer size for writing audio chunks to disk.
const STREAM_BUF_CAPACITY: usize = 64 * 1024;

/// Window used to coalesce `LibraryContentChanged` notifications.
const CHANGE_COALESCE_WINDOW: Duration = Duration::from_millis(400);

/// Default reconnect probe backoff schedule when a service is offline.
const DEFAULT_PROBE_BACKOFF: [Duration; 3] = [
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Computes lowercase hex SHA-256 of `key` for safe, collision-free cache filenames.
pub(crate) fn sha256_hex(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Folder holding the offline cache of `library_id`.
pub(crate) fn offline_cache_root(config_dir: &Path, library_id: Uuid) -> PathBuf {
    service_library_folder(config_dir, library_id).join("offline")
}

/// Sanitizes a preferred audio file extension to lowercase ASCII alphanumerics.
pub(crate) fn sanitize_extension(raw: Option<&str>) -> Option<String> {
    let ext = raw?.trim().trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty() || ext.len() > 10 || ext == "audio" {
        return None;
    }
    if ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Some(ext)
    } else {
        None
    }
}

/// Infers an audio file extension from an HTTP `Content-Type` header value.
pub(crate) fn extension_from_content_type(content_type: Option<&str>) -> Option<String> {
    let mime = content_type?.split(';').next()?.trim().to_ascii_lowercase();
    let ext = match mime.as_str() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" | "audio/aacp" => "aac",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/webm" => "webm",
        "audio/ape" | "audio/x-ape" => "ape",
        "audio/x-wavpack" => "wv",
        _ => return None,
    };
    Some(ext.to_owned())
}

/// Picks the best audio extension from metadata or HTTP headers.
pub(crate) fn choose_audio_extension(
    preferred: Option<&str>,
    content_type: Option<&str>,
) -> String {
    sanitize_extension(preferred)
        .or_else(|| extension_from_content_type(content_type))
        .unwrap_or_else(|| "audio".to_owned())
}

/// Persisted offline selection rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OfflineDownloadRule {
    pub(crate) rule_id: String,
    pub(crate) queries: Vec<(String, String)>,
    pub(crate) mix_id: Option<i32>,
    pub(crate) enabled: bool,
    pub(crate) track_keys: Vec<String>,
    pub(crate) resolved_at: i64,
}

/// Persisted track metadata summary independent of `PlayingItem` enum serialization.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OfflineTrackSummary {
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) album: String,
    pub(crate) duration: f64,
    pub(crate) track_number: i32,
}

impl OfflineTrackSummary {
    pub(crate) fn to_playing_item_summary(
        &self,
        library_id: Uuid,
        track_key: &str,
    ) -> PlayingItemMetadataSummary {
        PlayingItemMetadataSummary {
            item: PlayingItem::LibraryTrack {
                library_id,
                track: track_key.to_owned(),
            },
            artist: self.artist.clone(),
            album: self.album.clone(),
            title: self.title.clone(),
            duration: self.duration,
            track_number: self.track_number,
        }
    }
}

/// Persisted entry for a single downloaded track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OfflineTrackEntry {
    pub(crate) track_key: String,
    pub(crate) rel_audio_path: String,
    pub(crate) ext: String,
    pub(crate) size_bytes: u64,
    pub(crate) summary: OfflineTrackSummary,
    #[serde(default)]
    pub(crate) cover_key: Option<String>,
    #[serde(default)]
    pub(crate) cover_rel_path: Option<String>,
    #[serde(default)]
    pub(crate) lyrics: Option<Vec<LyricContentLine>>,
    pub(crate) cached_at: i64,
}

/// Lightweight track record kept in [`OfflineCatalogSnapshot`] for offline browsing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OfflineCatalogTrack {
    pub(crate) track_key: String,
    #[serde(default)]
    pub(crate) peer_id: Option<i32>,
    pub(crate) summary: OfflineTrackSummary,
    #[serde(default)]
    pub(crate) cover_key: Option<String>,
}

/// Lightweight collection (playlist / mix / album / artist) kept for offline browsing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OfflineCollectionRecord {
    pub(crate) id: i32,
    #[serde(default)]
    pub(crate) remote_id: Option<String>,
    pub(crate) name: String,
    pub(crate) track_keys: Vec<String>,
}

/// Offline-browsable catalogue snapshot associated with downloaded/selected rules.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct OfflineCatalogSnapshot {
    #[serde(default)]
    pub(crate) tracks: BTreeMap<String, OfflineCatalogTrack>,
    #[serde(default)]
    pub(crate) playlists: Vec<OfflineCollectionRecord>,
    #[serde(default)]
    pub(crate) mixes: Vec<OfflineCollectionRecord>,
    #[serde(default)]
    pub(crate) albums: Vec<OfflineCollectionRecord>,
    #[serde(default)]
    pub(crate) artists: Vec<OfflineCollectionRecord>,
    #[serde(default)]
    pub(crate) mix_queries: BTreeMap<i32, Vec<(String, String)>>,
}

impl OfflineCatalogSnapshot {
    /// Records or updates a track in the snapshot.
    pub(crate) fn upsert_track(&mut self, track: OfflineCatalogTrack) {
        self.tracks.insert(track.track_key.clone(), track);
    }

    /// Inserts or replaces a playlist record.
    pub(crate) fn upsert_playlist(&mut self, record: OfflineCollectionRecord) {
        upsert_collection(&mut self.playlists, record);
    }

    /// Inserts or replaces a mix record.
    pub(crate) fn upsert_mix(&mut self, record: OfflineCollectionRecord) {
        upsert_collection(&mut self.mixes, record);
    }

    /// Inserts or replaces an album record.
    pub(crate) fn upsert_album(&mut self, record: OfflineCollectionRecord) {
        upsert_collection(&mut self.albums, record);
    }

    /// Inserts or replaces an artist record.
    pub(crate) fn upsert_artist(&mut self, record: OfflineCollectionRecord) {
        upsert_collection(&mut self.artists, record);
    }

    /// Filters and sorts tracks matching Rune `MixQuery` `(operator, parameter)` pairs while
    /// preserving playlist/album/mix order. Multiple `lib::track` selectors union together;
    /// sorting/filtering directives are never matched as title text.
    pub(crate) fn matching_track_keys(&self, queries: &[(String, String)]) -> Vec<String> {
        if queries.is_empty() {
            return self.tracks.keys().cloned().collect();
        }
        // Combine `lib::*` selectors with OR union (matching database mix query semantics),
        // preserving first-seen order and deduplicating even when a playlist contains repeats.
        let mut union_keys: Vec<String> = Vec::new();
        let mut union_seen: HashSet<String> = HashSet::new();
        let mut has_union_selector = false;
        let mut text_filters: Vec<HashSet<String>> = Vec::new();
        let mut filter_with_cover = false;
        let mut sort_spec: Option<(&str, bool)> = None;

        for (op, param) in queries {
            let trimmed = param.trim();
            match op.as_str() {
                "sort::track_number" | "sort::title" | "sort::artist" | "sort::album" => {
                    let asc = !trimmed.eq_ignore_ascii_case("false");
                    sort_spec = Some((op.as_str(), asc));
                }
                "filter::with_cover_art" => {
                    if !trimmed.eq_ignore_ascii_case("false") {
                        filter_with_cover = true;
                    }
                }
                other if other.starts_with("pipe::") || other.starts_with("sort::") => {}
                other @ ("lib::playlist" | "lib::mix" | "lib::album" | "lib::artist"
                | "lib::track" | "lib::all") => {
                    has_union_selector = true;
                    let mut matched = Vec::new();
                    match other {
                        "lib::playlist" => {
                            if let Ok(id) = trimmed.parse::<i32>()
                                && let Some(col) = self.playlists.iter().find(|c| c.id == id)
                            {
                                matched.extend(col.track_keys.iter().cloned());
                            } else if let Some(col) = self
                                .playlists
                                .iter()
                                .find(|c| c.remote_id.as_deref() == Some(trimmed))
                            {
                                matched.extend(col.track_keys.iter().cloned());
                            }
                        }
                        "lib::mix" => {
                            if let Ok(id) = trimmed.parse::<i32>() {
                                if let Some(col) = self.mixes.iter().find(|c| c.id == id) {
                                    matched.extend(col.track_keys.iter().cloned());
                                } else if let Some(inner) = self.mix_queries.get(&id) {
                                    matched.extend(self.matching_track_keys(inner));
                                }
                            } else if let Some(col) = self
                                .mixes
                                .iter()
                                .find(|c| c.remote_id.as_deref() == Some(trimmed))
                            {
                                matched.extend(col.track_keys.iter().cloned());
                            }
                        }
                        "lib::album" => {
                            if let Ok(id) = trimmed.parse::<i32>()
                                && let Some(col) = self.albums.iter().find(|c| c.id == id)
                            {
                                matched.extend(col.track_keys.iter().cloned());
                            } else if let Some(col) = self
                                .albums
                                .iter()
                                .find(|c| c.remote_id.as_deref() == Some(trimmed))
                            {
                                matched.extend(col.track_keys.iter().cloned());
                            } else {
                                for track in self.tracks.values() {
                                    if track.summary.album.eq_ignore_ascii_case(trimmed) {
                                        matched.push(track.track_key.clone());
                                    }
                                }
                            }
                        }
                        "lib::artist" => {
                            if let Ok(id) = trimmed.parse::<i32>()
                                && let Some(col) = self.artists.iter().find(|c| c.id == id)
                            {
                                matched.extend(col.track_keys.iter().cloned());
                            } else if let Some(col) = self
                                .artists
                                .iter()
                                .find(|c| c.remote_id.as_deref() == Some(trimmed))
                            {
                                matched.extend(col.track_keys.iter().cloned());
                            } else {
                                for track in self.tracks.values() {
                                    if track.summary.artist.eq_ignore_ascii_case(trimmed) {
                                        matched.push(track.track_key.clone());
                                    }
                                }
                            }
                        }
                        "lib::track" => {
                            if self.tracks.contains_key(trimmed) {
                                matched.push(trimmed.to_owned());
                            } else if let Ok(id) = trimmed.parse::<i32>() {
                                if let Some(track) =
                                    self.tracks.values().find(|t| t.peer_id == Some(id))
                                {
                                    matched.push(track.track_key.clone());
                                } else if id > 0
                                    && let Some((_, track)) =
                                        self.tracks.iter().nth((id - 1) as usize)
                                    && track.peer_id.is_none()
                                {
                                    matched.push(track.track_key.clone());
                                }
                            }
                        }
                        "lib::all" => {
                            matched.extend(self.tracks.keys().cloned());
                        }
                        _ => {}
                    }
                    for key in matched {
                        if union_seen.insert(key.clone()) {
                            union_keys.push(key);
                        }
                    }
                }
                _ => {
                    // Explicit search terms stay non-empty text filters; unknown directives
                    // without lib:: prefix are ignored rather than matching "true" as a title.
                    if op.as_str() == "lib::query" {
                        let needle = trimmed.to_ascii_lowercase();
                        let matched: HashSet<String> = self
                            .tracks
                            .values()
                            .filter(|track| {
                                needle.is_empty()
                                    || track.summary.title.to_ascii_lowercase().contains(&needle)
                                    || track.summary.artist.to_ascii_lowercase().contains(&needle)
                                    || track.summary.album.to_ascii_lowercase().contains(&needle)
                                    || track.track_key == trimmed
                            })
                            .map(|track| track.track_key.clone())
                            .collect();
                        text_filters.push(matched);
                    }
                }
            }
        }

        let mut ordered: Vec<String> = if has_union_selector {
            union_keys
        } else {
            self.tracks.keys().cloned().collect()
        };
        for allowed in text_filters {
            ordered.retain(|k| allowed.contains(k));
        }

        if filter_with_cover {
            ordered.retain(|k| {
                self.tracks
                    .get(k)
                    .is_some_and(|t| t.cover_key.as_ref().is_some_and(|c| !c.is_empty()))
            });
        }

        if let Some((sort_op, asc)) = sort_spec {
            ordered.sort_by(|a, b| {
                let ta = self.tracks.get(a);
                let tb = self.tracks.get(b);
                let ord = match (ta, tb) {
                    (Some(ta), Some(tb)) => match sort_op {
                        "sort::track_number" => {
                            ta.summary.track_number.cmp(&tb.summary.track_number)
                        }
                        "sort::title" => ta
                            .summary
                            .title
                            .to_ascii_lowercase()
                            .cmp(&tb.summary.title.to_ascii_lowercase()),
                        "sort::artist" => ta
                            .summary
                            .artist
                            .to_ascii_lowercase()
                            .cmp(&tb.summary.artist.to_ascii_lowercase()),
                        "sort::album" => ta
                            .summary
                            .album
                            .to_ascii_lowercase()
                            .cmp(&tb.summary.album.to_ascii_lowercase()),
                        _ => std::cmp::Ordering::Equal,
                    },
                    _ => std::cmp::Ordering::Equal,
                };
                if asc { ord } else { ord.reverse() }
            });
        }

        ordered
    }
}

fn upsert_collection(target: &mut Vec<OfflineCollectionRecord>, record: OfflineCollectionRecord) {
    let found = target.iter_mut().find(|item| {
        if item.remote_id.is_some() || record.remote_id.is_some() {
            item.remote_id == record.remote_id
        } else {
            item.id == record.id
        }
    });
    if let Some(existing) = found {
        *existing = record;
    } else {
        target.push(record);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OfflineStateFile {
    format: u32,
    #[serde(default)]
    account_scope: String,
    #[serde(default)]
    rules: Vec<OfflineDownloadRule>,
    #[serde(default)]
    tracks: BTreeMap<String, OfflineTrackEntry>,
    #[serde(default)]
    catalog: OfflineCatalogSnapshot,
}

impl Default for OfflineStateFile {
    fn default() -> Self {
        Self {
            format: OFFLINE_STATE_FORMAT,
            account_scope: String::new(),
            rules: Vec::new(),
            tracks: BTreeMap::new(),
            catalog: OfflineCatalogSnapshot::default(),
        }
    }
}

/// Persistent offline cache for a single streaming service library.
///
/// Storage is currently bounded by the user's explicitly enabled download rules. Global byte
/// quotas and free-disk-space thresholds are intentionally deferred to a separate follow-up PR
/// to keep this change focused.
pub(crate) struct ServiceOfflineCache {
    root: PathBuf,
    library_id: Uuid,
    broadcaster: Arc<dyn Broadcaster>,
    change_pending: Arc<AtomicBool>,
    state: Mutex<OfflineStateFile>,
    /// Protects disk writes, renames, cleanup, and purge so state and files stay consistent.
    io_lock: Mutex<()>,
    /// Serializes concurrent rule mutations across async resolution and commit steps.
    rule_lock: AsyncMutex<()>,
    /// Bumped on every rule update or purge so in-flight workers can drop stale commits.
    revision: AtomicU64,
    /// Bumped on purge so tasks started before purge do not commit after purge.
    generation: AtomicU64,
    /// Tracks keys currently being downloaded across any worker sharing this cache so two
    /// workers never write the same `.part` file concurrently.
    in_flight: Arc<Mutex<HashSet<String>>>,
    /// When set, all reads fail closed until account scope is explicitly reset.
    revoked: AtomicBool,
    /// Tracks whether the disk purge for the current revoked state completed successfully.
    purge_completed: AtomicBool,
    /// Node-wide set that tracks failed disk purges even after this cache is dropped.
    failed_purges: OnceLock<Arc<Mutex<HashSet<Uuid>>>>,
    /// Cancelled permanently on close/drop.
    closed: CancellationToken,
    /// Active purge-scoped cancellation token; swapped on `purge()`.
    epoch_cancel: Mutex<CancellationToken>,
    #[cfg(test)]
    before_commit_writeback: Mutex<Option<TestHook>>,
    #[cfg(test)]
    after_reset_purge: Mutex<Option<TestHook>>,
}

#[cfg(test)]
type TestHook = Box<dyn FnOnce() + Send>;

impl ServiceOfflineCache {
    /// Opens (or initializes) the offline cache in `root` for `account_scope`, removing leftover
    /// `.part`/`.tmp` files. If a purge tombstone is present or persisted state belongs to a
    /// different (or missing) scope, deletes the directory and fails closed if deletion fails.
    pub(crate) fn open_scoped(
        root: PathBuf,
        library_id: Uuid,
        account_scope: String,
        broadcaster: Arc<dyn Broadcaster>,
    ) -> Arc<Self> {
        let mut revoked = false;
        let tombstone_state = fs::symlink_metadata(root.join(PURGE_TOMBSTONE_FILE));
        let state = match tombstone_state {
            Ok(_) => {
                if let Err(error) = Self::purge_dir(&root) {
                    log::warn!(
                        "Could not retry pending purge of offline cache {}: {error}",
                        root.display()
                    );
                    revoked = true;
                }
                OfflineStateFile {
                    account_scope,
                    ..OfflineStateFile::default()
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                cleanup_orphan_temps(&root);
                cleanup_orphan_temps(&root.join("audio"));
                cleanup_orphan_temps(&root.join("covers"));
                match load_state(&root.join("state.json")) {
                    Some(loaded)
                        if !account_scope.is_empty() && loaded.account_scope == account_scope =>
                    {
                        loaded
                    }
                    Some(_) => {
                        if let Err(error) = Self::purge_dir(&root) {
                            log::warn!(
                                "Could not purge offline cache of another account {}: {error}",
                                root.display()
                            );
                            revoked = true;
                        }
                        OfflineStateFile {
                            account_scope,
                            ..OfflineStateFile::default()
                        }
                    }
                    None => {
                        let has_residual_files = match fs::read_dir(&root) {
                            Ok(mut entries) => entries.next().is_some(),
                            Err(error) if error.kind() == ErrorKind::NotFound => false,
                            Err(error) => {
                                log::warn!(
                                    "Could not inspect offline cache {}: {error}",
                                    root.display()
                                );
                                revoked = true;
                                false
                            }
                        };
                        if has_residual_files && let Err(error) = Self::purge_dir(&root) {
                            log::warn!(
                                "Could not purge unverified offline cache {}: {error}",
                                root.display()
                            );
                            revoked = true;
                        }
                        OfflineStateFile {
                            account_scope,
                            ..OfflineStateFile::default()
                        }
                    }
                }
            }
            Err(error) => {
                log::warn!(
                    "Could not inspect purge tombstone for offline cache {}: {error}",
                    root.display()
                );
                revoked = true;
                OfflineStateFile {
                    account_scope,
                    ..OfflineStateFile::default()
                }
            }
        };
        let closed = CancellationToken::new();
        let epoch_cancel = closed.child_token();
        Arc::new(Self {
            root,
            library_id,
            broadcaster,
            change_pending: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(state),
            io_lock: Mutex::new(()),
            rule_lock: AsyncMutex::new(()),
            revision: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            revoked: AtomicBool::new(revoked),
            purge_completed: AtomicBool::new(false),
            failed_purges: OnceLock::new(),
            closed,
            epoch_cancel: Mutex::new(epoch_cancel),
            #[cfg(test)]
            before_commit_writeback: Mutex::new(None),
            #[cfg(test)]
            after_reset_purge: Mutex::new(None),
        })
    }

    /// Returns a permanently closed, revoked empty cache without touching disk.
    pub(crate) fn closed_empty(
        root: PathBuf,
        library_id: Uuid,
        account_scope: String,
        broadcaster: Arc<dyn Broadcaster>,
    ) -> Arc<Self> {
        let closed = CancellationToken::new();
        closed.cancel();
        let epoch_cancel = closed.child_token();
        Arc::new(Self {
            root,
            library_id,
            broadcaster,
            change_pending: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(OfflineStateFile {
                account_scope,
                ..OfflineStateFile::default()
            }),
            io_lock: Mutex::new(()),
            rule_lock: AsyncMutex::new(()),
            revision: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            revoked: AtomicBool::new(true),
            purge_completed: AtomicBool::new(true),
            failed_purges: OnceLock::new(),
            closed,
            epoch_cancel: Mutex::new(epoch_cancel),
            #[cfg(test)]
            before_commit_writeback: Mutex::new(None),
            #[cfg(test)]
            after_reset_purge: Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(crate) fn open(
        root: PathBuf,
        library_id: Uuid,
        broadcaster: Arc<dyn Broadcaster>,
    ) -> Arc<Self> {
        Self::open_scoped(root, library_id, "test-scope".to_owned(), broadcaster)
    }

    pub(crate) fn account_scope(&self) -> String {
        lock(&self.state).account_scope.clone()
    }

    pub(crate) fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    pub(crate) async fn lock_rules(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.rule_lock.lock().await
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub(crate) fn epoch_token(&self) -> CancellationToken {
        lock(&self.epoch_cancel).clone()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.is_cancelled()
    }

    /// Cancels all ongoing work for this cache permanently.
    pub(crate) fn cancel(&self) {
        self.closed.cancel();
        lock(&self.epoch_cancel).cancel();
    }

    /// Returns the absolute audio path if `track_key` is cached and its file exists on disk.
    pub(crate) fn audio_path(&self, track_key: &str) -> Option<PathBuf> {
        if self.is_revoked() {
            return None;
        }
        let rel = lock(&self.state)
            .tracks
            .get(track_key)
            .map(|entry| entry.rel_audio_path.clone())?;
        let full = self.root.join(rel);
        full.is_file().then_some(full)
    }

    /// Returns whether `track_key` currently has a cached audio file on disk.
    pub(crate) fn is_cached(&self, track_key: &str) -> bool {
        self.audio_path(track_key).is_some()
    }

    /// Returns the fixed offline cover path for `track_key`, if cached on disk.
    pub(crate) fn cover_path_for_track(&self, track_key: &str) -> Option<String> {
        if self.is_revoked() {
            return None;
        }
        let rel = lock(&self.state)
            .tracks
            .get(track_key)
            .and_then(|entry| entry.cover_rel_path.clone())?;
        let full = self.root.join(rel);
        full.is_file().then(|| full.to_string_lossy().into_owned())
    }

    /// Returns the fixed offline cover path for `cover_key`, if cached on disk.
    pub(crate) fn cover_path_for_key(&self, cover_key: &str) -> Option<String> {
        if self.is_revoked() {
            return None;
        }
        let full = self
            .root
            .join("covers")
            .join(format!("{}.img", sha256_hex(cover_key)));
        full.is_file().then(|| full.to_string_lossy().into_owned())
    }

    /// Returns cached lyrics for `track_key`, if stored.
    pub(crate) fn lyrics_for_track(&self, track_key: &str) -> Option<Vec<LyricContentLine>> {
        if self.is_revoked() {
            return None;
        }
        lock(&self.state)
            .tracks
            .get(track_key)
            .and_then(|entry| entry.lyrics.clone())
    }

    /// Returns cached track summary for `track_key` from either downloaded entries or the
    /// catalogue snapshot.
    pub(crate) fn summary_for_track(&self, track_key: &str) -> Option<PlayingItemMetadataSummary> {
        if self.is_revoked() {
            return None;
        }
        let guard = lock(&self.state);
        if let Some(entry) = guard.tracks.get(track_key) {
            return Some(
                entry
                    .summary
                    .to_playing_item_summary(self.library_id, track_key),
            );
        }
        guard.catalog.tracks.get(track_key).map(|t| {
            t.summary
                .to_playing_item_summary(self.library_id, track_key)
        })
    }

    /// Returns a clone of the current offline rules.
    #[cfg(test)]
    pub(crate) fn rules(&self) -> Vec<OfflineDownloadRule> {
        if self.is_revoked() {
            return Vec::new();
        }
        lock(&self.state).rules.clone()
    }

    /// Returns a clone of the offline catalogue snapshot.
    pub(crate) fn catalog_snapshot(&self) -> OfflineCatalogSnapshot {
        if self.is_revoked() {
            return OfflineCatalogSnapshot::default();
        }
        lock(&self.state).catalog.clone()
    }

    /// Updates the offline catalogue snapshot via `f` and persists `state.json`.
    #[cfg(test)]
    pub(crate) fn update_catalog<F>(&self, f: F) -> Result<()>
    where
        F: FnOnce(&mut OfflineCatalogSnapshot),
    {
        self.update_catalog_for_gen(None, f)
    }

    /// Updates the offline catalogue snapshot only if the cache generation matches `expected_gen`.
    pub(crate) fn update_catalog_for_gen<F>(&self, expected_gen: Option<u64>, f: F) -> Result<()>
    where
        F: FnOnce(&mut OfflineCatalogSnapshot),
    {
        let _io = lock(&self.io_lock);
        let (start_gen, mut candidate) = {
            let state = lock(&self.state);
            if self.closed.is_cancelled() || self.is_revoked() {
                return Ok(());
            }
            let current_gen = self.generation.load(Ordering::Acquire);
            if let Some(expected) = expected_gen
                && current_gen != expected
            {
                bail!("offline cache generation changed during catalog update");
            }
            (current_gen, state.clone())
        };
        f(&mut candidate.catalog);
        save_state_atomically(&self.root, &candidate)?;
        {
            let mut state = lock(&self.state);
            if self.closed.is_cancelled()
                || self.is_revoked()
                || self.generation.load(Ordering::Acquire) != start_gen
            {
                bail!("offline cache generation changed during catalog update");
            }
            *state = candidate;
        }
        Ok(())
    }

    /// Updates the offline catalogue snapshot on a blocking thread so async callers never block
    /// Tokio workers on serialization or filesystem writes.
    pub(crate) async fn update_catalog_for_gen_async<F>(
        self: &Arc<Self>,
        expected_gen: Option<u64>,
        f: F,
    ) -> Result<()>
    where
        F: FnOnce(&mut OfflineCatalogSnapshot) + Send + 'static,
    {
        let cache = Arc::clone(self);
        tokio::task::spawn_blocking(move || cache.update_catalog_for_gen(expected_gen, f))
            .await
            .context("offline catalog update task failed")?
    }

    /// Returns whether `track_key` is selected by at least one enabled rule.
    pub(crate) fn is_track_selected(&self, track_key: &str) -> bool {
        if self.is_revoked() {
            return false;
        }
        lock(&self.state)
            .rules
            .iter()
            .any(|rule| rule.enabled && rule.track_keys.iter().any(|k| k == track_key))
    }

    /// Returns deduplicated track keys selected by enabled rules that are not yet cached on disk,
    /// performing filesystem checks on a blocking thread so async callers never stall Tokio workers.
    pub(crate) async fn pending_tracks_async(self: &Arc<Self>) -> Vec<String> {
        if self.is_revoked() || self.is_closed() {
            return Vec::new();
        }
        let candidates: Vec<(String, Option<String>)> = {
            let guard = lock(&self.state);
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for rule in &guard.rules {
                if !rule.enabled {
                    continue;
                }
                for key in &rule.track_keys {
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let rel = guard
                        .tracks
                        .get(key)
                        .map(|entry| entry.rel_audio_path.clone());
                    out.push((key.clone(), rel));
                }
            }
            out
        };
        if candidates.is_empty() {
            return Vec::new();
        }
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            candidates
                .into_iter()
                .filter_map(|(key, rel)| {
                    let cached = rel.is_some_and(|rel| root.join(rel).is_file());
                    (!cached).then_some(key)
                })
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    fn has_other_pending_candidates(
        &self,
        in_flight: &Mutex<HashSet<String>>,
        retry_state: &Mutex<HashMap<String, (u32, tokio_time::Instant)>>,
    ) -> bool {
        if self.is_revoked() || self.is_closed() {
            return false;
        }
        let now = tokio_time::Instant::now();
        let in_flight = lock(in_flight);
        let retries = lock(retry_state);
        let state = lock(&self.state);
        for rule in &state.rules {
            if !rule.enabled {
                continue;
            }
            for key in &rule.track_keys {
                if in_flight.contains(key) {
                    continue;
                }
                if let Some((_, retry_at)) = retries.get(key)
                    && *retry_at > now
                {
                    continue;
                }
                if !state.tracks.contains_key(key) {
                    return true;
                }
            }
        }
        false
    }

    /// Creates or updates a download rule matching `(queries, mix_id)`.
    /// Persists `state.json` first so failures never leave in-memory state ahead of disk.
    #[cfg(test)]
    pub(crate) fn set_rule(
        &self,
        queries: Vec<(String, String)>,
        mix_id: Option<i32>,
        enabled: bool,
        track_keys: Vec<String>,
        delete_unselected_files: bool,
        protected_tracks: &HashSet<String>,
    ) -> Result<String> {
        self.set_rule_for_gen(
            None,
            queries,
            mix_id,
            enabled,
            track_keys,
            delete_unselected_files,
            protected_tracks,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_rule_for_gen(
        &self,
        expected_gen: Option<u64>,
        queries: Vec<(String, String)>,
        mix_id: Option<i32>,
        enabled: bool,
        track_keys: Vec<String>,
        delete_unselected_files: bool,
        protected_tracks: &HashSet<String>,
    ) -> Result<String> {
        let _io = lock(&self.io_lock);
        let (start_gen, mut candidate) = {
            let state = lock(&self.state);
            if self.closed.is_cancelled() || self.is_revoked() {
                bail!("offline cache is closed or revoked");
            }
            let current_gen = self.generation.load(Ordering::Acquire);
            if let Some(expected) = expected_gen
                && current_gen != expected
            {
                bail!("offline cache generation changed during rule update");
            }
            (current_gen, state.clone())
        };
        let mut deduped = Vec::with_capacity(track_keys.len());
        let mut seen = HashSet::with_capacity(track_keys.len());
        for key in track_keys {
            if !key.is_empty() && seen.insert(key.clone()) {
                deduped.push(key);
            }
        }
        let now = now_unix_secs();
        let rule_id = if let Some(existing) = candidate
            .rules
            .iter_mut()
            .find(|r| r.queries == queries && r.mix_id == mix_id)
        {
            existing.enabled = enabled;
            if enabled || !deduped.is_empty() {
                existing.track_keys = deduped;
            }
            existing.resolved_at = now;
            existing.rule_id.clone()
        } else {
            let rule_id = Uuid::new_v4().to_string();
            candidate.rules.push(OfflineDownloadRule {
                rule_id: rule_id.clone(),
                queries,
                mix_id,
                enabled,
                track_keys: deduped,
                resolved_at: now,
            });
            rule_id
        };
        let to_remove = if !enabled && delete_unselected_files {
            self.collect_unselected_removals(&mut candidate, protected_tracks)
        } else {
            Vec::new()
        };
        save_state_atomically(&self.root, &candidate)?;
        let referenced_covers = referenced_cover_paths(&candidate);
        {
            let mut state = lock(&self.state);
            if self.closed.is_cancelled()
                || self.is_revoked()
                || self.generation.load(Ordering::Acquire) != start_gen
            {
                bail!("offline cache generation changed during rule update");
            }
            *state = candidate;
            self.revision.fetch_add(1, Ordering::Release);
        }
        let removed_any = self.delete_unselected_files_with_covers(&referenced_covers, to_remove);
        if removed_any {
            self.notify_changed();
        }
        Ok(rule_id)
    }

    /// Creates or updates a download rule on a blocking thread.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn set_rule_for_gen_async(
        self: &Arc<Self>,
        expected_gen: Option<u64>,
        queries: Vec<(String, String)>,
        mix_id: Option<i32>,
        enabled: bool,
        track_keys: Vec<String>,
        delete_unselected_files: bool,
        protected_tracks: HashSet<String>,
    ) -> Result<String> {
        let cache = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            cache.set_rule_for_gen(
                expected_gen,
                queries,
                mix_id,
                enabled,
                track_keys,
                delete_unselected_files,
                &protected_tracks,
            )
        })
        .await
        .context("offline rule update task failed")?
    }

    /// Removes the rule identified by `rule_id`.
    /// Persists `state.json` first before removing unselected audio and cover files.
    pub(crate) fn remove_rule(
        &self,
        rule_id: &str,
        delete_unselected_files: bool,
        protected_tracks: &HashSet<String>,
    ) -> Result<()> {
        let _io = lock(&self.io_lock);
        let (start_gen, mut candidate) = {
            let state = lock(&self.state);
            if self.closed.is_cancelled() || self.is_revoked() {
                bail!("offline cache is closed or revoked");
            }
            (self.generation.load(Ordering::Acquire), state.clone())
        };
        candidate.rules.retain(|r| r.rule_id != rule_id);
        let to_remove = if delete_unselected_files {
            self.collect_unselected_removals(&mut candidate, protected_tracks)
        } else {
            Vec::new()
        };
        save_state_atomically(&self.root, &candidate)?;
        let referenced_covers = referenced_cover_paths(&candidate);
        {
            let mut state = lock(&self.state);
            if self.closed.is_cancelled()
                || self.is_revoked()
                || self.generation.load(Ordering::Acquire) != start_gen
            {
                bail!("offline cache generation changed during rule removal");
            }
            *state = candidate;
            self.revision.fetch_add(1, Ordering::Release);
        }
        let removed_any = self.delete_unselected_files_with_covers(&referenced_covers, to_remove);
        if removed_any {
            self.notify_changed();
        }
        Ok(())
    }

    /// Removes a download rule on a blocking thread.
    pub(crate) async fn remove_rule_async(
        self: &Arc<Self>,
        rule_id: String,
        delete_unselected_files: bool,
        protected_tracks: HashSet<String>,
    ) -> Result<()> {
        let cache = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            cache.remove_rule(&rule_id, delete_unselected_files, &protected_tracks)
        })
        .await
        .context("offline rule removal task failed")?
    }

    fn collect_unselected_removals(
        &self,
        state: &mut OfflineStateFile,
        protected_tracks: &HashSet<String>,
    ) -> Vec<String> {
        let selected: HashSet<String> = state
            .rules
            .iter()
            .filter(|rule| rule.enabled)
            .flat_map(|rule| rule.track_keys.iter().cloned())
            .collect();
        let keys: Vec<String> = state
            .tracks
            .keys()
            .filter(|key| !selected.contains(*key) && !protected_tracks.contains(*key))
            .cloned()
            .collect();
        let mut rel_paths = Vec::new();
        for key in keys {
            if let Some(entry) = state.tracks.remove(&key) {
                rel_paths.push(entry.rel_audio_path);
            }
        }
        rel_paths
    }

    #[cfg(test)]
    fn delete_unselected_files(&self, state: &OfflineStateFile, rel_paths: Vec<String>) -> bool {
        let referenced_covers = referenced_cover_paths(state);
        self.delete_unselected_files_with_covers(&referenced_covers, rel_paths)
    }

    fn delete_unselected_files_with_covers(
        &self,
        referenced_covers: &HashSet<String>,
        rel_paths: Vec<String>,
    ) -> bool {
        let mut removed_any = false;
        for rel in rel_paths {
            let path = self.root.join(rel);
            match fs::remove_file(&path) {
                Ok(()) => {
                    removed_any = true;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    log::warn!(
                        "Could not remove unselected offline audio {}: {error}",
                        path.display()
                    );
                }
            }
        }
        let covers_dir = self.root.join("covers");
        match fs::read_dir(&covers_dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let file_name = entry.file_name().to_string_lossy().into_owned();
                    if !file_name.ends_with(".img") {
                        continue;
                    }
                    let rel = format!("covers/{file_name}");
                    if !referenced_covers.contains(&rel) {
                        match fs::remove_file(entry.path()) {
                            Ok(()) => {
                                removed_any = true;
                            }
                            Err(error) if error.kind() == ErrorKind::NotFound => {}
                            Err(error) => {
                                log::warn!(
                                    "Could not remove unselected offline cover {}: {error}",
                                    entry.path().display()
                                );
                            }
                        }
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                log::warn!(
                    "Could not inspect offline covers directory {}: {error}",
                    covers_dir.display()
                );
            }
        }
        removed_any
    }

    /// Removes an offline cache directory when authorization is revoked before a binding opens.
    ///
    /// Writes and fsyncs `.purge-pending` before deleting any other file so a crash or failed
    /// delete always leaves a tombstone on disk. Unlocked entries (including `state.json`) are
    /// removed best-effort without stopping on the first error, and the tombstone is removed only
    /// once every other entry is gone.
    pub(crate) fn purge_dir(root: &Path) -> Result<()> {
        match fs::symlink_metadata(root) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        let mut first_error: Option<io::Error> = write_purge_tombstone_only(root);
        if let Err(error) = fs::remove_file(root.join("state.json"))
            && error.kind() != ErrorKind::NotFound
            && first_error.is_none()
        {
            first_error = Some(error);
        }
        remove_unlocked_entries(root, true, &mut first_error);
        if let Some(error) = first_error {
            return Err(error.into());
        }
        let tombstone = root.join(PURGE_TOMBSTONE_FILE);
        if let Err(error) = fs::remove_file(&tombstone)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(error.into());
        }
        match fs::remove_dir(root) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => {
                let _ = write_purge_tombstone_only(root);
                Err(error.into())
            }
        }
    }

    /// Attaches the node-wide set that tracks failed offline cache disk purges.
    pub(crate) fn set_failed_purges(&self, failed_purges: Arc<Mutex<HashSet<Uuid>>>) {
        let _ = self.failed_purges.set(failed_purges);
    }

    fn record_purge_result(&self, succeeded: bool) {
        if let Some(failed_purges) = self.failed_purges.get() {
            let mut set = lock(failed_purges);
            if succeeded {
                set.remove(&self.library_id);
            } else {
                set.insert(self.library_id);
            }
        }
    }

    /// Marks this cache revoked immediately (fail-closed) without touching disk.
    /// Returns `true` only on the first transition from active to revoked.
    pub(crate) fn mark_revoked_only(&self) -> bool {
        let _state = lock(&self.state);
        !self.revoked.swap(true, Ordering::AcqRel)
    }

    /// Marks the cache revoked (fail-closed) and purges state and files on disk.
    /// Returns `Ok(true)` only on the first transition from active to revoked so callers
    /// do not trigger repeated `LibraryContentChanged` storms on subsequent auth failures.
    /// If the cache is already closed, clears only in-memory state so a late auth rejection on
    /// a superseded handle cannot delete a replacement cache's directory.
    pub(crate) fn revoke_and_purge(&self) -> Result<bool> {
        let (was_revoked, purge_result) = {
            let _io = lock(&self.io_lock);
            let (was_revoked, closed, expected_gen) = {
                let mut state = lock(&self.state);
                let was_revoked = self.revoked.swap(true, Ordering::AcqRel);
                if was_revoked && self.purge_completed.load(Ordering::Acquire) {
                    return Ok(false);
                }
                self.purge_completed.store(false, Ordering::Release);
                let expected_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
                {
                    let mut token = lock(&self.epoch_cancel);
                    token.cancel();
                    *token = self.closed.child_token();
                }
                let account_scope = state.account_scope.clone();
                *state = OfflineStateFile {
                    account_scope,
                    ..OfflineStateFile::default()
                };
                self.revision.fetch_add(1, Ordering::Release);
                let closed = self.closed.is_cancelled();
                if !closed {
                    self.record_purge_result(false);
                }
                (was_revoked, closed, expected_gen)
            };
            if closed {
                return Ok(false);
            }
            let purge_result = Self::purge_dir(&self.root);
            let succeeded = purge_result.is_ok();
            {
                let _state = lock(&self.state);
                if self.generation.load(Ordering::Acquire) == expected_gen
                    && self.is_revoked()
                    && !self.closed.is_cancelled()
                {
                    self.purge_completed.store(succeeded, Ordering::Release);
                    self.record_purge_result(succeeded);
                }
            }
            (was_revoked, purge_result)
        };
        if !was_revoked {
            self.notify_changed();
        }
        purge_result.map(|()| !was_revoked)
    }

    /// Marks the cache revoked immediately using only in-memory locks and dispatches disk purge
    /// onto Tokio's blocking pool (falling back to synchronous purge outside a Tokio runtime).
    /// Returns `true` only on the first transition from active to revoked so the caller can
    /// broadcast `LibraryContentChanged` after releasing its own locks.
    pub(crate) fn revoke_in_memory_and_spawn_purge(self: &Arc<Self>) -> bool {
        let (was_revoked, closed, expected_gen) = {
            let mut state = lock(&self.state);
            let was_revoked = self.revoked.swap(true, Ordering::AcqRel);
            let closed = self.closed.is_cancelled();
            if was_revoked && self.purge_completed.load(Ordering::Acquire) {
                return false;
            }
            self.purge_completed.store(false, Ordering::Release);
            let expected_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
            {
                let mut token = lock(&self.epoch_cancel);
                token.cancel();
                *token = self.closed.child_token();
            }
            let account_scope = state.account_scope.clone();
            *state = OfflineStateFile {
                account_scope,
                ..OfflineStateFile::default()
            };
            self.revision.fetch_add(1, Ordering::Release);
            if !closed {
                self.record_purge_result(false);
            }
            (was_revoked, closed, expected_gen)
        };
        if closed {
            return false;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let cache = Arc::clone(self);
            handle.spawn_blocking(move || cache.purge_disk_for_gen(expected_gen));
        } else {
            self.purge_disk_for_gen(expected_gen);
        }
        !was_revoked
    }

    fn purge_disk_for_gen(&self, expected_gen: u64) {
        let _io = lock(&self.io_lock);
        {
            let _state = lock(&self.state);
            if self.generation.load(Ordering::Acquire) != expected_gen
                || !self.is_revoked()
                || self.closed.is_cancelled()
            {
                return;
            }
        }
        let purge_result = Self::purge_dir(&self.root);
        let succeeded = purge_result.is_ok();
        if let Err(error) = purge_result {
            log::warn!(
                "Could not purge offline cache {}: {error}",
                self.root.display()
            );
        }
        let _state = lock(&self.state);
        if self.generation.load(Ordering::Acquire) == expected_gen
            && self.is_revoked()
            && !self.closed.is_cancelled()
        {
            self.purge_completed.store(succeeded, Ordering::Release);
            self.record_purge_result(succeeded);
        }
    }

    /// Marks the cache revoked and purges disk state on a blocking thread.
    pub(crate) async fn revoke_and_purge_async(self: &Arc<Self>) -> Result<bool> {
        let cache = Arc::clone(self);
        tokio::task::spawn_blocking(move || cache.revoke_and_purge())
            .await
            .context("offline revoke and purge task failed")?
    }

    /// Performs the in-memory half of an account-scope reset without acquiring `io_lock` or
    /// touching disk. Call [`Self::finish_reset_account_scope_async`] outside caller locks to
    /// purge disk state and re-enable the cache for `expected_gen`.
    pub(crate) fn begin_reset_account_scope_in_memory(&self, new_scope: String) -> u64 {
        let mut state = lock(&self.state);
        self.revoked.store(true, Ordering::Release);
        self.purge_completed.store(false, Ordering::Release);
        let expected_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut token = lock(&self.epoch_cancel);
            token.cancel();
            *token = self.closed.child_token();
        }
        *state = OfflineStateFile {
            account_scope: new_scope,
            ..OfflineStateFile::default()
        };
        self.revision.fetch_add(1, Ordering::Release);
        if !self.closed.is_cancelled() {
            self.record_purge_result(false);
        }
        expected_gen
    }

    /// Completes the disk purge started by [`Self::begin_reset_account_scope_in_memory`] on a
    /// blocking thread, clearing `revoked` only if purge succeeds and `expected_gen` is still
    /// current and unclosed.
    pub(crate) async fn finish_reset_account_scope_async(
        self: &Arc<Self>,
        expected_gen: u64,
        new_scope: String,
    ) -> Result<()> {
        let cache = Arc::clone(self);
        let result = tokio::task::spawn_blocking(move || -> Result<()> {
            let _io = lock(&cache.io_lock);
            {
                let _state = lock(&cache.state);
                if cache.closed.is_cancelled()
                    || cache.generation.load(Ordering::Acquire) != expected_gen
                {
                    bail!("offline account scope reset superseded");
                }
            }
            let purge_result = Self::purge_dir(&cache.root);
            #[cfg(test)]
            if let Some(hook) = lock(&cache.after_reset_purge).take() {
                hook();
            }
            {
                let mut state = lock(&cache.state);
                if cache.closed.is_cancelled()
                    || cache.generation.load(Ordering::Acquire) != expected_gen
                {
                    bail!("offline account scope reset superseded");
                }
                let succeeded = purge_result.is_ok();
                if succeeded {
                    *state = OfflineStateFile {
                        account_scope: new_scope,
                        ..OfflineStateFile::default()
                    };
                    cache.purge_completed.store(false, Ordering::Release);
                    cache.revoked.store(false, Ordering::Release);
                    cache.revision.fetch_add(1, Ordering::Release);
                }
                cache.record_purge_result(succeeded);
            }
            purge_result
        })
        .await
        .context("offline account scope reset task failed")?;
        self.notify_changed();
        result
    }

    /// Purges the old account's cache and switches to `new_scope`. Keeps `revoked = true`
    /// if deleting the old directory fails so old files are never exposed.
    #[cfg(test)]
    pub(crate) fn reset_account_scope(&self, new_scope: String) -> Result<()> {
        let purge_result = {
            let _io = lock(&self.io_lock);
            let expected_gen = self.begin_reset_account_scope_in_memory(new_scope.clone());
            let purge_result = Self::purge_dir(&self.root);
            {
                let mut state = lock(&self.state);
                if !self.closed.is_cancelled()
                    && self.generation.load(Ordering::Acquire) == expected_gen
                {
                    let succeeded = purge_result.is_ok();
                    if succeeded {
                        *state = OfflineStateFile {
                            account_scope: new_scope,
                            ..OfflineStateFile::default()
                        };
                        self.purge_completed.store(false, Ordering::Release);
                        self.revoked.store(false, Ordering::Release);
                        self.revision.fetch_add(1, Ordering::Release);
                    }
                    self.record_purge_result(succeeded);
                }
            }
            purge_result
        };
        self.notify_changed();
        purge_result
    }

    /// Cancels in-flight downloads for the current epoch, clears state, and deletes `offline/`.
    #[cfg(test)]
    pub(crate) fn purge(&self) -> Result<()> {
        self.purge_inner(true)
    }

    #[cfg(test)]
    fn purge_inner(&self, notify: bool) -> Result<()> {
        let purge_result = {
            let _io = lock(&self.io_lock);
            self.generation.fetch_add(1, Ordering::AcqRel);
            {
                let mut token = lock(&self.epoch_cancel);
                token.cancel();
                *token = self.closed.child_token();
            }
            let account_scope = lock(&self.state).account_scope.clone();
            *lock(&self.state) = OfflineStateFile {
                account_scope,
                ..OfflineStateFile::default()
            };
            self.revision.fetch_add(1, Ordering::Release);
            let purge_result = Self::purge_dir(&self.root);
            let succeeded = purge_result.is_ok();
            self.purge_completed.store(succeeded, Ordering::Release);
            self.record_purge_result(succeeded);
            purge_result
        };
        if notify {
            self.notify_changed();
        }
        purge_result
    }

    /// Streams `response` into `audio/<sha256(track_key)>.<ext>.part`, validates `Content-Length`
    /// when present, and atomically commits the file and entry if not cancelled and still selected.
    pub(crate) async fn commit_streamed_track(
        self: &Arc<Self>,
        track_key: &str,
        response: reqwest::Response,
        payload: StreamedTrackPayload,
        generation: u64,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        let StreamedTrackPayload {
            summary,
            preferred_ext,
            cover_key,
            cover_bytes,
            lyrics,
        } = payload;
        let status = response.status();
        if status != StatusCode::OK {
            bail!("offline download requires HTTP 200 OK, got {status}");
        }
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let expected_len = response.content_length();
        let ext = choose_audio_extension(preferred_ext.as_deref(), content_type.as_deref());
        let hash = sha256_hex(track_key);
        let rel_audio_path = format!("audio/{hash}.{ext}");
        let audio_dir = self.root.join("audio");
        let part_suffix = Uuid::new_v4().simple().to_string();
        let part_path = audio_dir.join(format!("{hash}-{}.{ext}.part", &part_suffix[..8]));
        let final_path = audio_dir.join(format!("{hash}.{ext}"));

        // Create private directories and the `.part` file on a blocking thread after checking
        // cancellation, generation, rule selection, and whether the track is already cached.
        let part_file = {
            let cache = Arc::clone(self);
            let track_key = track_key.to_owned();
            let cancel = cancel.clone();
            let audio_dir = audio_dir.clone();
            let part_path = part_path.clone();
            tokio::task::spawn_blocking(move || -> Result<Option<fs::File>> {
                let _io = lock(&cache.io_lock);
                if cache.closed.is_cancelled()
                    || cache.is_revoked()
                    || cancel.is_cancelled()
                    || cache.generation.load(Ordering::Acquire) != generation
                    || !cache.is_track_selected(&track_key)
                {
                    return Ok(None);
                }
                if cache.is_cached(&track_key) {
                    return Ok(None);
                }
                if let Some(parent) = cache.root.parent()
                    && !parent.exists()
                {
                    return Ok(None);
                }
                create_private_dir(&cache.root)?;
                create_private_dir(&audio_dir)?;
                Ok(Some(create_private_file(&part_path)?))
            })
            .await
            .context("offline part file creation task failed")??
        };
        let Some(part_file) = part_file else {
            return Ok(false);
        };
        let mut part_guard = PartFileGuard::new(part_path.clone());
        let mut writer =
            BufWriter::with_capacity(STREAM_BUF_CAPACITY, tokio_fs::File::from_std(part_file));
        let mut stream = response.bytes_stream();
        let mut written: u64 = 0;

        while let Some(chunk) = stream.next().await {
            if self.closed.is_cancelled()
                || self.is_revoked()
                || cancel.is_cancelled()
                || self.generation.load(Ordering::Acquire) != generation
            {
                bail!("offline download cancelled");
            }
            let chunk = chunk.context("failed reading audio stream chunk")?;
            writer
                .write_all(&chunk)
                .await
                .context("failed writing audio chunk")?;
            written = written.saturating_add(chunk.len() as u64);
        }
        writer.flush().await.context("failed flushing audio file")?;
        let inner = writer.into_inner();
        inner
            .sync_all()
            .await
            .context("failed syncing audio file")?;
        if written == 0 {
            bail!("downloaded audio stream was empty");
        }
        if let Some(expected) = expected_len
            && written != expected
        {
            bail!("downloaded audio size mismatch: expected {expected} bytes, got {written} bytes");
        }

        // Re-check cancellation, generation, and rule selection under the I/O lock on a blocking
        // thread right before committing the cover, renamed audio file, and state.json together.
        part_guard.disarm();
        let committed = {
            let cache = Arc::clone(self);
            let track_key = track_key.to_owned();
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || -> Result<bool> {
                cache.commit_audio_unlocked(
                    &track_key,
                    part_path,
                    final_path,
                    rel_audio_path,
                    ext,
                    hash,
                    written,
                    summary,
                    cover_key,
                    cover_bytes,
                    lyrics,
                    generation,
                    &cancel,
                    true,
                )
            })
            .await
            .context("offline audio commit task failed")??
        };
        if committed {
            self.notify_changed();
        }
        Ok(committed)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_audio_unlocked(
        &self,
        track_key: &str,
        part_path: PathBuf,
        final_path: PathBuf,
        rel_audio_path: String,
        ext: String,
        hash: String,
        written: u64,
        summary: OfflineTrackSummary,
        cover_key: Option<String>,
        cover_bytes: Option<Vec<u8>>,
        lyrics: Option<Vec<LyricContentLine>>,
        generation: u64,
        cancel: &CancellationToken,
        skip_if_cached: bool,
    ) -> Result<bool> {
        let mut part_guard = PartFileGuard::new(part_path.clone());
        let _io = lock(&self.io_lock);
        if self.closed.is_cancelled()
            || self.is_revoked()
            || cancel.is_cancelled()
            || self.generation.load(Ordering::Acquire) != generation
            || !self.is_track_selected(track_key)
        {
            return Ok(false);
        }
        if skip_if_cached && self.is_cached(track_key) {
            return Ok(false);
        }
        let cover_rel_path = match (&cover_key, cover_bytes) {
            (Some(key), Some(bytes)) if !bytes.is_empty() && bytes.len() <= MAX_COVER_BYTES => {
                match self.write_offline_cover_unlocked(key, &bytes) {
                    Ok(path) => path,
                    Err(error) => {
                        log::warn!("Could not write offline cover for key {key}: {error:#}");
                        None
                    }
                }
            }
            (Some(key), _) => {
                let rel = format!("covers/{}.img", sha256_hex(key));
                self.root.join(&rel).is_file().then_some(rel)
            }
            (None, _) => None,
        };
        let (final_path, rel_audio_path) = match rename_replacing(&part_path, &final_path) {
            Ok(()) => (final_path, rel_audio_path),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::AlreadyExists
                ) && final_path.is_file() =>
            {
                let short = Uuid::new_v4().simple().to_string();
                let alt_name = format!("{hash}-{}.{ext}", &short[..8]);
                let alt_rel = format!("audio/{alt_name}");
                let alt_path = self.root.join("audio").join(alt_name);
                fs::rename(&part_path, &alt_path)
                    .context("failed committing offline audio file to fallback path")?;
                (alt_path, alt_rel)
            }
            Err(error) => {
                return Err(error).context("failed committing offline audio file");
            }
        };
        part_guard.disarm();
        let (overwrites_committed, candidate) = {
            let state = lock(&self.state);
            let overwrites = state
                .tracks
                .values()
                .any(|entry| entry.rel_audio_path == rel_audio_path);
            let valid = !self.closed.is_cancelled()
                && !self.is_revoked()
                && !cancel.is_cancelled()
                && self.generation.load(Ordering::Acquire) == generation;
            (overwrites, valid.then(|| state.clone()))
        };
        let mut final_guard =
            (!overwrites_committed).then(|| PartFileGuard::new(final_path.clone()));
        let Some(mut candidate) = candidate else {
            return Ok(false);
        };
        let prev_rel_audio_path = candidate
            .tracks
            .get(track_key)
            .map(|entry| entry.rel_audio_path.clone());
        let existing_peer_id = candidate
            .catalog
            .tracks
            .get(track_key)
            .and_then(|t| t.peer_id);
        candidate.catalog.upsert_track(OfflineCatalogTrack {
            track_key: track_key.to_owned(),
            peer_id: existing_peer_id,
            summary: summary.clone(),
            cover_key: cover_key.clone(),
        });
        candidate.tracks.insert(
            track_key.to_owned(),
            OfflineTrackEntry {
                track_key: track_key.to_owned(),
                rel_audio_path: rel_audio_path.clone(),
                ext,
                size_bytes: written,
                summary,
                cover_key,
                cover_rel_path,
                lyrics,
                cached_at: now_unix_secs(),
            },
        );
        save_state_atomically(&self.root, &candidate)?;
        #[cfg(test)]
        if let Some(hook) = lock(&self.before_commit_writeback).take() {
            hook();
        }
        let referenced_other_prev = prev_rel_audio_path.as_ref().is_some_and(|prev_rel| {
            candidate
                .tracks
                .values()
                .any(|entry| entry.rel_audio_path == *prev_rel)
        });
        {
            let mut state = lock(&self.state);
            if self.closed.is_cancelled()
                || self.is_revoked()
                || cancel.is_cancelled()
                || self.generation.load(Ordering::Acquire) != generation
            {
                return Ok(false);
            }
            if let Some(guard) = final_guard.as_mut() {
                guard.disarm();
            }
            *state = candidate;
        }
        if let Some(prev_rel) = prev_rel_audio_path
            && prev_rel != rel_audio_path
            && !referenced_other_prev
        {
            let prev_path = self.root.join(&prev_rel);
            if let Err(error) = fs::remove_file(&prev_path)
                && error.kind() != ErrorKind::NotFound
            {
                log::warn!(
                    "Could not remove replaced offline audio {}: {error}",
                    prev_path.display()
                );
            }
        }
        Ok(true)
    }

    fn write_offline_cover_unlocked(
        &self,
        cover_key: &str,
        bytes: &[u8],
    ) -> Result<Option<String>> {
        if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
            return Ok(None);
        }
        let hash = sha256_hex(cover_key);
        let covers_dir = self.root.join("covers");
        let part_path = covers_dir.join(format!("{hash}.img.part"));
        let final_path = covers_dir.join(format!("{hash}.img"));
        let rel = format!("covers/{hash}.img");

        create_private_dir(&self.root)?;
        create_private_dir(&covers_dir)?;
        let written = (|| -> io::Result<()> {
            let mut file = create_private_file(&part_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            match rename_replacing(&part_path, &final_path) {
                Ok(()) => Ok(()),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::AlreadyExists | ErrorKind::PermissionDenied
                    ) && final_path.is_file() =>
                {
                    let _ = fs::remove_file(&part_path);
                    Ok(())
                }
                Err(error) => Err(error),
            }
        })();
        if let Err(error) = written {
            let _ = fs::remove_file(&part_path);
            return Err(error.into());
        }
        Ok(Some(rel))
    }

    /// Coalesced broadcast of `LibraryContentChanged`.
    pub(crate) fn notify_changed(&self) {
        if self
            .change_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let pending = Arc::clone(&self.change_pending);
        let broadcaster = Arc::clone(&self.broadcaster);
        if tokio::runtime::Handle::try_current().is_err() {
            pending.store(false, Ordering::Release);
            broadcaster.broadcast(&LibraryContentChanged {
                path: String::new(),
            });
            return;
        }
        tokio::spawn(async move {
            tokio_time::sleep(CHANGE_COALESCE_WINDOW).await;
            pending.store(false, Ordering::Release);
            broadcaster.broadcast(&LibraryContentChanged {
                path: String::new(),
            });
        });
    }
}

/// Metadata and optional sidecar payloads committed alongside a streamed audio file.
pub(crate) struct StreamedTrackPayload {
    pub(crate) summary: OfflineTrackSummary,
    pub(crate) preferred_ext: Option<String>,
    pub(crate) cover_key: Option<String>,
    pub(crate) cover_bytes: Option<Vec<u8>>,
    pub(crate) lyrics: Option<Vec<LyricContentLine>>,
}

/// Metadata supplied by a service binding before fetching sidecars and opening the audio stream.
pub(crate) struct OfflineTrackMeta {
    pub(crate) summary: OfflineTrackSummary,
    pub(crate) preferred_ext: Option<String>,
    pub(crate) cover_key: Option<String>,
    /// Raw artist field for lyrics lookups when display placeholders were applied to `summary`.
    pub(crate) raw_artist: Option<String>,
    /// Raw title field for lyrics lookups when display placeholders were applied to `summary`.
    pub(crate) raw_title: Option<String>,
}

/// Service-specific adapter invoked by [`ServiceOfflineWorker`].
pub(crate) trait OfflineDownloadSource: Send + Sync + 'static {
    /// Fetches metadata without opening the audio stream.
    fn prepare_track<'a>(&'a self, track_key: &'a str) -> BoxFuture<'a, Result<OfflineTrackMeta>>;

    /// Opens the HTTP audio stream for `track_key` after sidecars have been fetched.
    fn open_stream<'a>(&'a self, track_key: &'a str) -> BoxFuture<'a, Result<reqwest::Response>>;

    fn fetch_cover<'a>(&'a self, _cover_key: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn fetch_lyrics<'a>(
        &'a self,
        _track_key: &'a str,
        _meta: &'a OfflineTrackMeta,
    ) -> BoxFuture<'a, Result<Option<Vec<LyricContentLine>>>> {
        Box::pin(async { Ok(None) })
    }

    fn is_unreachable_error(&self, _error: &anyhow::Error) -> bool {
        false
    }

    fn is_online(&self) -> bool {
        true
    }
}

/// Default exponential retry backoff schedule for failed per-track offline downloads.
const DEFAULT_RETRY_BACKOFF: [Duration; 5] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(300),
];

/// Deletes an uncommitted `.part` file on drop (including future cancellation).
struct PartFileGuard {
    path: Option<PathBuf>,
}

impl PartFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Ensures an in-flight track key is always released even on cancel, purge, or abort.
struct InFlightGuard {
    set: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        lock(&self.set).remove(&self.key);
    }
}

/// Revision-driven background download worker capped at 2 concurrent streaming downloads.
pub(crate) struct ServiceOfflineWorker {
    cache: Arc<ServiceOfflineCache>,
    wake: Arc<Notify>,
    cancel: CancellationToken,
    source: Mutex<Option<Arc<dyn OfflineDownloadSource>>>,
    task: AsyncMutex<Option<JoinHandle<()>>>,
    active_downloads: Arc<Semaphore>,
    retry_backoff: Vec<Duration>,
}

impl ServiceOfflineWorker {
    #[cfg(test)]
    pub(crate) fn source_is_none(&self) -> bool {
        lock(&self.source).is_none()
    }

    pub(crate) fn new(cache: Arc<ServiceOfflineCache>) -> Arc<Self> {
        Self::with_retry_backoff(cache, DEFAULT_RETRY_BACKOFF.to_vec())
    }

    pub(crate) fn with_retry_backoff(
        cache: Arc<ServiceOfflineCache>,
        retry_backoff: Vec<Duration>,
    ) -> Arc<Self> {
        Arc::new(Self {
            cache,
            wake: Arc::new(Notify::new()),
            cancel: CancellationToken::new(),
            source: Mutex::new(None),
            task: AsyncMutex::new(None),
            active_downloads: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            retry_backoff,
        })
    }

    /// Attaches the download source and starts the background supervisor loop if not yet started.
    pub(crate) fn start(self: &Arc<Self>, source: Arc<dyn OfflineDownloadSource>) {
        *lock(&self.source) = Some(source);
        if self.cancel.is_cancelled() || self.cache.is_closed() {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if let Ok(mut guard) = self.task.try_lock()
            && guard.is_none()
        {
            let worker = Arc::clone(self);
            *guard = Some(tokio::spawn(async move {
                worker.run_loop().await;
            }));
        }
    }

    /// Ensures the worker wakes up and processes pending rule items.
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    /// Cancels this worker permanently without waiting and drops its source reference.
    /// Does not close the shared `ServiceOfflineCache`, which may still serve other bindings.
    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
        *lock(&self.source) = None;
        self.wake.notify_waiters();
    }

    /// Cancels ongoing downloads and awaits completion of the supervisor and active tasks.
    pub(crate) async fn close_and_wait(&self) {
        self.cancel();
        let handle = self.task.lock().await.take();
        if let Some(handle) = handle {
            let _ = handle.await;
        }
    }

    async fn run_loop(self: Arc<Self>) {
        let mut last_seen_revision: Option<u64> = None;
        let mut last_seen_generation: Option<u64> = None;
        let in_flight = Arc::clone(&self.cache.in_flight);
        let retry_state: Arc<Mutex<HashMap<String, (u32, tokio_time::Instant)>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let mut handles: HashMap<String, JoinHandle<()>> = HashMap::new();

        loop {
            if self.cancel.is_cancelled() || self.cache.is_closed() {
                break;
            }
            // Reap finished per-track tasks.
            handles.retain(|_, handle| !handle.is_finished());

            let source = lock(&self.source).clone();
            let current_rev = self.cache.revision();
            let current_gen = self.cache.generation();
            let online = source.as_ref().is_some_and(|s| s.is_online());
            // Clear per-track backoff only on rule/cache revision or purge generation changes,
            // never merely when reachability flaps back online.
            if last_seen_revision != Some(current_rev) || last_seen_generation != Some(current_gen)
            {
                lock(&retry_state).clear();
                last_seen_revision = Some(current_rev);
                last_seen_generation = Some(current_gen);
            }

            let mut next_sleep = Duration::from_secs(30);

            if let Some(source) = source
                && online
                && !self.cache.is_revoked()
            {
                let now = tokio_time::Instant::now();
                let pending = self.cache.pending_tracks_async().await;
                for track_key in pending {
                    if self.cancel.is_cancelled()
                        || self.cache.is_closed()
                        || self.cache.is_revoked()
                        || !source.is_online()
                    {
                        break;
                    }
                    if handles.contains_key(&track_key) {
                        continue;
                    }
                    if let Some((_, retry_at)) = lock(&retry_state).get(&track_key).copied()
                        && retry_at > now
                    {
                        let remaining = retry_at.saturating_duration_since(now);
                        next_sleep = next_sleep.min(remaining);
                        continue;
                    }
                    let Ok(permit) = Arc::clone(&self.active_downloads).try_acquire_owned() else {
                        break;
                    };
                    if !lock(&in_flight).insert(track_key.clone()) {
                        continue;
                    }
                    let cache = Arc::clone(&self.cache);
                    let source = Arc::clone(&source);
                    let worker_cancel = self.cancel.clone();
                    let epoch_cancel = cache.epoch_token();
                    let generation = cache.generation();
                    let start_revision = cache.revision();
                    let wake = Arc::clone(&self.wake);
                    let in_flight_clone = Arc::clone(&in_flight);
                    let retry_state_clone = Arc::clone(&retry_state);
                    let backoff = self.retry_backoff.clone();
                    let key_for_task = track_key.clone();
                    let handle = tokio::spawn(async move {
                        let _in_flight_guard = InFlightGuard {
                            set: Arc::clone(&in_flight_clone),
                            key: key_for_task.clone(),
                        };
                        let cancelled = || {
                            worker_cancel.is_cancelled()
                                || epoch_cancel.is_cancelled()
                                || cache.is_closed()
                                || cache.is_revoked()
                        };
                        let should_wake = if !cancelled() && cache.is_track_selected(&key_for_task)
                        {
                            let task_cancel = epoch_cancel.child_token();
                            let outcome = tokio::select! {
                                _ = worker_cancel.cancelled() => {
                                    task_cancel.cancel();
                                    None
                                }
                                _ = epoch_cancel.cancelled() => {
                                    task_cancel.cancel();
                                    None
                                }
                                res = download_one(
                                    &cache,
                                    source.as_ref(),
                                    &key_for_task,
                                    generation,
                                    &task_cancel,
                                ) => Some(res),
                            };
                            match outcome {
                                Some(Ok(true)) => {
                                    lock(&retry_state_clone).remove(&key_for_task);
                                    let changed = cache.generation() != generation
                                        || cache.revision() != start_revision;
                                    !cancelled()
                                        && (changed
                                            || cache.has_other_pending_candidates(
                                                &in_flight_clone,
                                                &retry_state_clone,
                                            ))
                                }
                                Some(Ok(false)) => {
                                    let changed = cache.generation() != generation
                                        || cache.revision() != start_revision;
                                    if changed && !cancelled() {
                                        true
                                    } else if !cancelled() {
                                        if cache.is_track_selected(&key_for_task)
                                            && !cache.is_cached(&key_for_task)
                                        {
                                            let mut retries = lock(&retry_state_clone);
                                            let attempts = retries
                                                .get(&key_for_task)
                                                .map_or(0u32, |(count, _)| *count);
                                            let delay = backoff
                                                .get(
                                                    (attempts as usize)
                                                        .min(backoff.len().saturating_sub(1)),
                                                )
                                                .copied()
                                                .unwrap_or(Duration::from_secs(300));
                                            retries.insert(
                                                key_for_task.clone(),
                                                (
                                                    attempts.saturating_add(1),
                                                    tokio_time::Instant::now() + delay,
                                                ),
                                            );
                                        }
                                        cache.has_other_pending_candidates(
                                            &in_flight_clone,
                                            &retry_state_clone,
                                        )
                                    } else {
                                        false
                                    }
                                }
                                Some(Err(error)) => {
                                    let unreachable = source.is_unreachable_error(&error);
                                    if !unreachable {
                                        log::warn!(
                                            "Offline download failed for track {key_for_task}: {error:#}"
                                        );
                                    }
                                    if cache.generation() == generation && !cancelled() {
                                        let mut retries = lock(&retry_state_clone);
                                        let attempts = retries
                                            .get(&key_for_task)
                                            .map_or(0u32, |(count, _)| *count);
                                        let delay = backoff
                                            .get(
                                                (attempts as usize)
                                                    .min(backoff.len().saturating_sub(1)),
                                            )
                                            .copied()
                                            .unwrap_or(Duration::from_secs(300));
                                        retries.insert(
                                            key_for_task.clone(),
                                            (
                                                attempts.saturating_add(1),
                                                tokio_time::Instant::now() + delay,
                                            ),
                                        );
                                        drop(retries);
                                        !unreachable
                                            && cache.has_other_pending_candidates(
                                                &in_flight_clone,
                                                &retry_state_clone,
                                            )
                                    } else {
                                        false
                                    }
                                }
                                None => {
                                    epoch_cancel.is_cancelled()
                                        && !worker_cancel.is_cancelled()
                                        && !cache.is_closed()
                                        && !cache.is_revoked()
                                }
                            }
                        } else {
                            false
                        };
                        // Drop the semaphore permit before notifying so the woken loop can
                        // immediately acquire it for the next pending track.
                        drop(permit);
                        if should_wake {
                            wake.notify_one();
                        }
                    });
                    handles.insert(track_key, handle);
                }
            }

            let wait_for_wake = self.wake.notified();
            tokio::select! {
                _ = self.cancel.cancelled() => break,
                _ = wait_for_wake => {}
                _ = tokio_time::sleep(next_sleep) => {}
            }
        }

        for (_, handle) in handles {
            handle.abort();
            let _ = handle.await;
        }
    }
}

impl Drop for ServiceOfflineWorker {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn download_one(
    cache: &Arc<ServiceOfflineCache>,
    source: &dyn OfflineDownloadSource,
    track_key: &str,
    generation: u64,
    cancel: &CancellationToken,
) -> Result<bool> {
    // 1. Fetch metadata first (no audio stream held open).
    let meta = source.prepare_track(track_key).await?;
    // 2. Fetch best-effort cover and lyrics before opening the audio response.
    let cover_bytes = match meta.cover_key.as_deref() {
        Some(cover_key) => {
            if cache.cover_path_for_key(cover_key).is_some() {
                None
            } else {
                source.fetch_cover(cover_key).await.ok()
            }
        }
        None => None,
    };
    let lyrics = source.fetch_lyrics(track_key, &meta).await.ok().flatten();
    if cancel.is_cancelled() || cache.is_revoked() || cache.generation() != generation {
        return Ok(false);
    }
    // 3. Open audio stream and immediately stream to disk.
    let response = source.open_stream(track_key).await?;
    cache
        .commit_streamed_track(
            track_key,
            response,
            StreamedTrackPayload {
                summary: meta.summary,
                preferred_ext: meta.preferred_ext,
                cover_key: meta.cover_key,
                cover_bytes,
                lyrics,
            },
            generation,
            cancel,
        )
        .await
}

/// Outcome returned by a [`ServiceReach`] reconnect probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeOutcome {
    Online,
    Offline,
    /// Permanent failure such as revoked authorization; stops probing immediately.
    Stop,
}

type ProbeFn = Arc<dyn Fn() -> BoxFuture<'static, ProbeOutcome> + Send + Sync>;
type OnOnlineFn = Arc<dyn Fn() + Send + Sync>;

/// Service-owned reachability tracker (`Online` / `Offline`) without forging a platform host.
pub(crate) struct ServiceReach {
    online: AtomicBool,
    broadcaster: Arc<dyn Broadcaster>,
    probe: Mutex<Option<ProbeFn>>,
    on_online: Mutex<Option<OnOnlineFn>>,
    probe_backoff: Vec<Duration>,
    probe_cancel: Mutex<Option<CancellationToken>>,
    probe_stopped: AtomicBool,
    closed: CancellationToken,
}

impl ServiceReach {
    /// Creates a new reachability tracker starting in `initial_online`.
    pub(crate) fn new(broadcaster: Arc<dyn Broadcaster>, initial_online: bool) -> Arc<Self> {
        Arc::new(Self {
            online: AtomicBool::new(initial_online),
            broadcaster,
            probe: Mutex::new(None),
            on_online: Mutex::new(None),
            probe_backoff: DEFAULT_PROBE_BACKOFF.to_vec(),
            probe_cancel: Mutex::new(None),
            probe_stopped: AtomicBool::new(false),
            closed: CancellationToken::new(),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_backoff(
        broadcaster: Arc<dyn Broadcaster>,
        initial_online: bool,
        backoff: Vec<Duration>,
    ) -> Arc<Self> {
        Arc::new(Self {
            online: AtomicBool::new(initial_online),
            broadcaster,
            probe: Mutex::new(None),
            on_online: Mutex::new(None),
            probe_backoff: backoff,
            probe_cancel: Mutex::new(None),
            probe_stopped: AtomicBool::new(false),
            closed: CancellationToken::new(),
        })
    }

    /// Sets the low-frequency probe invoked while offline to detect reconnection.
    pub(crate) fn set_probe(&self, probe: ProbeFn) {
        *lock(&self.probe) = Some(probe);
    }

    /// Sets a weak callback invoked AFTER `online` flips from `false` to `true`.
    pub(crate) fn set_on_online(&self, callback: OnOnlineFn) {
        *lock(&self.on_online) = Some(callback);
    }

    /// Whether the service is currently reachable.
    pub(crate) fn is_online(&self) -> bool {
        self.online.load(Ordering::Acquire)
    }

    /// Marks the service online, stops probing, wakes listeners, and broadcasts change.
    pub(crate) fn mark_online(&self) -> bool {
        let was_online = {
            let mut guard = lock(&self.probe_cancel);
            let was = self.online.swap(true, Ordering::AcqRel);
            if !was && let Some(cancel) = guard.take() {
                cancel.cancel();
            }
            was
        };
        if !was_online {
            if let Some(cb) = lock(&self.on_online).clone() {
                (cb)();
            }
            self.broadcaster.broadcast(&LibraryContentChanged {
                path: String::new(),
            });
            return true;
        }
        false
    }

    /// Marks the service offline and starts the cancellable reconnect probe loop if not running.
    pub(crate) fn mark_offline(self: &Arc<Self>) -> bool {
        let was_online = self.online.swap(false, Ordering::AcqRel);
        self.ensure_probe_running();
        if was_online {
            self.broadcaster.broadcast(&LibraryContentChanged {
                path: String::new(),
            });
            return true;
        }
        false
    }

    /// Stops any active reconnect probe loop without permanently closing reachability or
    /// discarding the probe callback, so [`Self::resume_probe`] can re-enable it.
    pub(crate) fn stop_probe(&self) {
        self.probe_stopped.store(true, Ordering::Release);
        if let Some(cancel) = lock(&self.probe_cancel).take() {
            cancel.cancel();
        }
    }

    /// Re-enables reconnect probing after a previous [`Self::stop_probe`].
    pub(crate) fn resume_probe(&self) {
        self.probe_stopped.store(false, Ordering::Release);
    }

    /// Ensures the reconnect probe loop is running when initialized in offline state.
    pub(crate) fn ensure_probe_running(self: &Arc<Self>) {
        if self.closed.is_cancelled()
            || self.is_online()
            || self.probe_stopped.load(Ordering::Acquire)
        {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let probe = match lock(&self.probe).clone() {
            Some(probe) => probe,
            None => return,
        };
        let cancel = {
            let mut guard = lock(&self.probe_cancel);
            if self.closed.is_cancelled()
                || self.is_online()
                || self.probe_stopped.load(Ordering::Acquire)
            {
                return;
            }
            if guard.as_ref().is_some_and(|t| !t.is_cancelled()) {
                return;
            }
            let token = self.closed.child_token();
            *guard = Some(token.clone());
            token
        };
        let reach = Arc::clone(self);
        let backoff = self.probe_backoff.clone();
        tokio::spawn(async move {
            let mut step = 0usize;
            loop {
                let delay = backoff
                    .get(step.min(backoff.len().saturating_sub(1)))
                    .copied()
                    .unwrap_or(Duration::from_secs(60));
                step = step.saturating_add(1);
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio_time::sleep(delay) => {}
                }
                if cancel.is_cancelled() || reach.is_online() {
                    break;
                }
                let outcome = tokio::select! {
                    _ = cancel.cancelled() => break,
                    res = (probe)() => res,
                };
                match outcome {
                    ProbeOutcome::Online => {
                        reach.mark_online();
                        break;
                    }
                    ProbeOutcome::Stop => {
                        reach.stop_probe();
                        break;
                    }
                    ProbeOutcome::Offline => {}
                }
            }
        });
    }

    /// Stops any active reconnect probe and clears callbacks immediately.
    pub(crate) fn close(&self) {
        self.closed.cancel();
        *lock(&self.probe) = None;
        *lock(&self.on_online) = None;
        if let Some(cancel) = lock(&self.probe_cancel).take() {
            cancel.cancel();
        }
    }
}

impl Drop for ServiceReach {
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

fn referenced_cover_paths(state: &OfflineStateFile) -> HashSet<String> {
    state
        .tracks
        .values()
        .filter_map(|entry| entry.cover_rel_path.clone())
        .collect()
}

fn load_state(path: &Path) -> Option<OfflineStateFile> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => {
            log::warn!(
                "Could not read offline cache state {}: {error}",
                path.display()
            );
            return None;
        }
    };
    match serde_json::from_slice::<OfflineStateFile>(&bytes) {
        Ok(state) if state.format == OFFLINE_STATE_FORMAT => Some(state),
        Ok(state) => {
            log::info!(
                "Ignoring offline cache state of unsupported format {}",
                state.format
            );
            None
        }
        Err(error) => {
            log::warn!("Ignoring unreadable offline cache state: {error}");
            None
        }
    }
}

fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::AlreadyExists | ErrorKind::PermissionDenied
            ) && to.is_file() =>
        {
            for delay_ms in [10u64, 25, 50] {
                std::thread::sleep(Duration::from_millis(delay_ms));
                if fs::rename(from, to).is_ok() {
                    return Ok(());
                }
            }
            Err(error)
        }
        Err(error) => Err(error),
    }
}

fn remove_unlocked_entries(dir: &Path, is_root: bool, first_error: &mut Option<io::Error>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            if first_error.is_none() {
                *first_error = Some(error);
            }
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                if first_error.is_none() {
                    *first_error = Some(error);
                }
                continue;
            }
        };
        let path = entry.path();
        if is_root && entry.file_name() == PURGE_TOMBSTONE_FILE {
            continue;
        }
        let result = match entry.file_type() {
            Ok(ft) if ft.is_dir() => {
                remove_unlocked_entries(&path, false, first_error);
                fs::remove_dir(&path)
            }
            Ok(_) | Err(_) => fs::remove_file(&path),
        };
        if let Err(error) = result
            && error.kind() != ErrorKind::NotFound
            && first_error.is_none()
        {
            *first_error = Some(error);
        }
    }
}

fn write_purge_tombstone_only(root: &Path) -> Option<io::Error> {
    let tombstone = root.join(PURGE_TOMBSTONE_FILE);
    match create_private_file(&tombstone) {
        Ok(mut file) => {
            if let Err(error) = file
                .write_all(b"purge-pending\n")
                .and_then(|()| file.sync_all())
            {
                log::warn!(
                    "Could not persist offline purge tombstone {}: {error}",
                    tombstone.display()
                );
                return Some(error);
            }
            None
        }
        Err(error) => {
            log::warn!(
                "Could not create offline purge tombstone {}: {error}",
                tombstone.display()
            );
            Some(error)
        }
    }
}

fn save_state_atomically(root: &Path, state: &OfflineStateFile) -> Result<()> {
    create_private_dir(root)?;
    let bytes = serde_json::to_vec(state).context("failed encoding offline cache state")?;
    let path = root.join("state.json");
    let temporary = root.join(format!(".state.json.{}.tmp", Uuid::new_v4().simple()));
    let written = (|| -> io::Result<()> {
        let mut file = create_private_file(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        rename_replacing(&temporary, &path)
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

fn cleanup_orphan_temps(dir: &Path) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            log::warn!(
                "Could not inspect offline directory {} for orphan temp files: {error}",
                dir.display()
            );
            return;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if (name.ends_with(".part") || name.ends_with(".tmp"))
            && let Err(error) = fs::remove_file(entry.path())
            && error.kind() != ErrorKind::NotFound
        {
            log::warn!(
                "Could not remove orphan temp file {}: {error}",
                entry.path().display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        http::{StatusCode, header as axum_header},
        response::Response,
        routing::get,
    };
    use std::sync::atomic::AtomicUsize;
    use tempfile::TempDir;
    use tokio::net::TcpListener;

    #[derive(Default)]
    struct CountingBroadcaster(AtomicUsize);

    impl Broadcaster for CountingBroadcaster {
        fn broadcast(&self, _message: &dyn crate::utils::RinfRustSignal) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn summary(title: &str) -> OfflineTrackSummary {
        OfflineTrackSummary {
            title: title.to_owned(),
            artist: "Test Artist".to_owned(),
            album: "Test Album".to_owned(),
            duration: 180.0,
            track_number: 1,
        }
    }

    #[tokio::test]
    async fn startup_cleans_orphan_part_and_tmp_files() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        fs::create_dir_all(root.join("audio")).unwrap();
        fs::create_dir_all(root.join("covers")).unwrap();
        fs::write(root.join("audio/a.mp3.part"), b"partial").unwrap();
        fs::write(root.join("audio/b.flac"), b"kept").unwrap();
        fs::write(root.join("covers/c.img.part"), b"partial").unwrap();
        fs::write(root.join("covers/d.img.tmp"), b"temp").unwrap();
        fs::write(root.join("covers/e.img"), b"kept").unwrap();
        save_state_atomically(
            &root,
            &OfflineStateFile {
                account_scope: "test-scope".to_owned(),
                ..OfflineStateFile::default()
            },
        )
        .unwrap();

        let _cache = ServiceOfflineCache::open(
            root.clone(),
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        assert!(!root.join("audio/a.mp3.part").exists());
        assert!(root.join("audio/b.flac").exists());
        assert!(!root.join("covers/c.img.part").exists());
        assert!(!root.join("covers/d.img.tmp").exists());
        assert!(root.join("covers/e.img").exists());
    }

    #[tokio::test]
    async fn commit_streamed_track_rejects_content_length_mismatch_and_persists_valid_file() {
        use tokio::io::AsyncWriteExt as _;

        // Serve a genuine truncated HTTP/1.1 response over TCP (40 of 100 advertised bytes).
        let trunc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let trunc_addr = trunc_listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt as _;
            let (mut sock, _) = trunc_listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let mut req = Vec::new();
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let header = b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 100\r\nConnection: close\r\n\r\n";
            sock.write_all(header).await.unwrap();
            sock.write_all(&[1u8; 40]).await.unwrap();
            let _ = sock.shutdown().await;
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/ok",
            get(|| async {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "64")
                    .body(Body::from(vec![7u8; 64]))
                    .unwrap()
            }),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let library_id = Uuid::new_v4();
        let cache = ServiceOfflineCache::open(
            root.clone(),
            library_id,
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::playlist".into(), "1".into())],
                None,
                true,
                vec!["svc:1".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();

        let client = reqwest::Client::new();
        let cancel = CancellationToken::new();
        let resp_bad = client
            .get(format!("http://{trunc_addr}/truncated"))
            .send()
            .await
            .unwrap();
        let err = cache
            .commit_streamed_track(
                "svc:1",
                resp_bad,
                StreamedTrackPayload {
                    summary: summary("Track 1"),
                    preferred_ext: None,
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                cache.generation(),
                &cancel,
            )
            .await;
        assert!(err.is_err(), "truncated response must fail");
        assert!(!cache.is_cached("svc:1"));
        assert!(
            fs::read_dir(root.join("audio")).unwrap().next().is_none(),
            ".part file must be removed after truncation"
        );

        let resp_ok = client
            .get(format!("http://{addr}/ok"))
            .send()
            .await
            .unwrap();
        let committed = cache
            .commit_streamed_track(
                "svc:1",
                resp_ok,
                StreamedTrackPayload {
                    summary: summary("Track 1"),
                    preferred_ext: None,
                    cover_key: Some("cover-1".into()),
                    cover_bytes: Some(vec![9u8; 12]),
                    lyrics: None,
                },
                cache.generation(),
                &cancel,
            )
            .await
            .unwrap();
        assert!(committed);
        assert!(cache.is_cached("svc:1"));
        let audio = cache.audio_path("svc:1").unwrap();
        assert_eq!(audio.extension().and_then(|e| e.to_str()), Some("mp3"));
        assert_eq!(fs::read(&audio).unwrap(), vec![7u8; 64]);
        assert!(cache.cover_path_for_track("svc:1").is_some());

        // Re-opening from disk restores rules, tracks, and cover paths.
        drop(cache);
        let reopened =
            ServiceOfflineCache::open(root, library_id, Arc::new(CountingBroadcaster::default()));
        assert!(reopened.is_cached("svc:1"));
        assert_eq!(reopened.rules().len(), 1);
        assert_eq!(
            reopened.summary_for_track("svc:1").unwrap().title,
            "Track 1"
        );
        assert!(reopened.cover_path_for_track("svc:1").is_some());
    }

    #[tokio::test]
    async fn disabling_or_removing_rules_respects_overlap_and_protected_queue() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let library_id = Uuid::new_v4();
        let cache = ServiceOfflineCache::open(
            root.clone(),
            library_id,
            Arc::new(CountingBroadcaster::default()),
        );
        fs::create_dir_all(root.join("audio")).unwrap();
        fs::create_dir_all(root.join("covers")).unwrap();

        let seed = |key: &str, cover: &str| {
            let hash = sha256_hex(key);
            let audio_rel = format!("audio/{hash}.mp3");
            let cover_rel = format!("covers/{}.img", sha256_hex(cover));
            fs::write(root.join(&audio_rel), b"audio").unwrap();
            fs::write(root.join(&cover_rel), b"cover").unwrap();
            let mut state = lock(&cache.state);
            state.tracks.insert(
                key.to_owned(),
                OfflineTrackEntry {
                    track_key: key.to_owned(),
                    rel_audio_path: audio_rel,
                    ext: "mp3".into(),
                    size_bytes: 5,
                    summary: summary(key),
                    cover_key: Some(cover.to_owned()),
                    cover_rel_path: Some(cover_rel),
                    lyrics: None,
                    cached_at: 1,
                },
            );
        };
        seed("track-shared", "cov-shared");
        seed("track-queued", "cov-queued");
        seed("track-drop", "cov-drop");

        let r1 = cache
            .set_rule(
                vec![("lib::playlist".into(), "1".into())],
                None,
                true,
                vec![
                    "track-shared".into(),
                    "track-queued".into(),
                    "track-drop".into(),
                ],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let _r2 = cache
            .set_rule(
                vec![("lib::playlist".into(), "2".into())],
                None,
                true,
                vec!["track-shared".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();

        // Duplicate set_rule reuses rule id.
        let r1_again = cache
            .set_rule(
                vec![("lib::playlist".into(), "1".into())],
                None,
                false,
                vec![],
                true,
                &HashSet::from(["track-queued".to_owned()]),
            )
            .unwrap();
        assert_eq!(r1, r1_again);
        assert!(cache.is_cached("track-shared"));
        assert!(cache.is_cached("track-queued"));
        assert!(!cache.is_cached("track-drop"));
        assert!(cache.cover_path_for_key("cov-shared").is_some());
        assert!(cache.cover_path_for_key("cov-queued").is_some());
        assert!(cache.cover_path_for_key("cov-drop").is_none());

        // Removing r1 with empty protected tracks now cleans track-queued, still keeps shared.
        cache.remove_rule(&r1, true, &HashSet::new()).unwrap();
        assert!(cache.is_cached("track-shared"));
        assert!(!cache.is_cached("track-queued"));
    }

    #[tokio::test]
    async fn service_reach_transitions_and_recovers_via_probe() {
        let broadcaster = Arc::new(CountingBroadcaster::default());
        let reach = ServiceReach::with_backoff(
            Arc::clone(&broadcaster) as Arc<dyn Broadcaster>,
            true,
            vec![Duration::from_millis(15), Duration::from_millis(30)],
        );
        let probes = Arc::new(AtomicUsize::new(0));
        let probes_clone = Arc::clone(&probes);
        reach.set_probe(Arc::new(move || {
            let n = probes_clone.fetch_add(1, Ordering::AcqRel) + 1;
            Box::pin(async move {
                if n >= 2 {
                    ProbeOutcome::Online
                } else {
                    ProbeOutcome::Offline
                }
            })
        }));

        assert!(reach.is_online());
        assert!(reach.mark_offline());
        assert!(!reach.is_online());
        assert_eq!(broadcaster.0.load(Ordering::Acquire), 1);

        tokio_time::timeout(Duration::from_secs(2), async {
            while !reach.is_online() {
                tokio_time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("reach must recover to online");
        assert!(probes.load(Ordering::Acquire) >= 2);
        assert_eq!(broadcaster.0.load(Ordering::Acquire), 2);
    }

    #[tokio::test]
    async fn purge_releases_in_flight_so_track_can_download_again() {
        use tokio::sync::Notify;

        struct GateSource {
            attempt: AtomicUsize,
            entered: Notify,
            release: Notify,
            url: String,
        }

        impl OfflineDownloadSource for GateSource {
            fn prepare_track<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> BoxFuture<'a, Result<OfflineTrackMeta>> {
                Box::pin(async move {
                    let n = self.attempt.fetch_add(1, Ordering::AcqRel) + 1;
                    if n == 1 {
                        self.entered.notify_one();
                        self.release.notified().await;
                    }
                    Ok(OfflineTrackMeta {
                        summary: summary("Retry Track"),
                        preferred_ext: Some("mp3".into()),
                        cover_key: None,
                        raw_artist: None,
                        raw_title: None,
                    })
                })
            }

            fn open_stream<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> BoxFuture<'a, Result<reqwest::Response>> {
                Box::pin(async move { Ok(reqwest::Client::new().get(&self.url).send().await?) })
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/audio",
            get(|| async {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "16")
                    .body(Body::from(vec![3u8; 16]))
                    .unwrap()
            }),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let dir = TempDir::new().unwrap();
        let cache = ServiceOfflineCache::open(
            dir.path().join("offline"),
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        let worker = ServiceOfflineWorker::with_retry_backoff(
            Arc::clone(&cache),
            vec![Duration::from_millis(50)],
        );
        let source = Arc::new(GateSource {
            attempt: AtomicUsize::new(0),
            entered: Notify::new(),
            release: Notify::new(),
            url: format!("http://{addr}/audio"),
        });
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:gate".into())],
                None,
                true,
                vec!["svc:gate".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        worker.start(Arc::clone(&source) as Arc<dyn OfflineDownloadSource>);

        // Wait until attempt 1 is blocked inside open_track (holding in_flight).
        tokio_time::timeout(Duration::from_secs(2), source.entered.notified())
            .await
            .expect("first download must enter open_track");

        // Purge cancels epoch 0 while track is in flight.
        cache.purge().unwrap();

        // Re-selecting the same track in epoch 1 must not be stuck behind leaked in_flight.
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:gate".into())],
                None,
                true,
                vec!["svc:gate".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        worker.wake();

        tokio_time::timeout(Duration::from_secs(3), async {
            while !cache.is_cached("svc:gate") {
                tokio_time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("track must re-download after purge cancelled in-flight task");
        assert!(source.attempt.load(Ordering::Acquire) >= 2);
        worker.close_and_wait().await;
    }

    #[tokio::test]
    async fn worker_respects_offline_state_and_failure_backoff() {
        struct FlakySource {
            online: AtomicBool,
            attempts: AtomicUsize,
        }

        impl OfflineDownloadSource for FlakySource {
            fn prepare_track<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> BoxFuture<'a, Result<OfflineTrackMeta>> {
                Box::pin(async move {
                    self.attempts.fetch_add(1, Ordering::AcqRel);
                    bail!("transient 500")
                })
            }

            fn open_stream<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> BoxFuture<'a, Result<reqwest::Response>> {
                Box::pin(async move { bail!("unreachable") })
            }

            fn is_online(&self) -> bool {
                self.online.load(Ordering::Acquire)
            }
        }

        let dir = TempDir::new().unwrap();
        let cache = ServiceOfflineCache::open(
            dir.path().join("offline"),
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        let worker = ServiceOfflineWorker::with_retry_backoff(
            Arc::clone(&cache),
            vec![Duration::from_secs(60)],
        );
        let source = Arc::new(FlakySource {
            online: AtomicBool::new(false),
            attempts: AtomicUsize::new(0),
        });
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:flaky".into())],
                None,
                true,
                vec!["svc:flaky".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        worker.start(Arc::clone(&source) as Arc<dyn OfflineDownloadSource>);

        // Offline: zero downloads dispatched even on repeated wakes.
        worker.wake();
        tokio_time::sleep(Duration::from_millis(80)).await;
        assert_eq!(source.attempts.load(Ordering::Acquire), 0);

        // Online: attempts once and backs off without hot-looping.
        source.online.store(true, Ordering::Release);
        worker.wake();
        tokio_time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            source.attempts.load(Ordering::Acquire),
            1,
            "failed track must respect backoff and not hot-spin"
        );
        worker.close_and_wait().await;
    }

    #[tokio::test]
    async fn cancelling_commit_streamed_track_leaves_no_part_file() {
        use futures::stream;
        use tokio::sync::Notify;

        let chunk_sent = Arc::new(Notify::new());
        let chunk_sent_route = Arc::clone(&chunk_sent);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/slow",
            get(move || {
                let notify = Arc::clone(&chunk_sent_route);
                async move {
                    let s = stream::unfold((0u8, notify), |(step, notify)| async move {
                        if step == 0 {
                            notify.notify_one();
                            Some((Ok::<_, io::Error>(&b"abcd"[..]), (1, notify)))
                        } else {
                            tokio_time::sleep(Duration::from_secs(10)).await;
                            None
                        }
                    });
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                        .body(Body::from_stream(s))
                        .unwrap()
                }
            }),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open(
            root.clone(),
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:slow".into())],
                None,
                true,
                vec!["svc:slow".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/slow"))
            .send()
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        let cancel_wait = cancel.clone();
        let fut = cache.commit_streamed_track(
            "svc:slow",
            resp,
            StreamedTrackPayload {
                summary: summary("Slow"),
                preferred_ext: None,
                cover_key: None,
                cover_bytes: None,
                lyrics: None,
            },
            cache.generation(),
            &cancel_wait,
        );
        tokio::select! {
            _ = fut => panic!("slow stream should have been dropped before finishing"),
            _ = async {
                chunk_sent.notified().await;
                tokio_time::sleep(Duration::from_millis(40)).await;
            } => {}
        }
        assert!(!cache.is_cached("svc:slow"));
        let audio_entries: Vec<_> = fs::read_dir(root.join("audio"))
            .unwrap()
            .flatten()
            .collect();
        assert!(
            audio_entries.is_empty(),
            "dropping commit_streamed_track must remove .part file, found {audio_entries:?}"
        );
    }

    #[test]
    fn matching_track_keys_supports_exact_and_synthetic_1_based_id() {
        let mut snap = OfflineCatalogSnapshot::default();
        snap.upsert_track(OfflineCatalogTrack {
            track_key: "svc:alpha".into(),
            peer_id: None,
            summary: OfflineTrackSummary {
                track_number: 2,
                ..summary("Alpha")
            },
            cover_key: None,
        });
        snap.upsert_track(OfflineCatalogTrack {
            track_key: "svc:beta".into(),
            peer_id: None,
            summary: OfflineTrackSummary {
                track_number: 1,
                ..summary("Beta")
            },
            cover_key: None,
        });
        snap.upsert_track(OfflineCatalogTrack {
            track_key: "svc:gamma".into(),
            peer_id: None,
            summary: OfflineTrackSummary {
                track_number: 3,
                ..summary("Gamma")
            },
            cover_key: None,
        });
        snap.upsert_album(OfflineCollectionRecord {
            id: 1,
            remote_id: None,
            name: "Album One".into(),
            track_keys: vec!["svc:alpha".into(), "svc:beta".into()],
        });
        snap.upsert_playlist(OfflineCollectionRecord {
            id: 7,
            remote_id: None,
            name: "Ordered".into(),
            track_keys: vec!["svc:gamma".into(), "svc:alpha".into(), "svc:beta".into()],
        });
        assert_eq!(
            snap.matching_track_keys(&[("lib::track".into(), "svc:beta".into())]),
            vec!["svc:beta".to_owned()]
        );
        assert_eq!(
            snap.matching_track_keys(&[("lib::track".into(), "1".into())]),
            vec!["svc:alpha".to_owned()]
        );
        assert_eq!(
            snap.matching_track_keys(&[("lib::track".into(), "2".into())]),
            vec!["svc:beta".to_owned()]
        );
        // Album query with sort::track_number=true sorts instead of filtering by "true".
        assert_eq!(
            snap.matching_track_keys(&[
                ("lib::album".into(), "1".into()),
                ("sort::track_number".into(), "true".into()),
            ]),
            vec!["svc:beta".to_owned(), "svc:alpha".to_owned()]
        );
        // Multiple lib::track selectors union rather than intersect.
        assert_eq!(
            snap.matching_track_keys(&[
                ("lib::track".into(), "svc:gamma".into()),
                ("lib::track".into(), "svc:alpha".into()),
            ]),
            vec!["svc:gamma".to_owned(), "svc:alpha".to_owned()]
        );
        // Playlist order is preserved verbatim.
        assert_eq!(
            snap.matching_track_keys(&[("lib::playlist".into(), "7".into())]),
            vec![
                "svc:gamma".to_owned(),
                "svc:alpha".to_owned(),
                "svc:beta".to_owned()
            ]
        );
    }

    #[tokio::test]
    async fn account_scope_mismatch_purges_old_audio_and_rejects_partial_content() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/partial",
            get(|| async {
                Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "16")
                    .header(axum_header::CONTENT_RANGE, "bytes 0-15/32")
                    .body(Body::from(vec![5u8; 16]))
                    .unwrap()
            }),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let library_id = Uuid::new_v4();
        let cache = ServiceOfflineCache::open_scoped(
            root.clone(),
            library_id,
            "scope-a".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:one".into())],
                None,
                true,
                vec!["svc:one".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let resp_206 = reqwest::Client::new()
            .get(format!("http://{addr}/partial"))
            .send()
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        let err = cache
            .commit_streamed_track(
                "svc:one",
                resp_206,
                StreamedTrackPayload {
                    summary: summary("Partial"),
                    preferred_ext: Some("mp3".into()),
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                cache.generation(),
                &cancel,
            )
            .await;
        assert!(err.is_err(), "206 Partial Content must be rejected");
        assert!(!cache.is_cached("svc:one"));

        // Persist a track under scope-a and re-open under scope-b.
        fs::create_dir_all(root.join("audio")).unwrap();
        let audio_rel = format!("audio/{}.mp3", sha256_hex("svc:one"));
        fs::write(root.join(&audio_rel), b"scope-a-audio").unwrap();
        {
            let mut state = lock(&cache.state);
            state.tracks.insert(
                "svc:one".into(),
                OfflineTrackEntry {
                    track_key: "svc:one".into(),
                    rel_audio_path: audio_rel,
                    ext: "mp3".into(),
                    size_bytes: 13,
                    summary: summary("Scope A Track"),
                    cover_key: None,
                    cover_rel_path: None,
                    lyrics: None,
                    cached_at: 1,
                },
            );
            save_state_atomically(&root, &state).unwrap();
        }
        drop(cache);

        let reopened_other = ServiceOfflineCache::open_scoped(
            root.clone(),
            library_id,
            "scope-b".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        assert!(!reopened_other.is_cached("svc:one"));
        assert!(reopened_other.audio_path("svc:one").is_none());
        assert!(reopened_other.rules().is_empty());
        assert!(!root.join("audio").exists());
    }

    #[tokio::test]
    async fn reach_and_worker_have_no_strong_reference_cycle() {
        let dir = TempDir::new().unwrap();
        let cache = ServiceOfflineCache::open_scoped(
            dir.path().join("offline"),
            Uuid::new_v4(),
            "scope-cycle".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        let worker = ServiceOfflineWorker::new(Arc::clone(&cache));
        let reach = ServiceReach::new(Arc::new(CountingBroadcaster::default()), true);
        let weak_worker = Arc::downgrade(&worker);
        let weak_reach = Arc::downgrade(&reach);

        reach.set_probe(Arc::new(|| Box::pin(async { ProbeOutcome::Offline })));
        let wake_worker = Arc::downgrade(&worker);
        reach.set_on_online(Arc::new(move || {
            if let Some(worker) = wake_worker.upgrade() {
                worker.wake();
            }
        }));
        worker.cancel();
        reach.close();
        drop(worker);
        drop(reach);
        assert!(weak_worker.upgrade().is_none(), "worker leaked via cycle");
        assert!(weak_reach.upgrade().is_none(), "reach leaked via cycle");
    }

    #[test]
    fn matching_track_keys_unions_lib_selectors_and_dedups_playlist_repeats() {
        let mut catalog = OfflineCatalogSnapshot::default();
        for (key, title, artist, album) in [
            ("t1", "Alpha", "Artist One", "Album One"),
            ("t2", "Beta", "Artist Two", "Album Two"),
            ("t3", "Gamma", "Artist Two", "Album One"),
            ("t4", "Delta", "Artist Three", "Album Three"),
        ] {
            catalog.upsert_track(OfflineCatalogTrack {
                track_key: key.into(),
                peer_id: None,
                summary: OfflineTrackSummary {
                    title: title.into(),
                    artist: artist.into(),
                    album: album.into(),
                    duration: 120.0,
                    track_number: 1,
                },
                cover_key: None,
            });
        }
        catalog.upsert_album(OfflineCollectionRecord {
            id: 1,
            remote_id: Some("a1".into()),
            name: "Album One".into(),
            track_keys: vec!["t1".into(), "t3".into()],
        });
        catalog.upsert_artist(OfflineCollectionRecord {
            id: 2,
            remote_id: Some("ar2".into()),
            name: "Artist Two".into(),
            track_keys: vec!["t2".into(), "t3".into()],
        });
        catalog.upsert_playlist(OfflineCollectionRecord {
            id: 7,
            remote_id: Some("p7".into()),
            name: "Repeats".into(),
            track_keys: vec!["t4".into(), "t1".into(), "t4".into()],
        });

        // Album 1 OR Artist 2 => union in order with overlap deduplicated.
        assert_eq!(
            catalog.matching_track_keys(&[
                ("lib::album".into(), "1".into()),
                ("lib::artist".into(), "2".into()),
            ]),
            vec!["t1", "t3", "t2"]
        );
        // Playlist repeats are deduplicated in mix query output.
        assert_eq!(
            catalog.matching_track_keys(&[("lib::playlist".into(), "7".into())]),
            vec!["t4", "t1"]
        );
        // lib::query intersects with the selector union.
        assert_eq!(
            catalog.matching_track_keys(&[
                ("lib::album".into(), "1".into()),
                ("lib::artist".into(), "2".into()),
                ("lib::query".into(), "beta".into()),
            ]),
            vec!["t2"]
        );
    }

    #[test]
    fn open_scoped_purges_residual_files_when_state_is_missing_or_corrupt() {
        for corrupt in [false, true] {
            let dir = TempDir::new().unwrap();
            let root = dir.path().join("offline");
            let cover = root.join("covers").join("leftover.img");
            fs::create_dir_all(cover.parent().unwrap()).unwrap();
            fs::write(&cover, b"stale-cover").unwrap();
            if corrupt {
                fs::write(root.join("state.json"), b"{not-json").unwrap();
            }
            let cache = ServiceOfflineCache::open_scoped(
                root.clone(),
                Uuid::new_v4(),
                "scope-a".into(),
                Arc::new(CountingBroadcaster::default()),
            );
            assert!(!cache.is_revoked());
            assert!(!cover.exists(), "residual cover should be purged");
            assert!(!root.exists(), "unverified directory should be purged");
        }
    }

    #[cfg(unix)]
    #[test]
    fn failed_purge_still_broadcasts_once_and_retry_does_not_repeat() {
        use std::os::unix::fs::PermissionsExt;

        // Root ignores directory write bits, so non-privileged permission failure cannot be exercised.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }

        let dir = TempDir::new().unwrap();
        let locked_parent = dir.path().join("locked");
        let root = locked_parent.join("offline");
        fs::create_dir_all(&root).unwrap();
        // Seed a valid state file matching `scope-a` so `open_scoped` keeps the directory intact.
        save_state_atomically(
            &root,
            &OfflineStateFile {
                account_scope: "scope-a".into(),
                ..OfflineStateFile::default()
            },
        )
        .unwrap();
        fs::write(root.join("marker"), b"x").unwrap();

        let broadcaster = Arc::new(CountingBroadcaster::default());
        let cache = ServiceOfflineCache::open_scoped(
            root.clone(),
            Uuid::new_v4(),
            "scope-a".into(),
            Arc::clone(&broadcaster) as Arc<dyn Broadcaster>,
        );
        assert!(
            root.join("marker").exists(),
            "open_scoped must keep valid state"
        );
        // Make the parent read-only so `remove_dir_all` fails for non-root users.
        fs::set_permissions(&locked_parent, fs::Permissions::from_mode(0o555)).unwrap();
        let first = cache.revoke_and_purge();
        assert!(
            first.is_err(),
            "revoke_and_purge must fail when parent is read-only"
        );
        assert_eq!(
            broadcaster.0.load(Ordering::Acquire),
            1,
            "first failed purge must still broadcast once"
        );
        assert!(cache.revoke_and_purge().is_err());
        assert_eq!(
            broadcaster.0.load(Ordering::Acquire),
            1,
            "retried failed purge must not broadcast again"
        );
        assert!(cache.reset_account_scope("scope-b".into()).is_err());
        assert_eq!(
            broadcaster.0.load(Ordering::Acquire),
            2,
            "failed reset_account_scope must still broadcast"
        );
        assert!(cache.is_revoked());
        fs::set_permissions(&locked_parent, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn commit_streamed_track_rolls_back_only_uncommitted_final_audio_on_state_save_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/audio",
            get(|| async {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "8")
                    .body(Body::from(vec![7u8; 8]))
                    .unwrap()
            }),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open_scoped(
            root.clone(),
            Uuid::new_v4(),
            "scope-a".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::track".into(), "new-track".into())],
                None,
                true,
                vec!["new-track".into(), "existing-track".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        // Commit `existing-track` first so overwriting it must preserve the committed file.
        let resp_ok = reqwest::Client::new()
            .get(format!("http://{addr}/audio"))
            .send()
            .await
            .unwrap();
        cache
            .commit_streamed_track(
                "existing-track",
                resp_ok,
                StreamedTrackPayload {
                    summary: summary("Existing"),
                    preferred_ext: Some("mp3".into()),
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                cache.generation(),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        let existing_path = cache.audio_path("existing-track").unwrap();
        assert!(existing_path.is_file());

        // Replace `state.json` with a directory so renaming temp state over it fails with EISDIR.
        fs::remove_file(root.join("state.json")).unwrap();
        fs::create_dir(root.join("state.json")).unwrap();

        let resp_new = reqwest::Client::new()
            .get(format!("http://{addr}/audio"))
            .send()
            .await
            .unwrap();
        let err = cache
            .commit_streamed_track(
                "new-track",
                resp_new,
                StreamedTrackPayload {
                    summary: summary("New"),
                    preferred_ext: Some("mp3".into()),
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                cache.generation(),
                &CancellationToken::new(),
            )
            .await;
        assert!(err.is_err());
        let orphan_path = root
            .join("audio")
            .join(format!("{}.mp3", sha256_hex("new-track")));
        assert!(
            !orphan_path.exists(),
            "new uncommitted final audio must be removed on state save failure"
        );

        let resp_existing = reqwest::Client::new()
            .get(format!("http://{addr}/audio"))
            .send()
            .await
            .unwrap();
        let skipped = cache
            .commit_streamed_track(
                "existing-track",
                resp_existing,
                StreamedTrackPayload {
                    summary: summary("Existing Updated"),
                    preferred_ext: Some("mp3".into()),
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                cache.generation(),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(!skipped, "already cached track must be skipped");
        assert!(existing_path.is_file());

        let part_overwrite = root.join("audio/overwrite.part");
        fs::write(&part_overwrite, b"new-data").unwrap();
        let hash = sha256_hex("existing-track");
        let overwrite_err = cache.commit_audio_unlocked(
            "existing-track",
            part_overwrite,
            existing_path.clone(),
            format!("audio/{hash}.mp3"),
            "mp3".into(),
            hash,
            8,
            summary("Existing Updated"),
            None,
            None,
            None,
            cache.generation(),
            &CancellationToken::new(),
            false,
        );
        assert!(overwrite_err.is_err());
        assert!(
            existing_path.is_file(),
            "previously committed audio must not be deleted when state save fails"
        );
    }

    #[cfg(unix)]
    #[test]
    fn purge_tombstone_blocks_same_scope_reopen_and_recovers_after_purge() {
        use std::os::unix::fs::PermissionsExt;

        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = TempDir::new().unwrap();
        let locked_parent = dir.path().join("locked");
        let root = locked_parent.join("offline");
        fs::create_dir_all(&root).unwrap();
        save_state_atomically(
            &root,
            &OfflineStateFile {
                account_scope: "scope-same".into(),
                ..OfflineStateFile::default()
            },
        )
        .unwrap();
        fs::write(root.join(PURGE_TOMBSTONE_FILE), b"purge-pending\n").unwrap();

        fs::set_permissions(&locked_parent, fs::Permissions::from_mode(0o555)).unwrap();
        let blocked = ServiceOfflineCache::open_scoped(
            root.clone(),
            Uuid::new_v4(),
            "scope-same".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        assert!(
            blocked.is_revoked(),
            "tombstone must keep same-scope reopen revoked while purge fails"
        );
        assert!(root.join(PURGE_TOMBSTONE_FILE).exists());

        fs::set_permissions(&locked_parent, fs::Permissions::from_mode(0o755)).unwrap();
        let recovered = ServiceOfflineCache::open_scoped(
            root.clone(),
            Uuid::new_v4(),
            "scope-same".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        assert!(!recovered.is_revoked());
        assert!(!root.exists());
    }

    #[tokio::test]
    async fn worker_does_not_spin_when_download_returns_false() {
        struct UncommittedSource {
            attempts: AtomicUsize,
            url: String,
        }

        impl OfflineDownloadSource for UncommittedSource {
            fn prepare_track<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> BoxFuture<'a, Result<OfflineTrackMeta>> {
                Box::pin(async move {
                    self.attempts.fetch_add(1, Ordering::AcqRel);
                    Ok(OfflineTrackMeta {
                        summary: summary("Uncommitted"),
                        preferred_ext: Some("mp3".into()),
                        cover_key: None,
                        raw_artist: None,
                        raw_title: None,
                    })
                })
            }

            fn open_stream<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> BoxFuture<'a, Result<reqwest::Response>> {
                let url = self.url.clone();
                Box::pin(async move { Ok(reqwest::Client::new().get(url).send().await?) })
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/audio",
            get(|| async {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "8")
                    .body(Body::from(vec![1u8; 8]))
                    .unwrap()
            }),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open(
            root,
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:spin".into())],
                None,
                true,
                vec!["svc:spin".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let source = Arc::new(UncommittedSource {
            attempts: AtomicUsize::new(0),
            url: format!("http://{addr}/audio"),
        });
        // Wrap a source that removes the track? No: simulate `Ok(false)` by holding a missing
        // parent folder on disk so `commit_streamed_track` returns `Ok(false)` without changing
        // generation or revision.
        fs::remove_dir_all(dir.path()).unwrap();

        let worker = ServiceOfflineWorker::with_retry_backoff(
            Arc::clone(&cache),
            vec![Duration::from_secs(60)],
        );
        worker.start(Arc::clone(&source) as Arc<dyn OfflineDownloadSource>);
        tokio_time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            source.attempts.load(Ordering::Acquire),
            1,
            "Ok(false) with unchanged revision must back off instead of hot-spinning"
        );
        worker.close_and_wait().await;
    }

    #[test]
    fn commit_audio_cleans_old_extension_orphan_file() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open(
            root.clone(),
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:ext".into())],
                None,
                true,
                vec!["svc:ext".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let hash = sha256_hex("svc:ext");
        fs::create_dir_all(root.join("audio")).unwrap();
        let part_flac = root.join(format!("audio/{hash}.flac.part"));
        let final_flac = root.join(format!("audio/{hash}.flac"));
        fs::write(&part_flac, b"flac-data").unwrap();
        assert!(
            cache
                .commit_audio_unlocked(
                    "svc:ext",
                    part_flac,
                    final_flac.clone(),
                    format!("audio/{hash}.flac"),
                    "flac".into(),
                    hash.clone(),
                    9,
                    summary("Ext"),
                    None,
                    None,
                    None,
                    cache.generation(),
                    &CancellationToken::new(),
                    false,
                )
                .unwrap()
        );
        assert!(final_flac.is_file());

        let part_mp3 = root.join(format!("audio/{hash}.mp3.part"));
        let final_mp3 = root.join(format!("audio/{hash}.mp3"));
        fs::write(&part_mp3, b"mp3-data").unwrap();
        assert!(
            cache
                .commit_audio_unlocked(
                    "svc:ext",
                    part_mp3,
                    final_mp3.clone(),
                    format!("audio/{hash}.mp3"),
                    "mp3".into(),
                    hash,
                    8,
                    summary("Ext"),
                    None,
                    None,
                    None,
                    cache.generation(),
                    &CancellationToken::new(),
                    false,
                )
                .unwrap()
        );
        assert!(final_mp3.is_file());
        assert!(
            !final_flac.exists(),
            "old extension file must be cleaned up"
        );
    }

    #[test]
    fn delete_unselected_files_does_not_report_removed_for_missing_files() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open(
            root.clone(),
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        let state = OfflineStateFile::default();
        assert!(
            !cache.delete_unselected_files(&state, vec!["audio/does-not-exist.mp3".into()]),
            "missing file must not report removed_any = true"
        );
        fs::create_dir_all(root.join("covers")).unwrap();
        let orphan_cover = root.join("covers/orphan.img");
        fs::write(&orphan_cover, b"img").unwrap();
        assert!(cache.delete_unselected_files(&state, Vec::new()));
        assert!(!orphan_cover.exists());
    }

    #[tokio::test]
    async fn commit_streamed_track_aborts_when_revoked_mid_stream() {
        use futures::stream;
        use tokio::sync::Notify;

        let chunk_sent = Arc::new(Notify::new());
        let chunk_sent_route = Arc::clone(&chunk_sent);
        let send_second = Arc::new(Notify::new());
        let send_second_route = Arc::clone(&send_second);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/revoke",
            get(move || {
                let sent = Arc::clone(&chunk_sent_route);
                let next = Arc::clone(&send_second_route);
                async move {
                    let s = stream::unfold((0u8, sent, next), |(step, sent, next)| async move {
                        match step {
                            0 => {
                                sent.notify_one();
                                Some((Ok::<_, io::Error>(&b"abcd"[..]), (1, sent, next)))
                            }
                            1 => {
                                next.notified().await;
                                Some((Ok::<_, io::Error>(&b"efgh"[..]), (2, sent, next)))
                            }
                            _ => None,
                        }
                    });
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                        .body(Body::from_stream(s))
                        .unwrap()
                }
            }),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open(
            root.clone(),
            Uuid::new_v4(),
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:rev".into())],
                None,
                true,
                vec!["svc:rev".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/revoke"))
            .send()
            .await
            .unwrap();
        let cache_for_task = Arc::clone(&cache);
        let task = tokio::spawn(async move {
            cache_for_task
                .commit_streamed_track(
                    "svc:rev",
                    resp,
                    StreamedTrackPayload {
                        summary: summary("Revoke"),
                        preferred_ext: Some("mp3".into()),
                        cover_key: None,
                        cover_bytes: None,
                        lyrics: None,
                    },
                    cache_for_task.generation(),
                    &CancellationToken::new(),
                )
                .await
        });
        chunk_sent.notified().await;
        let audio_dir = root.join("audio");
        let part_prefix = format!("{}-", sha256_hex("svc:rev"));
        tokio_time::timeout(Duration::from_secs(2), async {
            loop {
                let found = fs::read_dir(&audio_dir).is_ok_and(|entries| {
                    entries.flatten().any(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        name.starts_with(&part_prefix) && name.ends_with(".part")
                    })
                });
                if found {
                    break;
                }
                tokio_time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect(".part file must be created before revoking");
        cache.mark_revoked_only();
        send_second.notify_one();
        let outcome = task.await.unwrap();
        assert!(
            outcome.is_err(),
            "revoking mid-stream must abort download, got {outcome:?}"
        );
        assert!(!cache.is_cached("svc:rev"));
        let leftovers: Vec<_> = fs::read_dir(root.join("audio"))
            .unwrap()
            .flatten()
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn purge_tombstone_with_valid_same_scope_state_recovers_clean_empty() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        fs::create_dir_all(root.join("audio")).unwrap();
        let audio_rel = format!("audio/{}.mp3", sha256_hex("svc:stale"));
        fs::write(root.join(&audio_rel), b"stale-audio").unwrap();
        let mut state = OfflineStateFile {
            account_scope: "scope-same".into(),
            ..OfflineStateFile::default()
        };
        state.tracks.insert(
            "svc:stale".into(),
            OfflineTrackEntry {
                track_key: "svc:stale".into(),
                rel_audio_path: audio_rel,
                ext: "mp3".into(),
                size_bytes: 11,
                summary: summary("Stale"),
                cover_key: None,
                cover_rel_path: None,
                lyrics: None,
                cached_at: 1,
            },
        );
        save_state_atomically(&root, &state).unwrap();
        fs::write(root.join(PURGE_TOMBSTONE_FILE), b"purge-pending\n").unwrap();

        let reopened = ServiceOfflineCache::open_scoped(
            root.clone(),
            Uuid::new_v4(),
            "scope-same".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        assert!(!reopened.is_revoked());
        assert!(!reopened.is_cached("svc:stale"));
        assert!(!root.exists());
    }

    #[test]
    fn closed_cache_revoke_and_purge_does_not_delete_replacement_root() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let library_id = Uuid::new_v4();
        let old_cache = ServiceOfflineCache::open_scoped(
            root.clone(),
            library_id,
            "scope-a".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        old_cache.cancel();

        // A replacement cache now owns `root`.
        let replacement = ServiceOfflineCache::open_scoped(
            root.clone(),
            library_id,
            "scope-a".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        fs::create_dir_all(root.join("audio")).unwrap();
        let marker = root.join("audio/replacement.mp3");
        fs::write(&marker, b"keep-me").unwrap();
        save_state_atomically(
            &root,
            &OfflineStateFile {
                account_scope: "scope-a".into(),
                ..OfflineStateFile::default()
            },
        )
        .unwrap();

        assert!(old_cache.revoke_and_purge().is_ok());
        assert!(old_cache.is_revoked());
        assert!(
            marker.is_file(),
            "closed handle must not delete replacement cache files"
        );
        assert!(!replacement.is_revoked());
    }

    #[tokio::test]
    async fn interleaved_account_reset_during_commit_does_not_resurrect_old_state() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open_scoped(
            root.clone(),
            Uuid::new_v4(),
            "alice".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        cache
            .set_rule(
                vec![("lib::track".into(), "svc:alice-1".into())],
                None,
                true,
                vec!["svc:alice-1".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let alice_gen = cache.generation();
        let hash = sha256_hex("svc:alice-1");
        fs::create_dir_all(root.join("audio")).unwrap();
        let part_path = root.join(format!("audio/{hash}.mp3.part"));
        let final_path = root.join(format!("audio/{hash}.mp3"));
        fs::write(&part_path, b"alice-audio").unwrap();

        let reset_gen = Arc::new(Mutex::new(None::<u64>));
        let reset_gen_hook = Arc::clone(&reset_gen);
        let cache_hook = Arc::clone(&cache);
        *lock(&cache.before_commit_writeback) = Some(Box::new(move || {
            let bob_gen = cache_hook.begin_reset_account_scope_in_memory("bob".into());
            *lock(&reset_gen_hook) = Some(bob_gen);
        }));

        let committed = cache
            .commit_audio_unlocked(
                "svc:alice-1",
                part_path,
                final_path,
                format!("audio/{hash}.mp3"),
                "mp3".into(),
                hash,
                11,
                summary("Alice Track"),
                None,
                None,
                None,
                alice_gen,
                &CancellationToken::new(),
                false,
            )
            .unwrap();
        assert!(!committed, "stale commit must be abandoned after reset");
        assert!(cache.is_revoked());
        assert_eq!(cache.account_scope(), "bob");
        assert!(cache.rules().is_empty());
        assert!(cache.catalog_snapshot().tracks.is_empty());

        let bob_gen = lock(&reset_gen).take().expect("reset hook must have run");
        cache
            .finish_reset_account_scope_async(bob_gen, "bob".into())
            .await
            .unwrap();
        assert!(!cache.is_revoked());
        assert_eq!(cache.account_scope(), "bob");
        assert!(cache.rules().is_empty());
        assert!(cache.catalog_snapshot().tracks.is_empty());
        assert!(!cache.is_cached("svc:alice-1"));
    }

    #[tokio::test]
    async fn concurrent_auth_rejection_during_reset_purge_keeps_cache_revoked() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("offline");
        let cache = ServiceOfflineCache::open_scoped(
            root,
            Uuid::new_v4(),
            "alice".into(),
            Arc::new(CountingBroadcaster::default()),
        );
        let reset_gen = cache.begin_reset_account_scope_in_memory("bob".into());
        let cache_hook = Arc::clone(&cache);
        *lock(&cache.after_reset_purge) = Some(Box::new(move || {
            let _ = cache_hook.revoke_in_memory_and_spawn_purge();
        }));
        let res = cache
            .finish_reset_account_scope_async(reset_gen, "bob".into())
            .await;
        assert!(
            res.is_err(),
            "superseded account reset must not succeed after concurrent revocation"
        );
        assert!(
            cache.is_revoked(),
            "concurrent 401 during reset purge must stay revoked"
        );
    }
}
