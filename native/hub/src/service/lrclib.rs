//! Lyrics from LRCLIB (https://lrclib.net), a free database of synced and plain lyrics that
//! needs no key. It looks a song up by its title, artist, album and length, and keeps what it
//! learned so a song is not asked for again.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, Result};
use futures::future::BoxFuture;
use lyric::lrc::parse_lrc;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio_util::sync::CancellationToken;

use crate::messages::{LyricContentLine, LyricContentLineSection};
use crate::service::online_lyrics::{
    self, ConsentCacheEpoch, LEGACY_LYRICS_FILE, ONLINE_LYRICS_FOLDER, cache_root,
    kept_lyrics_folder,
};
use crate::service::registry::Clock;
use crate::service::store::{
    create_private_dir, remove_dir_all_best_effort, write_private_atomically,
    write_private_atomically_with_sync,
};

/// Where LRCLIB answers.
const BASE_URL: &str = "https://lrclib.net";

/// How long the database may take to answer before the lookup gives up.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How long establishing a TCP/TLS connection to LRCLIB may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Maximum response body size read from LRCLIB before aborting (512 KiB).
pub(crate) const MAX_RESPONSE_BYTES: usize = 512 * 1024;

/// How far a result's length may be from the song's, in seconds.
const DURATION_TOLERANCE: f64 = 2.0;

/// How long cached synced or plain lyrics remain fresh before revalidating (30 days).
pub(crate) const LYRICS_TTL_SECONDS: u64 = 30 * 24 * 60 * 60;

/// How long cached instrumental results remain fresh before revalidating (7 days).
pub(crate) const INSTRUMENTAL_TTL_SECONDS: u64 = 7 * 24 * 60 * 60;

/// How long a song LRCLIB had nothing for waits before it is asked about again (24 hours).
pub(crate) const MISS_RETRY_SECONDS: u64 = 24 * 60 * 60;

/// How many cache entries are kept on disk; least recently accessed go first.
pub(crate) const MAX_KEPT: usize = 5000;

/// Maximum total byte size of cache entry files on disk (32 MiB).
pub(crate) const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;

/// Maximum number of entries kept in the bounded in-memory LRU hot cache.
pub(crate) const MEMORY_CACHE_CAPACITY: usize = 256;

/// Minimum elapsed time before refreshing `accessed_at` on disk for a cache hit (1 hour).
pub(crate) const ACCESS_TOUCH_INTERVAL_SECONDS: u64 = 60 * 60;

/// On-disk format version for individual sharded lyrics cache entries.
const CACHE_ENTRY_FORMAT: u32 = 2;

/// Legacy monolithic `ListStore` format version.
const LEGACY_CACHE_FORMAT: u32 = 1;

/// Subdirectory inside `<cache_dir>/online-lyrics/` holding sharded entry files.
const ENTRIES_DIR: &str = "entries";

/// Stamp file inside `<cache_dir>/online-lyrics/` linking cached entries to `consent.json`'s
/// `cache_epoch` so cross-path clears/resets purge stale platform caches on recovery.
const EPOCH_FILE: &str = "epoch.json";

/// On-disk format version for `epoch.json`.
const CACHE_EPOCH_FORMAT: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheEpochStamp {
    version: u32,
    epoch: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CacheEpochStampState {
    Valid(String),
    Missing,
    Invalid,
}

fn managed_cache_target<'a>(
    config_dir: &'a Path,
    cache_dir: &'a Path,
) -> (&'a Path, &'static [&'static str]) {
    if cache_dir == config_dir.join("cache") {
        (config_dir, &["cache", ONLINE_LYRICS_FOLDER])
    } else {
        (cache_dir, &[ONLINE_LYRICS_FOLDER])
    }
}

/// Validates every segment in `parents` beneath `base` using `symlink_metadata`.
/// Returns `Ok(false)` if any segment does not exist, `Ok(true)` if the entire chain exists and
/// every segment is a real directory, and `Err(InvalidInput)` if any segment is a symlink or
/// non-directory.
fn validate_managed_dir_chain(base: &Path, parents: &[&str]) -> std::io::Result<bool> {
    let mut cur = base.to_path_buf();
    for segment in parents {
        cur.push(segment);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(std::io::Error::new(
                    ErrorKind::InvalidInput,
                    format!(
                        "refusing to traverse symlinked cache directory {}",
                        cur.display()
                    ),
                ));
            }
            Ok(meta) if !meta.file_type().is_dir() => {
                return Err(std::io::Error::new(
                    ErrorKind::InvalidInput,
                    format!("expected managed cache directory {}", cur.display()),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn epoch_file_path(cache_dir: &Path) -> PathBuf {
    cache_root(cache_dir).join(EPOCH_FILE)
}

fn read_cache_epoch_stamp(
    config_dir: &Path,
    cache_dir: &Path,
) -> std::io::Result<CacheEpochStampState> {
    let (base, parents) = managed_cache_target(config_dir, cache_dir);
    if !validate_managed_dir_chain(base, parents)? {
        return Ok(CacheEpochStampState::Missing);
    }

    let path = epoch_file_path(cache_dir);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!("invalid cache epoch stamp {}", path.display()),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(CacheEpochStampState::Missing);
        }
        Err(error) => return Err(error),
    }

    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(CacheEpochStampState::Missing);
        }
        Err(error) => return Err(error),
    };
    match serde_json::from_slice::<CacheEpochStamp>(&bytes) {
        Ok(stamp) if stamp.version == CACHE_EPOCH_FORMAT && !stamp.epoch.trim().is_empty() => {
            Ok(CacheEpochStampState::Valid(stamp.epoch))
        }
        Ok(_) => {
            emit_warn("Ignored invalid online lyrics cache epoch stamp");
            Ok(CacheEpochStampState::Invalid)
        }
        Err(error) => {
            emit_warn(&format!(
                "Ignored corrupt online lyrics cache epoch stamp: invalid JSON ({:?}) at line {} column {}",
                error.classify(),
                error.line(),
                error.column()
            ));
            Ok(CacheEpochStampState::Invalid)
        }
    }
}

fn write_cache_epoch_stamp(
    config_dir: &Path,
    cache_dir: &Path,
    epoch: &str,
) -> std::io::Result<()> {
    let (base, parents) = managed_cache_target(config_dir, cache_dir);
    let _ = validate_managed_dir_chain(base, parents)?;
    let root = cache_root(cache_dir);
    let path = epoch_file_path(cache_dir);
    fs::create_dir_all(cache_dir)?;
    match fs::symlink_metadata(&root) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "refusing to traverse symlinked cache directory {}",
                    root.display()
                ),
            ));
        }
        Ok(meta) if !meta.file_type().is_dir() => {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!("expected managed cache directory {}", root.display()),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => create_private_dir(&root)?,
        Err(error) => return Err(error),
    }
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!("invalid cache epoch stamp {}", path.display()),
            ));
        }
        Ok(_) | Err(_) => {}
    }
    let bytes = serde_json::to_vec(&CacheEpochStamp {
        version: CACHE_EPOCH_FORMAT,
        epoch: epoch.to_owned(),
    })?;
    write_private_atomically(&path, &bytes)
}

fn entries_dir_exists(config_dir: &Path, cache_dir: &Path) -> std::io::Result<bool> {
    let (base, parents) = managed_cache_target(config_dir, cache_dir);
    if !validate_managed_dir_chain(base, parents)? {
        return Ok(false);
    }
    match fs::symlink_metadata(entries_dir(cache_dir)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Opaque per-session counter used to correlate lyrics lookup log lines without logging any
/// identifying track metadata.
static NEXT_LOOKUP_ID: AtomicU64 = AtomicU64::new(1);

/// What the database answered a request with.
pub(crate) struct HttpAnswer {
    pub(crate) status: u16,
    pub(crate) body: String,
    /// The seconds a `Retry-After` header asked to wait, when it gave a number.
    pub(crate) retry_after: Option<u64>,
}

/// Which LRCLIB HTTP endpoint a request targeted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Endpoint {
    Get,
    Search,
}

impl Endpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Get => "/api/get",
            Self::Search => "/api/search",
        }
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.path())
    }
}

/// Which stage of an LRCLIB request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Send,
    Body,
    Status,
    Decode,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Body => "body",
            Self::Status => "status",
            Self::Decode => "decode",
        }
    }
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Coarse category of an LRCLIB lookup failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureKind {
    Timeout,
    Connect,
    Transport,
    Status,
    RateLimited,
    Decode,
}

impl FailureKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Connect => "connect",
            Self::Transport => "transport",
            Self::Status => "status",
            Self::RateLimited => "rate_limited",
            Self::Decode => "decode",
        }
    }
}

impl fmt::Display for FailureKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A failure while sending a request to LRCLIB or reading its response body, stripped of the
/// request URL so query parameters are never carried into errors or logs.
#[derive(Debug)]
struct TransportError {
    phase: Phase,
    kind: FailureKind,
    cause: String,
}

impl TransportError {
    fn from_reqwest(phase: Phase, error: reqwest::Error) -> Self {
        let kind = classify_reqwest(&error);
        let sanitized = error.without_url();
        let cause = format_error_chain(&sanitized);
        Self { phase, kind, cause }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "phase={} kind={} cause={}",
            self.phase, self.kind, self.cause
        )
    }
}

impl std::error::Error for TransportError {}

/// Secret-free diagnostic details for a failed LRCLIB lookup.
#[derive(Debug)]
struct LookupError {
    endpoint: Endpoint,
    phase: Phase,
    elapsed: Duration,
    kind: FailureKind,
    cause: String,
    /// How long LRCLIB asked to wait before another lookup, on HTTP 429.
    retry_after: Option<Duration>,
}

impl LookupError {
    fn from_transport(endpoint: Endpoint, elapsed: Duration, error: anyhow::Error) -> Self {
        if let Some(transport) = error.downcast_ref::<TransportError>() {
            Self {
                endpoint,
                phase: transport.phase,
                elapsed,
                kind: transport.kind,
                cause: transport.cause.clone(),
                retry_after: None,
            }
        } else {
            Self {
                endpoint,
                phase: Phase::Send,
                elapsed,
                kind: FailureKind::Transport,
                cause: sanitize_urls(&format!("{error:#}")),
                retry_after: None,
            }
        }
    }

    fn from_status(endpoint: Endpoint, elapsed: Duration, answer: &HttpAnswer) -> Self {
        if answer.status == 429 {
            let wait = answer
                .retry_after
                .map_or(DEFAULT_RETRY_AFTER, Duration::from_secs)
                .min(MAX_RETRY_AFTER);
            let cause = match answer.retry_after {
                Some(raw) if raw == wait.as_secs() => {
                    format!("HTTP 429 (Retry-After: {}s)", wait.as_secs())
                }
                Some(raw) => format!(
                    "HTTP 429 (Retry-After: {raw}s, clamped to {}s)",
                    wait.as_secs()
                ),
                None => format!("HTTP 429 (default Retry-After: {}s)", wait.as_secs()),
            };
            Self {
                endpoint,
                phase: Phase::Status,
                elapsed,
                kind: FailureKind::RateLimited,
                cause,
                retry_after: Some(wait),
            }
        } else {
            Self {
                endpoint,
                phase: Phase::Status,
                elapsed,
                kind: FailureKind::Status,
                cause: format!("HTTP {}", answer.status),
                retry_after: None,
            }
        }
    }

    fn from_decode(endpoint: Endpoint, elapsed: Duration, error: serde_json::Error) -> Self {
        Self {
            endpoint,
            phase: Phase::Decode,
            elapsed,
            kind: FailureKind::Decode,
            cause: format!(
                "invalid JSON ({:?}) at line {} column {}",
                error.classify(),
                error.line(),
                error.column()
            ),
            retry_after: None,
        }
    }
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cause = single_line(&self.cause);
        write!(
            f,
            "endpoint={} phase={} kind={} elapsed_ms={} cause={cause}",
            self.endpoint,
            self.phase,
            self.kind,
            self.elapsed.as_millis(),
        )
    }
}

/// Collapses a diagnostic string onto a single safe log line by stripping ANSI CSI escape
/// sequences and replacing control characters (CR/LF, ESC, C0/C1) with spaces.
fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for seq in chars.by_ref() {
                if ('@'..='~').contains(&seq) {
                    break;
                }
            }
            continue;
        }
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

impl std::error::Error for LookupError {}

/// How long to wait when a refusal names no time, and the longest wait obeyed.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);

/// Sends the lookups. A transport that cannot reach the database fails; any status it did
/// reach it with is an answer.
pub(crate) trait LrclibHttp: Send + Sync {
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>>;
}

/// The lookups sent over the network.
struct ReqwestLrclib {
    http: reqwest::Client,
}

static SHARED_LRCLIB_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

impl ReqwestLrclib {
    fn new() -> Self {
        let http = SHARED_LRCLIB_CLIENT
            .get_or_init(|| {
                reqwest::Client::builder()
                    .user_agent(Self::user_agent())
                    .connect_timeout(CONNECT_TIMEOUT)
                    .timeout(TIMEOUT)
                    .build()
                    .unwrap_or_default()
            })
            .clone();
        Self::with_client(http)
    }

    #[cfg(test)]
    fn for_test(timeout: Duration) -> Self {
        Self::with_client(
            reqwest::Client::builder()
                .user_agent(Self::user_agent())
                .connect_timeout(CONNECT_TIMEOUT.min(timeout))
                .timeout(timeout)
                .no_proxy()
                .build()
                .unwrap(),
        )
    }

    fn with_client(http: reqwest::Client) -> Self {
        Self { http }
    }

    fn user_agent() -> String {
        format!(
            "Rune/{} (https://github.com/losses/rune)",
            env!("CARGO_PKG_VERSION")
        )
    }
}

impl LrclibHttp for ReqwestLrclib {
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
        Box::pin(async move {
            let mut response = self
                .http
                .get(url)
                .send()
                .await
                .map_err(|error| TransportError::from_reqwest(Phase::Send, error))?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse().ok());
            if let Some(len) = response.content_length()
                && len > MAX_RESPONSE_BYTES as u64
            {
                return Err(TransportError {
                    phase: Phase::Body,
                    kind: FailureKind::Transport,
                    cause: format!("response body exceeded {MAX_RESPONSE_BYTES} bytes"),
                }
                .into());
            }
            let mut buf = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| TransportError::from_reqwest(Phase::Body, error))?
            {
                if buf.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                    return Err(TransportError {
                        phase: Phase::Body,
                        kind: FailureKind::Transport,
                        cause: format!("response body exceeded {MAX_RESPONSE_BYTES} bytes"),
                    }
                    .into());
                }
                buf.extend_from_slice(&chunk);
            }
            let body = String::from_utf8(buf).map_err(|_| TransportError {
                phase: Phase::Body,
                kind: FailureKind::Transport,
                cause: "response body is not valid UTF-8".into(),
            })?;
            Ok(HttpAnswer {
                status,
                body,
                retry_after,
            })
        })
    }
}

fn classify_reqwest(error: &reqwest::Error) -> FailureKind {
    if error.is_timeout() {
        FailureKind::Timeout
    } else if error.is_connect() {
        FailureKind::Connect
    } else {
        FailureKind::Transport
    }
}

/// Joins an error and its `source()` chain into a single diagnostic line and redacts any URL.
fn format_error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![error.to_string()];
    let mut current = error.source();
    while let Some(source) = current {
        let text = source.to_string();
        if !text.is_empty() && parts.last().map(String::as_str) != Some(text.as_str()) {
            parts.push(text);
        }
        current = source.source();
    }
    sanitize_urls(&parts.join(": "))
}

/// Strips any `http://...`, `https://...`, or scheme-less host/path+query URL token from an error
/// string so query parameters (which carry the song title, artist and album) can never appear in
/// logs.
fn sanitize_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut start = 0;
    for (idx, ch) in input.char_indices() {
        if is_url_delimiter(ch) {
            push_sanitized_token(&mut out, &input[start..idx]);
            out.push(ch);
            start = idx + ch.len_utf8();
        }
    }
    push_sanitized_token(&mut out, &input[start..]);
    out
}

fn is_url_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '(' | ')' | '[' | ']' | '"' | '\'' | ',')
}

fn push_sanitized_token(out: &mut String, token: &str) {
    if token.contains("http://") || token.contains("https://") {
        let mut rest = token;
        while let Some(pos) = find_url_start(rest) {
            out.push_str(&rest[..pos]);
            out.push_str("<redacted-url>");
            rest = "";
        }
        out.push_str(rest);
        return;
    }
    // Also redact scheme-less host/path+query tokens (e.g. `lrclib.net/api/get?track_name=...`).
    if let Some(query_pos) = token.find('?')
        && token[..query_pos].contains('/')
        && token[query_pos + 1..].contains('=')
    {
        out.push_str("<redacted-url>");
        return;
    }
    out.push_str(token);
}

fn find_url_start(text: &str) -> Option<usize> {
    match (text.find("http://"), text.find("https://")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Where lyrics are looked up: the database at `base_url`, asked through `http`. A node is made
/// with LRCLIB itself, reached over the network; a test makes one with a database of its own.
#[derive(Clone)]
pub(crate) struct Lrclib {
    http: Arc<dyn LrclibHttp>,
    base_url: String,
}

impl Lrclib {
    pub(crate) fn new(http: Arc<dyn LrclibHttp>, base_url: impl Into<String>) -> Self {
        Self {
            http,
            base_url: base_url.into(),
        }
    }
}

impl Default for Lrclib {
    /// LRCLIB itself.
    fn default() -> Self {
        Self::new(Arc::new(ReqwestLrclib::new()), BASE_URL)
    }
}

impl fmt::Debug for Lrclib {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lrclib")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// The song to find lyrics for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SongQuery {
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) album: Option<String>,
    pub(crate) duration: Option<Duration>,
}

impl SongQuery {
    /// Whether this query has enough metadata to ask LRCLIB.
    pub(crate) fn is_usable(&self) -> bool {
        !self.title.trim().is_empty() && !self.artist.trim().is_empty()
    }

    /// The album name LRCLIB is asked with: trimmed, and `None` when missing or only whitespace.
    fn trimmed_album(&self) -> Option<&str> {
        self.album
            .as_deref()
            .map(str::trim)
            .filter(|album| !album.is_empty())
    }

    /// A stable cache key for the song's normalised facts, so equivalent metadata across local,
    /// Subsonic, and Apple Music libraries shares one kept answer and edited tags miss the old
    /// entry.
    pub(crate) fn cache_key(&self) -> String {
        let title = normalised(&self.title);
        let artist = normalised(&self.artist);
        let album = self.album.as_deref().map(normalised).unwrap_or_default();
        let duration = self
            .duration
            .filter(|duration| duration.as_secs_f64() > 0.0)
            .map(|duration| (duration.as_secs_f64().round() as u64).to_string())
            .unwrap_or_default();
        serde_json::to_string(&(title, artist, album, duration)).unwrap_or_default()
    }
}

/// The lyrics LRCLIB has for a song.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Lyrics {
    /// LRC text with a time before each line.
    Synced(String),
    /// Lines without times.
    Plain(String),
    /// The song has no words.
    Instrumental,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    track_name: Option<String>,
    #[serde(default)]
    artist_name: Option<String>,
    #[serde(default)]
    album_name: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

impl Record {
    /// The lyrics it holds, the synced ones first.
    fn lyrics(self) -> Option<Lyrics> {
        if self.instrumental {
            return Some(Lyrics::Instrumental);
        }
        let present = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        present(self.synced_lyrics)
            .map(Lyrics::Synced)
            .or_else(|| present(self.plain_lyrics).map(Lyrics::Plain))
    }

    /// Whether the record is for a song titled `title`, as titles are compared.
    fn titled(&self, title: &str) -> bool {
        self.track_name
            .as_deref()
            .is_some_and(|found| normalised(found) == normalised(title))
    }

    /// Three-level artist preference: `2` exact match, `1` absent, `0` mismatch.
    fn artist_rank(&self, artist: &str) -> u8 {
        match self.artist_name.as_deref() {
            Some(found) if normalised(found) == normalised(artist) => 2,
            None => 1,
            Some(_) => 0,
        }
    }

    /// Whether both the record and query have an album name and they match.
    fn album_matches(&self, wanted: Option<&str>) -> bool {
        let Some(wanted) = wanted else {
            return false;
        };
        self.album_name
            .as_deref()
            .is_some_and(|found| normalised(found) == normalised(wanted))
    }

    /// Whether the record is as long as a song of `wanted` length, as far as it is known. A
    /// record without a length is not, for a song whose length is known.
    fn near(&self, wanted: Option<Duration>) -> bool {
        match (wanted, self.duration) {
            (Some(wanted), Some(found)) => {
                (found - wanted.as_secs_f64()).abs() <= DURATION_TOLERANCE
            }
            (Some(_), None) => false,
            (None, _) => true,
        }
    }
}

fn lyrics_kind_rank(lyrics: &Lyrics) -> u8 {
    match lyrics {
        Lyrics::Synced(_) => 2,
        Lyrics::Plain(_) => 1,
        Lyrics::Instrumental => 0,
    }
}

/// A title as titles are compared: without surrounding spaces, in lower case.
fn normalised(title: &str) -> String {
    title.trim().to_lowercase()
}

fn encoded(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn get_url(base_url: &str, song: &SongQuery) -> String {
    let mut url = format!(
        "{base_url}/api/get?track_name={}&artist_name={}",
        encoded(song.title.trim()),
        encoded(song.artist.trim())
    );
    if let Some(album) = song.trimmed_album() {
        url.push_str(&format!("&album_name={}", encoded(album)));
    }
    if let Some(duration) = song
        .duration
        .filter(|duration| duration.as_secs_f64() > 0.0)
    {
        url.push_str(&format!(
            "&duration={}",
            duration.as_secs_f64().round() as u64
        ));
    }
    url
}

fn search_url(base_url: &str, song: &SongQuery) -> String {
    format!(
        "{base_url}/api/search?track_name={}&artist_name={}",
        encoded(song.title.trim()),
        encoded(song.artist.trim())
    )
}

async fn request_endpoint(
    lrclib: &Lrclib,
    endpoint: Endpoint,
    url: &str,
) -> std::result::Result<(HttpAnswer, Instant), LookupError> {
    let started = Instant::now();
    match lrclib.http.get(url).await {
        Ok(answer) => Ok((answer, started)),
        Err(error) => Err(LookupError::from_transport(
            endpoint,
            started.elapsed(),
            error,
        )),
    }
}

/// Looks the song up: by its exact facts first, and when the database has no such song and
/// the song's length is known, in its search for the first result of the same title and
/// length that has lyrics. `Ok(None)` is an answer that the database has none, which a song
/// without a title or artist gets without asking; an error is a failure to ask, which says
/// nothing about the song.
async fn find_cancellable(
    lrclib: &Lrclib,
    song: &SongQuery,
    cancel: &CancellationToken,
) -> std::result::Result<Option<Lyrics>, LookupError> {
    if song.title.trim().is_empty() || song.artist.trim().is_empty() {
        return Ok(None);
    }
    if cancel.is_cancelled() {
        return Err(LookupError {
            endpoint: Endpoint::Get,
            phase: Phase::Send,
            elapsed: Duration::ZERO,
            kind: FailureKind::Transport,
            cause: "cancelled".into(),
            retry_after: None,
        });
    }
    let get_endpoint_url = get_url(&lrclib.base_url, song);
    let (answer, started) = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Err(LookupError {
                endpoint: Endpoint::Get,
                phase: Phase::Send,
                elapsed: Duration::ZERO,
                kind: FailureKind::Transport,
                cause: "cancelled".into(),
                retry_after: None,
            });
        }
        res = request_endpoint(lrclib, Endpoint::Get, &get_endpoint_url) => res?,
    };
    match answer.status {
        200 => {
            let record: Record = serde_json::from_str(&answer.body).map_err(|error| {
                LookupError::from_decode(Endpoint::Get, started.elapsed(), error)
            })?;
            return Ok(record.lyrics());
        }
        // The database does not know the song, or does not take the question.
        400 | 404 => {}
        _ => {
            return Err(LookupError::from_status(
                Endpoint::Get,
                started.elapsed(),
                &answer,
            ));
        }
    }
    // Without a length, a result cannot be told from another song's of the same title.
    if song.duration.is_none() {
        return Ok(None);
    }
    if cancel.is_cancelled() {
        return Err(LookupError {
            endpoint: Endpoint::Search,
            phase: Phase::Send,
            elapsed: Duration::ZERO,
            kind: FailureKind::Transport,
            cause: "cancelled".into(),
            retry_after: None,
        });
    }
    let search_endpoint_url = search_url(&lrclib.base_url, song);
    let (answer, started) = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Err(LookupError {
                endpoint: Endpoint::Search,
                phase: Phase::Send,
                elapsed: Duration::ZERO,
                kind: FailureKind::Transport,
                cause: "cancelled".into(),
                retry_after: None,
            });
        }
        res = request_endpoint(
            lrclib,
            Endpoint::Search,
            &search_endpoint_url,
        ) => res?,
    };
    match answer.status {
        200 => {}
        400 => return Ok(None),
        _ => {
            return Err(LookupError::from_status(
                Endpoint::Search,
                started.elapsed(),
                &answer,
            ));
        }
    }
    let records: Vec<Record> = serde_json::from_str(&answer.body)
        .map_err(|error| LookupError::from_decode(Endpoint::Search, started.elapsed(), error))?;
    let wanted_album = song.trimmed_album();
    let mut best: Option<((u8, u8, bool), Lyrics)> = None;
    for record in records {
        if !record.titled(&song.title) || !record.near(song.duration) {
            continue;
        }
        let artist_rank = record.artist_rank(&song.artist);
        let album_match = record.album_matches(wanted_album);
        let Some(lyrics) = record.lyrics() else {
            continue;
        };
        let score = (artist_rank, lyrics_kind_rank(&lyrics), album_match);
        // Strictly greater preserves LRCLIB's original response order on ties.
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, lyrics));
        }
    }
    Ok(best.map(|(_, lyrics)| lyrics))
}

#[cfg(test)]
async fn find(
    lrclib: &Lrclib,
    song: &SongQuery,
) -> std::result::Result<Option<Lyrics>, LookupError> {
    find_cancellable(lrclib, song, &CancellationToken::new()).await
}

fn format_failure_log(lookup_id: u64, song: &SongQuery, error: &LookupError) -> String {
    let has_album = song.trimmed_album().is_some();
    let has_duration = song.duration.is_some();
    let cause = single_line(&error.cause);
    format!(
        "Lyrics lookup #{lookup_id} failed: endpoint={} phase={} kind={} elapsed_ms={} has_album={has_album} has_duration={has_duration} cause={cause}",
        error.endpoint,
        error.phase,
        error.kind,
        error.elapsed.as_millis(),
    )
}

fn format_held_log(lookup_id: u64, remaining: Duration, song: &SongQuery) -> String {
    let has_album = song.trimmed_album().is_some();
    let has_duration = song.duration.is_some();
    let remaining_s = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
    format!(
        "Lyrics lookup #{lookup_id} skipped: rate-limit hold active, remaining_s={remaining_s} has_album={has_album} has_duration={has_duration}"
    )
}

fn emit_warn(message: &str) {
    log::warn!("{message}");
    #[cfg(test)]
    test_log::record("WARN", message);
}

fn emit_info(message: &str) {
    log::info!("{message}");
    #[cfg(test)]
    test_log::record("INFO", message);
}

/// Summary of what is currently stored in the sharded online lyrics disk cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OnlineLyricsCacheStats {
    /// Cached entries containing synced or plain lyrics.
    pub(crate) cached_tracks: u64,
    /// All valid entries on disk (including instrumental and negative cache misses).
    pub(crate) cache_entries: u64,
    /// Total byte size of valid entry files on disk.
    pub(crate) cache_size_bytes: u64,
}

/// On-disk representation of a single sharded cache entry.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct DiskEntry {
    version: u32,
    key: String,
    lyrics: Option<Lyrics>,
    fetched_at: u64,
    accessed_at: u64,
}

/// Legacy monolithic `Kept` entry stored inside `lyrics.json`.
#[derive(Clone, Debug, Deserialize)]
struct LegacyKept {
    lyrics: Option<Lyrics>,
    at: u64,
}

/// Legacy monolithic `ListStore` envelope.
#[derive(Deserialize)]
struct LegacyEnvelope {
    version: u32,
    #[serde(default)]
    value: HashMap<String, LegacyKept>,
}

/// Memory hot-cache entry paired with a monotonic LRU access sequence number.
#[derive(Clone, Debug)]
struct MemoryEntry {
    entry: DiskEntry,
    seq: u64,
}

/// Bounded LRU in-memory hot cache for sharded online lyrics entries.
struct LyricsCache {
    capacity: usize,
    entries: Mutex<HashMap<String, MemoryEntry>>,
}

impl Default for LyricsCache {
    fn default() -> Self {
        Self::with_capacity(MEMORY_CACHE_CAPACITY)
    }
}

/// What a cache knows about a song at a given timestamp.
enum Known {
    Lyrics {
        lyrics: Lyrics,
        accessed_at: u64,
    },
    /// Stale synced or plain lyrics that can still be served if a refresh fails or is rate-limited.
    StaleLyrics(Lyrics),
    /// The database had none, lately.
    Missing,
    /// Nothing, or an expired instrumental/miss entry.
    Unknown,
}

impl LyricsCache {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, MemoryEntry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn classify(entry: &DiskEntry, now: u64) -> Known {
        let age = now.saturating_sub(entry.fetched_at);
        match &entry.lyrics {
            Some(lyrics @ (Lyrics::Synced(_) | Lyrics::Plain(_))) => {
                if age < LYRICS_TTL_SECONDS {
                    Known::Lyrics {
                        lyrics: lyrics.clone(),
                        accessed_at: entry.accessed_at,
                    }
                } else {
                    Known::StaleLyrics(lyrics.clone())
                }
            }
            Some(Lyrics::Instrumental) => {
                if age < INSTRUMENTAL_TTL_SECONDS {
                    Known::Lyrics {
                        lyrics: Lyrics::Instrumental,
                        accessed_at: entry.accessed_at,
                    }
                } else {
                    Known::Unknown
                }
            }
            None => {
                if age < MISS_RETRY_SECONDS {
                    Known::Missing
                } else {
                    Known::Unknown
                }
            }
        }
    }

    fn known(&self, id: &str, now: u64) -> Known {
        let mut entries = self.entries();
        let next_seq = entries
            .values()
            .map(|e| e.seq)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let Some(item) = entries.get_mut(id) else {
            return Known::Unknown;
        };
        item.seq = next_seq;
        Self::classify(&item.entry, now)
    }

    /// Inserts or replaces an entry in the bounded LRU hot cache.
    fn put(&self, entry: DiskEntry) {
        let mut entries = self.entries();
        let next_seq = entries
            .values()
            .map(|e| e.seq)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let key = entry.key.clone();
        entries.insert(
            key,
            MemoryEntry {
                entry,
                seq: next_seq,
            },
        );
        while entries.len() > self.capacity {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, item)| item.seq)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            entries.remove(&oldest);
        }
    }

    /// Inserts an entry read from disk unless memory already holds a strictly newer version.
    fn put_if_not_older(&self, entry: DiskEntry) {
        let mut entries = self.entries();
        if let Some(existing) = entries.get(&entry.key)
            && (existing.entry.fetched_at > entry.fetched_at
                || (existing.entry.fetched_at == entry.fetched_at
                    && existing.entry.accessed_at > entry.accessed_at))
        {
            return;
        }
        let next_seq = entries
            .values()
            .map(|e| e.seq)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let key = entry.key.clone();
        entries.insert(
            key,
            MemoryEntry {
                entry,
                seq: next_seq,
            },
        );
        while entries.len() > self.capacity {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, item)| item.seq)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            entries.remove(&oldest);
        }
    }

    /// Updates `accessed_at` for an in-memory entry if present.
    fn touch(&self, id: &str, now: u64) {
        let mut entries = self.entries();
        if let Some(item) = entries.get_mut(id) {
            item.entry.accessed_at = now;
        }
    }

    /// Drops every kept answer in memory.
    fn clear(&self) {
        self.entries().clear();
    }
}

/// Limits controlling disk cache eviction.
#[derive(Clone, Copy, Debug)]
struct CacheLimits {
    max_entries: usize,
    max_bytes: u64,
}

impl Default for CacheLimits {
    fn default() -> Self {
        Self {
            max_entries: MAX_KEPT,
            max_bytes: MAX_CACHE_BYTES,
        }
    }
}

fn entries_dir(cache_dir: &Path) -> PathBuf {
    cache_root(cache_dir).join(ENTRIES_DIR)
}

pub(crate) fn cache_entry_path(cache_dir: &Path, key: &str) -> PathBuf {
    let hex = blake3::hash(key.as_bytes()).to_hex();
    let hex = hex.as_str();
    entries_dir(cache_dir)
        .join(&hex[..2])
        .join(format!("{hex}.json"))
}

fn is_valid_entry(entry: &DiskEntry, expected_key: &str) -> bool {
    entry.version == CACHE_ENTRY_FORMAT && entry.key == expected_key
}

fn is_entry_expired(entry: &DiskEntry, now: u64) -> bool {
    matches!(LyricsCache::classify(entry, now), Known::Unknown)
}

/// Cached approximate disk usage counters updated O(1) on writes and reconciled on full scans.
#[derive(Default)]
struct CacheUsage {
    initialized: AtomicBool,
    entries: AtomicUsize,
    bytes: AtomicU64,
    #[cfg(test)]
    scan_count: AtomicU64,
}

impl CacheUsage {
    fn set_exact(&self, entries: usize, bytes: u64) {
        self.entries.store(entries, Ordering::Release);
        self.bytes.store(bytes, Ordering::Release);
        self.initialized.store(true, Ordering::Release);
    }

    fn record_write(&self, new_size: u64, previous_size: Option<u64>) {
        if !self.initialized.load(Ordering::Acquire) {
            return;
        }
        match previous_size {
            Some(old) => {
                if new_size >= old {
                    self.bytes.fetch_add(new_size - old, Ordering::AcqRel);
                } else {
                    self.bytes.fetch_sub(old - new_size, Ordering::AcqRel);
                }
            }
            None => {
                self.entries.fetch_add(1, Ordering::AcqRel);
                self.bytes.fetch_add(new_size, Ordering::AcqRel);
            }
        }
    }

    fn needs_eviction(&self, limits: CacheLimits) -> bool {
        !self.initialized.load(Ordering::Acquire)
            || self.entries.load(Ordering::Acquire) > limits.max_entries
            || self.bytes.load(Ordering::Acquire) > limits.max_bytes
    }

    fn record_scan(&self) {
        #[cfg(test)]
        self.scan_count.fetch_add(1, Ordering::Relaxed);
    }
}

fn ensure_real_dir_if_exists(path: &Path) -> std::io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!(
                "refusing to traverse symlinked cache directory {}",
                path.display()
            ),
        )),
        Ok(meta) if !meta.file_type().is_dir() => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("expected cache directory {}", path.display()),
        )),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn ensure_real_entry_file_if_exists(path: &Path) -> std::io::Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!("invalid cache entry path {}", path.display()),
            ))
        }
        Ok(meta) => Ok(Some(meta.len())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn validate_entry_path_chain(
    config_dir: &Path,
    cache_dir: &Path,
    entry_path: &Path,
) -> std::io::Result<Option<u64>> {
    let (base, parents) = managed_cache_target(config_dir, cache_dir);
    let _ = validate_managed_dir_chain(base, parents)?;
    let _ = ensure_real_dir_if_exists(&entries_dir(cache_dir))?;
    let shard = entry_path
        .parent()
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "entry path has no parent"))?;
    let _ = ensure_real_dir_if_exists(shard)?;
    ensure_real_entry_file_if_exists(entry_path)
}

/// Writes an entry atomically and returns `(path, new_size_bytes, previous_size_bytes)`.
/// When `expected_epoch` is `Some` and `epoch.json` does not yet exist, writes the epoch stamp
/// first so a crash can never leave unstamped cache entries behind.
fn write_entry_file(
    config_dir: &Path,
    cache_dir: &Path,
    entry: &DiskEntry,
    expected_epoch: Option<&str>,
) -> std::io::Result<(PathBuf, u64, Option<u64>)> {
    let root = cache_root(cache_dir);
    let entries = entries_dir(cache_dir);
    let path = cache_entry_path(cache_dir, &entry.key);
    let shard = path
        .parent()
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "entry path has no parent"))?;
    let previous_size = validate_entry_path_chain(config_dir, cache_dir, &path)?;
    fs::create_dir_all(cache_dir)?;
    create_private_dir(&root)?;
    if let Some(epoch) = expected_epoch {
        let stamp_path = epoch_file_path(cache_dir);
        match fs::symlink_metadata(&stamp_path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                write_cache_epoch_stamp(config_dir, cache_dir, epoch)?;
            }
            Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
                return Err(std::io::Error::new(
                    ErrorKind::InvalidInput,
                    format!("invalid cache epoch stamp {}", stamp_path.display()),
                ));
            }
            Ok(_) => {}
            Err(error) => return Err(error),
        }
    }
    create_private_dir(&entries)?;
    create_private_dir(shard)?;
    let bytes = serde_json::to_vec(entry)?;
    write_private_atomically_with_sync(&path, &bytes, false)?;
    Ok((path, bytes.len() as u64, previous_size))
}

enum ReadEntryOutcome {
    Found(DiskEntry),
    MissingOrInvalid,
    IoError(std::io::Error),
}

fn read_entry_file_outcome(path: &Path, expected_key: &str) -> ReadEntryOutcome {
    if let Some(shard) = path.parent() {
        if let Some(entries) = shard.parent() {
            match ensure_real_dir_if_exists(entries) {
                Ok(false) => return ReadEntryOutcome::MissingOrInvalid,
                Ok(true) => {}
                Err(error) => {
                    log::warn!("Refused to read cached online lyrics entry: {error}");
                    return ReadEntryOutcome::IoError(error);
                }
            }
        }
        match ensure_real_dir_if_exists(shard) {
            Ok(false) => return ReadEntryOutcome::MissingOrInvalid,
            Ok(true) => {}
            Err(error) => {
                log::warn!("Refused to read cached online lyrics entry: {error}");
                return ReadEntryOutcome::IoError(error);
            }
        }
    }
    match ensure_real_entry_file_if_exists(path) {
        Ok(None) => return ReadEntryOutcome::MissingOrInvalid,
        Ok(Some(_)) => {}
        Err(error) => {
            log::warn!("Refused to read cached online lyrics entry: {error}");
            return ReadEntryOutcome::IoError(error);
        }
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return ReadEntryOutcome::MissingOrInvalid;
        }
        Err(error) => {
            log::warn!(
                "Could not read cached online lyrics entry {}: {error}",
                path.display()
            );
            return ReadEntryOutcome::IoError(error);
        }
    };
    match serde_json::from_slice::<DiskEntry>(&bytes) {
        Ok(entry) if is_valid_entry(&entry, expected_key) => ReadEntryOutcome::Found(entry),
        Ok(_) => {
            let _ = fs::remove_file(path);
            ReadEntryOutcome::MissingOrInvalid
        }
        Err(error) => {
            let msg = format!(
                "Removed corrupt cached online lyrics entry: invalid JSON ({:?}) at line {} column {}",
                error.classify(),
                error.line(),
                error.column()
            );
            emit_warn(&msg);
            let _ = fs::remove_file(path);
            ReadEntryOutcome::MissingOrInvalid
        }
    }
}

fn read_entry_file(path: &Path, expected_key: &str) -> Option<DiskEntry> {
    match read_entry_file_outcome(path, expected_key) {
        ReadEntryOutcome::Found(entry) => Some(entry),
        ReadEntryOutcome::MissingOrInvalid | ReadEntryOutcome::IoError(_) => None,
    }
}

struct ScannedEntry {
    path: PathBuf,
    size_bytes: u64,
    is_track: bool,
    fetched_at: u64,
    accessed_at: u64,
}

enum DiskScan {
    Missing,
    Complete(Vec<ScannedEntry>),
    Partial(Vec<ScannedEntry>),
}

impl DiskScan {
    fn entries(&self) -> &[ScannedEntry] {
        match self {
            Self::Missing => &[],
            Self::Complete(entries) | Self::Partial(entries) => entries,
        }
    }

    fn into_entries(self) -> Vec<ScannedEntry> {
        match self {
            Self::Missing => Vec::new(),
            Self::Complete(entries) | Self::Partial(entries) => entries,
        }
    }
}

/// Scans `<cache_dir>/online-lyrics/entries/`, optionally removing orphan `*.tmp` files and
/// corrupt/wrong-version `.json` files. Distinguishes missing directory, complete scan, and
/// partial scan on read errors so callers never undercount usage.
fn scan_disk_entries(
    config_dir: &Path,
    cache_dir: &Path,
    remove_invalid_and_temps: bool,
    usage: Option<&CacheUsage>,
) -> DiskScan {
    if let Some(usage) = usage {
        usage.record_scan();
    }
    let (base, parents) = managed_cache_target(config_dir, cache_dir);
    match validate_managed_dir_chain(base, parents) {
        Ok(false) => {
            if let Some(usage) = usage {
                usage.set_exact(0, 0);
            }
            return DiskScan::Missing;
        }
        Ok(true) => {}
        Err(error) => {
            log::warn!("Refused to scan online lyrics cache directory: {error}");
            if let Some(usage) = usage {
                usage.initialized.store(false, Ordering::Release);
            }
            return DiskScan::Partial(Vec::new());
        }
    }
    let root = entries_dir(cache_dir);
    match ensure_real_dir_if_exists(&root) {
        Ok(false) => {
            if let Some(usage) = usage {
                usage.set_exact(0, 0);
            }
            return DiskScan::Missing;
        }
        Ok(true) => {}
        Err(error) => {
            log::warn!("Refused to scan online lyrics entries directory: {error}");
            if let Some(usage) = usage {
                usage.initialized.store(false, Ordering::Release);
            }
            return DiskScan::Partial(Vec::new());
        }
    }
    let shards = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if let Some(usage) = usage {
                usage.set_exact(0, 0);
            }
            return DiskScan::Missing;
        }
        Err(error) => {
            log::warn!(
                "Could not scan online lyrics cache directory {}: {error}",
                root.display()
            );
            if let Some(usage) = usage {
                usage.initialized.store(false, Ordering::Release);
            }
            return DiskScan::Partial(Vec::new());
        }
    };

    let mut out = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut had_read_error = false;
    for shard in shards {
        let shard = match shard {
            Ok(shard) => shard,
            Err(_) => {
                had_read_error = true;
                continue;
            }
        };
        let shard_path = shard.path();
        let file_name = shard.file_name();
        let file_name = file_name.to_string_lossy();
        if file_name.ends_with(".tmp") {
            if remove_invalid_and_temps {
                let _ = fs::remove_file(&shard_path);
            }
            continue;
        }
        let Ok(shard_type) = shard.file_type() else {
            had_read_error = true;
            continue;
        };
        if shard_type.is_symlink() || !shard_type.is_dir() {
            continue;
        }
        let files = match fs::read_dir(&shard_path) {
            Ok(files) => files,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => {
                had_read_error = true;
                continue;
            }
        };
        for file in files {
            let file = match file {
                Ok(file) => file,
                Err(_) => {
                    had_read_error = true;
                    continue;
                }
            };
            let path = file.path();
            let name = file.file_name();
            let name = name.to_string_lossy();
            let Ok(file_type) = file.file_type() else {
                had_read_error = true;
                continue;
            };
            if file_type.is_symlink() || !file_type.is_file() {
                continue;
            }
            if name.ends_with(".tmp") {
                if remove_invalid_and_temps {
                    let _ = fs::remove_file(&path);
                }
                continue;
            }
            if !name.ends_with(".json") {
                continue;
            }
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => {
                    had_read_error = true;
                    continue;
                }
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => {
                    had_read_error = true;
                    continue;
                }
            };
            let entry = match serde_json::from_slice::<DiskEntry>(&bytes) {
                Ok(entry) if entry.version == CACHE_ENTRY_FORMAT => entry,
                _ => {
                    if remove_invalid_and_temps {
                        let _ = fs::remove_file(&path);
                    }
                    continue;
                }
            };
            let size_bytes = meta.len();
            total_bytes = total_bytes.saturating_add(size_bytes);
            let is_track = matches!(entry.lyrics, Some(Lyrics::Synced(_) | Lyrics::Plain(_)));
            out.push(ScannedEntry {
                path,
                size_bytes,
                is_track,
                fetched_at: entry.fetched_at,
                accessed_at: entry.accessed_at,
            });
        }
    }
    if let Some(usage) = usage {
        if had_read_error {
            usage.initialized.store(false, Ordering::Release);
        } else {
            usage.set_exact(out.len(), total_bytes);
        }
    }
    if had_read_error {
        DiskScan::Partial(out)
    } else {
        DiskScan::Complete(out)
    }
}

fn stats_from_scanned(entries: &[ScannedEntry]) -> OnlineLyricsCacheStats {
    let mut stats = OnlineLyricsCacheStats::default();
    for entry in entries {
        stats.cache_entries += 1;
        stats.cache_size_bytes = stats.cache_size_bytes.saturating_add(entry.size_bytes);
        if entry.is_track {
            stats.cached_tracks += 1;
        }
    }
    stats
}

fn evict_entries_if_needed(
    config_dir: &Path,
    cache_dir: &Path,
    keep_path: Option<&Path>,
    limits: CacheLimits,
    usage: &CacheUsage,
) {
    let scan = scan_disk_entries(config_dir, cache_dir, true, Some(usage));
    let is_complete = matches!(scan, DiskScan::Complete(_));
    let mut entries = scan.into_entries();
    let mut total_count = entries.len();
    let mut total_bytes: u64 = entries
        .iter()
        .fold(0u64, |acc, item| acc.saturating_add(item.size_bytes));
    if total_count <= limits.max_entries && total_bytes <= limits.max_bytes {
        if is_complete {
            usage.set_exact(total_count, total_bytes);
        } else {
            usage.initialized.store(false, Ordering::Release);
        }
        return;
    }

    let target_entries = if limits.max_entries >= 10 {
        (limits.max_entries * 9) / 10
    } else {
        limits.max_entries
    };
    let target_bytes = if limits.max_bytes >= 10_000 {
        (limits.max_bytes * 9) / 10
    } else {
        limits.max_bytes
    };

    entries.sort_by_key(|item| (item.accessed_at, item.fetched_at));
    for item in entries {
        if total_count <= target_entries && total_bytes <= target_bytes {
            break;
        }
        if keep_path.is_some_and(|keep| keep == item.path.as_path()) {
            continue;
        }
        if fs::remove_file(&item.path).is_ok() {
            total_count = total_count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(item.size_bytes);
            if let Some(parent) = item.path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
    if is_complete {
        usage.set_exact(total_count, total_bytes);
    } else {
        usage.initialized.store(false, Ordering::Release);
    }
}

/// Migrates legacy `<config_dir>/online-lyrics/lyrics.json` into sharded files.
/// Returns `true` when migration is finished (or there is nothing valid left to retry), and
/// `false` on transient read or write errors so a subsequent call retries remaining entries.
fn migrate_legacy_file(
    config_dir: &Path,
    cache_dir: &Path,
    now: u64,
    limits: CacheLimits,
    usage: &CacheUsage,
    expected_epoch: Option<&str>,
) -> bool {
    let legacy_path = kept_lyrics_folder(config_dir).join(LEGACY_LYRICS_FILE);
    let bytes = match fs::read(&legacy_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if let Err(error) = online_lyrics::remove_legacy_cache_files(config_dir) {
                log::warn!("Could not remove stray legacy online lyrics temp files: {error}");
            }
            return true;
        }
        Err(error) => {
            log::warn!("Could not read legacy online lyrics cache file: {error}");
            return false;
        }
    };

    let envelope = match serde_json::from_slice::<LegacyEnvelope>(&bytes) {
        Ok(envelope) if envelope.version == LEGACY_CACHE_FORMAT => envelope,
        Ok(envelope) => {
            emit_warn(&format!(
                "Removed legacy online lyrics cache of unsupported version {}",
                envelope.version
            ));
            let _ = online_lyrics::remove_legacy_cache_files(config_dir);
            return true;
        }
        Err(error) => {
            emit_warn(&format!(
                "Removed corrupt legacy online lyrics cache: invalid JSON ({:?}) at line {} column {}",
                error.classify(),
                error.line(),
                error.column()
            ));
            let _ = online_lyrics::remove_legacy_cache_files(config_dir);
            return true;
        }
    };

    let mut io_error_count: usize = 0;
    let mut first_io_error: Option<std::io::Error> = None;
    let mut record_io_error = |err: std::io::Error| {
        io_error_count += 1;
        if first_io_error.is_none() {
            first_io_error = Some(err);
        }
    };

    for (key, kept) in envelope.value {
        let entry = DiskEntry {
            version: CACHE_ENTRY_FORMAT,
            key: key.clone(),
            lyrics: kept.lyrics,
            fetched_at: kept.at,
            accessed_at: kept.at,
        };
        if is_entry_expired(&entry, now) {
            continue;
        }
        let target_path = cache_entry_path(cache_dir, &key);
        match read_entry_file_outcome(&target_path, &key) {
            ReadEntryOutcome::Found(existing) if existing.fetched_at >= kept.at => continue,
            ReadEntryOutcome::IoError(err) => {
                record_io_error(err);
                continue;
            }
            ReadEntryOutcome::Found(_) | ReadEntryOutcome::MissingOrInvalid => {}
        }
        match write_entry_file(config_dir, cache_dir, &entry, expected_epoch) {
            Ok((_, new_size, prev_size)) => usage.record_write(new_size, prev_size),
            Err(error) => {
                record_io_error(error);
            }
        }
    }
    if usage.needs_eviction(limits) {
        evict_entries_if_needed(config_dir, cache_dir, None, limits, usage);
    }
    if io_error_count > 0 {
        if let Some(first) = first_io_error {
            log::warn!(
                "Could not migrate {io_error_count} legacy online lyrics cache entries (first error: {first})"
            );
        }
        return false;
    }
    if let Err(error) = online_lyrics::remove_legacy_cache_files(config_dir) {
        log::warn!("Could not remove legacy online lyrics cache file: {error}");
        return false;
    }
    true
}

/// Validates every managed intermediate directory under `base` is a real directory (never a
/// symlink or non-directory), removes `entries/` with `remove_dir_all_best_effort`, removes
/// `epoch.json` (unlinking symlinks without traversing, never touching `consent.json`), and prunes
/// any empty parent directories non-recursively. Returns the first non-`NotFound` error.
fn clear_managed_cache_dir(base: &Path, parents: &[&str]) -> std::io::Result<()> {
    if !validate_managed_dir_chain(base, parents)? {
        return Ok(());
    }
    let mut cur = base.to_path_buf();
    for segment in parents {
        cur.push(segment);
    }

    // Delete `entries/` before `epoch.json` and abort if `entries/` cannot be removed so the old
    // epoch stamp remains on disk to mark the surviving entries as stale for subsequent retries.
    cur.push(ENTRIES_DIR);
    remove_dir_all_best_effort(&cur)?;
    cur.pop();

    cur.push(EPOCH_FILE);
    let epoch_result = remove_dir_all_best_effort(&cur);
    cur.pop();

    for _ in parents {
        remove_dir_if_empty(&cur);
        cur.pop();
    }
    epoch_result
}

/// Reconciles `<cache_dir>/online-lyrics/epoch.json` against `consent.json`'s `cache_epoch`
/// while holding `io_lock`. Purges stale cache entries when epochs diverge or after a reset on
/// another path, without touching `consent.json`.
fn reconcile_cache_epoch(
    config_dir: &Path,
    cache_dir: &Path,
    allowed: &AtomicBool,
    lifecycle: &Mutex<()>,
    cache: &LyricsCache,
    usage: &CacheUsage,
) -> std::result::Result<Option<String>, ()> {
    let (base, parents) = managed_cache_target(config_dir, cache_dir);
    if let Err(error) = validate_managed_dir_chain(base, parents) {
        log::warn!(
            "Refusing to access non-directory or symlinked online lyrics cache directory: {error}"
        );
        return Err(());
    }

    let purge_cache = || -> std::result::Result<(), ()> {
        if let Err(error) = clear_managed_cache_dir(base, parents) {
            log::warn!("Could not purge stale online lyrics cache on epoch mismatch: {error}");
            return Err(());
        }
        let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
        cache.clear();
        usage.set_exact(0, 0);
        Ok(())
    };

    match online_lyrics::read_cache_epoch(config_dir) {
        ConsentCacheEpoch::Unreadable => Err(()),
        ConsentCacheEpoch::LegacyNoEpoch => match online_lyrics::ensure_cache_epoch(config_dir) {
            Ok(Some(expected)) => {
                reconcile_present_epoch(config_dir, cache_dir, &expected, &purge_cache)
            }
            Ok(None) => Ok(None),
            Err(error) => {
                log::warn!("Could not upgrade legacy online lyrics cache epoch: {error}");
                Err(())
            }
        },
        ConsentCacheEpoch::Absent => {
            let stamp = match read_cache_epoch_stamp(config_dir, cache_dir) {
                Ok(stamp) => stamp,
                Err(error) => {
                    log::warn!("Could not inspect online lyrics cache epoch stamp: {error}");
                    return Err(());
                }
            };
            let has_entries = match entries_dir_exists(config_dir, cache_dir) {
                Ok(exists) => exists,
                Err(error) => {
                    log::warn!("Could not inspect online lyrics cache entries: {error}");
                    return Err(());
                }
            };
            if matches!(
                stamp,
                CacheEpochStampState::Valid(_) | CacheEpochStampState::Invalid
            ) {
                if has_entries && !allowed.load(Ordering::SeqCst) {
                    purge_cache()?;
                } else if let Err(error) = remove_dir_all_best_effort(&epoch_file_path(cache_dir)) {
                    log::warn!("Could not remove stale online lyrics cache epoch stamp: {error}");
                    return Err(());
                }
            } else if has_entries && !allowed.load(Ordering::SeqCst) {
                purge_cache()?;
            }
            Ok(None)
        }
        ConsentCacheEpoch::Present(expected) => {
            reconcile_present_epoch(config_dir, cache_dir, &expected, &purge_cache)
        }
    }
}

fn reconcile_present_epoch(
    config_dir: &Path,
    cache_dir: &Path,
    expected: &str,
    purge_cache: &dyn Fn() -> std::result::Result<(), ()>,
) -> std::result::Result<Option<String>, ()> {
    let stamp = match read_cache_epoch_stamp(config_dir, cache_dir) {
        Ok(stamp) => stamp,
        Err(error) => {
            log::warn!("Could not inspect online lyrics cache epoch stamp: {error}");
            return Err(());
        }
    };
    match stamp {
        CacheEpochStampState::Valid(actual) if actual == expected => Ok(Some(expected.to_owned())),
        CacheEpochStampState::Valid(_) => {
            purge_cache()?;
            Ok(Some(expected.to_owned()))
        }
        CacheEpochStampState::Missing => {
            let has_entries = match entries_dir_exists(config_dir, cache_dir) {
                Ok(exists) => exists,
                Err(error) => {
                    log::warn!("Could not inspect online lyrics cache entries: {error}");
                    return Err(());
                }
            };
            if has_entries {
                purge_cache()?;
            }
            Ok(Some(expected.to_owned()))
        }
        CacheEpochStampState::Invalid => {
            let has_entries = match entries_dir_exists(config_dir, cache_dir) {
                Ok(exists) => exists,
                Err(error) => {
                    log::warn!("Could not inspect online lyrics cache entries: {error}");
                    return Err(());
                }
            };
            if has_entries {
                purge_cache()?;
            } else if let Err(error) = write_cache_epoch_stamp(config_dir, cache_dir, expected) {
                log::warn!("Could not repair invalid online lyrics cache epoch stamp: {error}");
                return Err(());
            }
            Ok(Some(expected.to_owned()))
        }
    }
}

fn verify_absent(path: &Path, what: &str, remove_err: Option<std::io::Error>) -> Result<()> {
    if let Some(err) = remove_err {
        return Err(anyhow::Error::new(err).context(format!("could not delete {what}")));
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(anyhow::Error::new(error).context(format!("could not verify deletion of {what}")))
        }
        Ok(_) => anyhow::bail!("could not delete {what} {}", path.display()),
    }
}

fn remove_dir_if_empty(dir: &Path) {
    match fs::remove_dir(dir) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
            ) => {}
        Err(_) => {}
    }
}

#[derive(Clone)]
enum InFlightState {
    Pending,
    Done(Option<Lyrics>),
    Cancelled,
}

fn clear_in_flight_map(map: &Mutex<InFlightMap>) {
    let mut map = map.lock().unwrap_or_else(PoisonError::into_inner);
    for (_, tx) in map.drain() {
        tx.send_replace(InFlightState::Cancelled);
    }
}

type InFlightSender = watch::Sender<InFlightState>;
type InFlightMap = HashMap<(u64, String), InFlightSender>;

struct InFlightGuard<'a> {
    map: &'a Mutex<InFlightMap>,
    key: (u64, String),
    tx: InFlightSender,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        let mut map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        if map
            .get(&self.key)
            .is_some_and(|existing| existing.same_channel(&self.tx))
        {
            map.remove(&self.key);
        }
        if matches!(*self.tx.borrow(), InFlightState::Pending) {
            self.tx.send_replace(InFlightState::Cancelled);
        }
    }
}

fn replace_cancel_token(slot: &Mutex<CancellationToken>) -> CancellationToken {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    guard.cancel();
    let fresh = CancellationToken::new();
    *guard = fresh.clone();
    fresh
}

fn current_cancel_token(slot: &Mutex<CancellationToken>) -> CancellationToken {
    slot.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Online lyrics looked up at LRCLIB for any track without its own lyrics once the user allowed it
/// on this device, keyed by normalised song metadata. Consent lives under
/// `config_dir/online-lyrics/consent.json`; the sharded lyrics cache lives under
/// `cache_dir/online-lyrics/entries/`.
pub(crate) struct OnlineLyrics {
    config_dir: PathBuf,
    cache_dir: PathBuf,
    lrclib: Lrclib,
    /// Bounded LRU hot cache mirroring recent disk entries.
    cache: Arc<LyricsCache>,
    /// Approximate on-disk entry count and size to avoid O(N) scans on every write.
    usage: Arc<CacheUsage>,
    /// Disk eviction limits.
    limits: CacheLimits,
    /// Whether legacy `lyrics.json` migration has completed cleanly.
    migrated: Arc<AtomicBool>,
    /// Serialises lazy migration attempts so transient failures retry cleanly.
    migration_lock: AsyncMutex<()>,
    /// Whether `cache_dir/online-lyrics/epoch.json` has been reconciled with `consent.json`.
    epoch_aligned: Arc<AtomicBool>,
    /// Serialises cache epoch reconciliation attempts so transient failures retry cleanly.
    epoch_lock: AsyncMutex<()>,
    /// Expected `cache_epoch` matched on disk (or `None` when no `consent.json` exists).
    /// Lock ordering: ALWAYS acquire `lifecycle` before `active_cache_epoch`.
    active_cache_epoch: Arc<Mutex<Option<String>>>,
    /// Serialises all disk reads, writes, migrations, touches, evictions, and purges.
    /// Lock ordering invariant: ALWAYS acquire `io_lock` before `lifecycle`, and `lifecycle`
    /// before `in_flight` or `cancel`.
    io_lock: Arc<Mutex<()>>,
    /// LRCLIB is not asked again before this, after it asked to be left alone.
    not_before: Mutex<Option<Instant>>,
    /// Whether the user allowed online lookups on this device. Persisted in `consent.json`.
    allowed: Arc<AtomicBool>,
    /// Incremented whenever lookups are turned off, cache is cleared, or reset runs, so in-flight
    /// lookups never populate memory or disk or serve stale fallbacks from an invalidated epoch.
    epoch: Arc<AtomicU64>,
    /// Incremented only on factory reset so a late 429 from before reset cannot re-arm
    /// `not_before`, while `clear_cache()` continues to honor active rate-limit holds.
    reset_epoch: Arc<AtomicU64>,
    /// Active cancellation token for the current `epoch`. Replaced under `lifecycle` whenever
    /// `epoch` bumps so in-flight GET/SEARCH calls cancel immediately.
    cancel: Arc<Mutex<CancellationToken>>,
    /// Incremented whenever cache contents are cleared or reset so open UI views reload lyrics.
    cache_generation: Arc<AtomicU64>,
    /// Deduplicates concurrent lookups for the same `(epoch, cache_key)`.
    in_flight: Arc<Mutex<InFlightMap>>,
    /// Serialises opt-out / clear / reset transitions against memory and disk commits.
    lifecycle: Arc<Mutex<()>>,
    /// The clock TTLs, rate-limit holds, and miss retries go by.
    clock: Arc<dyn Clock>,
}

impl OnlineLyrics {
    /// Device-wide online lyrics with consent in `config_dir/online-lyrics/` and sharded cache in
    /// `cache_dir/online-lyrics/`, looked up at `lrclib` once the user allows it. Reads consent
    /// from disk and removes any legacy per-library lyrics caches without migrating consent, so it
    /// blocks.
    pub(crate) fn new(
        config_dir: &Path,
        cache_dir: &Path,
        lrclib: Lrclib,
        clock: Arc<dyn Clock>,
    ) -> Self {
        online_lyrics::remove_legacy_folders(config_dir);
        Self {
            config_dir: config_dir.to_owned(),
            cache_dir: cache_dir.to_owned(),
            lrclib,
            cache: Arc::new(LyricsCache::default()),
            usage: Arc::new(CacheUsage::default()),
            limits: CacheLimits::default(),
            migrated: Arc::new(AtomicBool::new(false)),
            migration_lock: AsyncMutex::new(()),
            epoch_aligned: Arc::new(AtomicBool::new(false)),
            epoch_lock: AsyncMutex::new(()),
            active_cache_epoch: Arc::new(Mutex::new(None)),
            io_lock: Arc::new(Mutex::new(())),
            not_before: Mutex::new(None),
            allowed: Arc::new(AtomicBool::new(online_lyrics::allowed(config_dir))),
            epoch: Arc::new(AtomicU64::new(0)),
            reset_epoch: Arc::new(AtomicU64::new(0)),
            cancel: Arc::new(Mutex::new(CancellationToken::new())),
            cache_generation: Arc::new(AtomicU64::new(0)),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            lifecycle: Arc::new(Mutex::new(())),
            clock,
        }
    }

    #[cfg(test)]
    fn with_limits(mut self, max_entries: usize, max_bytes: u64, memory_capacity: usize) -> Self {
        self.limits = CacheLimits {
            max_entries,
            max_bytes,
        };
        self.cache = Arc::new(LyricsCache::with_capacity(memory_capacity));
        self
    }

    fn now_unix_secs(&self) -> u64 {
        self.clock
            .system_time()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    }

    /// Whether the user allowed looking lyrics up online on this device.
    pub(crate) fn allowed(&self) -> bool {
        self.allowed.load(Ordering::SeqCst)
    }

    /// Monotonic counter incremented on every cache clear or factory reset.
    pub(crate) fn cache_generation(&self) -> u64 {
        self.cache_generation.load(Ordering::SeqCst)
    }

    /// The user allowed or stopped online lyrics lookups, which is kept on disk already. The next
    /// lookup follows it, and turning it off invalidates and cancels any in-flight lookup.
    #[cfg(test)]
    pub(crate) fn set_allowed(&self, allowed: bool) {
        let _guard = self
            .lifecycle
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !allowed {
            self.epoch.fetch_add(1, Ordering::SeqCst);
            replace_cancel_token(&self.cancel);
            clear_in_flight_map(&self.in_flight);
        }
        self.epoch_aligned.store(false, Ordering::Release);
        self.allowed.store(allowed, Ordering::SeqCst);
    }

    /// Persists `consent.json` and updates in-memory state under `io_lock -> lifecycle`, so every
    /// consent read-modify-write (`persist_allowed`, `ensure_cache_epoch`, `rotate_cache_epoch`,
    /// `disable_and_rotate_cache_epoch`, `reset`) is strictly serialized.
    pub(crate) async fn persist_allowed(&self, enabled: bool) -> Result<()> {
        let config_dir = self.config_dir.clone();
        let io_lock = Arc::clone(&self.io_lock);
        let lifecycle = Arc::clone(&self.lifecycle);
        let allowed = Arc::clone(&self.allowed);
        let epoch = Arc::clone(&self.epoch);
        let cancel = Arc::clone(&self.cancel);
        let in_flight = Arc::clone(&self.in_flight);
        let epoch_aligned = Arc::clone(&self.epoch_aligned);
        tokio::task::spawn_blocking(move || -> Result<()> {
            let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
            online_lyrics::set_allowed(&config_dir, enabled)?;
            let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
            if !enabled {
                epoch.fetch_add(1, Ordering::SeqCst);
                replace_cancel_token(&cancel);
                clear_in_flight_map(&in_flight);
            }
            epoch_aligned.store(false, Ordering::Release);
            allowed.store(enabled, Ordering::SeqCst);
            Ok(())
        })
        .await
        .context("online lyrics consent update task failed")?
    }

    async fn ensure_epoch_aligned(&self) -> std::result::Result<Option<String>, ()> {
        if self.epoch_aligned.load(Ordering::Acquire) {
            return Ok(self
                .active_cache_epoch
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone());
        }
        let _epoch_guard = self.epoch_lock.lock().await;
        if self.epoch_aligned.load(Ordering::Acquire) {
            return Ok(self
                .active_cache_epoch
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone());
        }
        let start_epoch = {
            let _life = self
                .lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.epoch.load(Ordering::SeqCst)
        };
        let config_dir = self.config_dir.clone();
        let cache_dir = self.cache_dir.clone();
        let io_lock = Arc::clone(&self.io_lock);
        let lifecycle = Arc::clone(&self.lifecycle);
        let allowed = Arc::clone(&self.allowed);
        let epoch = Arc::clone(&self.epoch);
        let cache = Arc::clone(&self.cache);
        let usage = Arc::clone(&self.usage);
        let active_cache_epoch = Arc::clone(&self.active_cache_epoch);
        let epoch_aligned = Arc::clone(&self.epoch_aligned);
        tokio::task::spawn_blocking(move || {
            let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
            let expected = reconcile_cache_epoch(
                &config_dir,
                &cache_dir,
                &allowed,
                &lifecycle,
                &cache,
                &usage,
            )?;
            {
                let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                if epoch.load(Ordering::SeqCst) == start_epoch {
                    *active_cache_epoch
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = expected.clone();
                    epoch_aligned.store(true, Ordering::Release);
                }
            }
            Ok(expected)
        })
        .await
        .unwrap_or(Err(()))
    }

    async fn ensure_legacy_migrated(&self, expected_epoch: Option<&str>) {
        if self.migrated.load(Ordering::Acquire) {
            return;
        }
        let _migration_guard = self.migration_lock.lock().await;
        if self.migrated.load(Ordering::Acquire) {
            return;
        }
        let config_dir = self.config_dir.clone();
        let cache_dir = self.cache_dir.clone();
        let io_lock = Arc::clone(&self.io_lock);
        let usage = Arc::clone(&self.usage);
        let now = self.now_unix_secs();
        let limits = self.limits;
        let expected_epoch = expected_epoch.map(str::to_owned);
        let done = tokio::task::spawn_blocking(move || {
            let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
            migrate_legacy_file(
                &config_dir,
                &cache_dir,
                now,
                limits,
                &usage,
                expected_epoch.as_deref(),
            )
        })
        .await
        .unwrap_or(false);
        if done {
            self.migrated.store(true, Ordering::Release);
        }
    }

    /// Reads live cache usage directly from disk. Reconciles `epoch.json` first so caches
    /// invalidated from a fallback path are purged before reporting stats. If the `entries/`
    /// directory disappeared (for example due to OS cache eviction on iOS/Android), clears the
    /// in-memory hot cache atomically while holding `io_lock -> lifecycle`.
    pub(crate) async fn cache_stats(&self) -> OnlineLyricsCacheStats {
        let aligned = self.ensure_epoch_aligned().await;
        if let Ok(expected_epoch) = &aligned {
            self.ensure_legacy_migrated(expected_epoch.as_deref()).await;
        }
        let config_dir = self.config_dir.clone();
        let cache_dir = self.cache_dir.clone();
        let io_lock = Arc::clone(&self.io_lock);
        let lifecycle = Arc::clone(&self.lifecycle);
        let cache = Arc::clone(&self.cache);
        let usage = Arc::clone(&self.usage);
        let aligned_ok = aligned.is_ok();
        tokio::task::spawn_blocking(move || {
            let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
            let (base, parents) = managed_cache_target(&config_dir, &cache_dir);
            if validate_managed_dir_chain(base, parents).is_err() {
                return OnlineLyricsCacheStats::default();
            }
            let scan = scan_disk_entries(&config_dir, &cache_dir, false, Some(&usage));
            if aligned_ok && matches!(scan, DiskScan::Missing) {
                let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                cache.clear();
            }
            stats_from_scanned(scan.entries())
        })
        .await
        .unwrap_or_default()
    }

    /// Deletes cached online lyrics from memory and disk while preserving the user's opt-in
    /// consent (`allowed` / `consent.json`) and any active LRCLIB rate-limit hold.
    ///
    /// Never recursively deletes `<cache_dir>/online-lyrics/` itself so symlink aliasing to
    /// `config_dir` can never remove `consent.json`. Also clears `<config_dir>/cache` fallback
    /// entries when distinct from `cache_dir`.
    pub(crate) async fn clear_cache(&self) -> Result<OnlineLyricsCacheStats> {
        {
            let _life = self
                .lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.epoch.fetch_add(1, Ordering::SeqCst);
            replace_cancel_token(&self.cancel);
            self.cache.clear();
            clear_in_flight_map(&self.in_flight);
            self.epoch_aligned.store(false, Ordering::Release);
        }
        let config_dir = self.config_dir.clone();
        let cache_dir = self.cache_dir.clone();
        let io_lock = Arc::clone(&self.io_lock);
        let lifecycle = Arc::clone(&self.lifecycle);
        let allowed = Arc::clone(&self.allowed);
        let epoch = Arc::clone(&self.epoch);
        let cancel = Arc::clone(&self.cancel);
        let cache_generation = Arc::clone(&self.cache_generation);
        let cache = Arc::clone(&self.cache);
        let in_flight = Arc::clone(&self.in_flight);
        let usage = Arc::clone(&self.usage);
        let active_cache_epoch = Arc::clone(&self.active_cache_epoch);
        let epoch_aligned = Arc::clone(&self.epoch_aligned);
        tokio::task::spawn_blocking(move || -> Result<OnlineLyricsCacheStats> {
            let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
            let entries = entries_dir(&cache_dir);
            let epoch_file = epoch_file_path(&cache_dir);
            let fallback_cache_dir = config_dir.join("cache");
            let fallback_entries = entries_dir(&fallback_cache_dir);
            let fallback_epoch_file = epoch_file_path(&fallback_cache_dir);

            let (rotated_consent, rotate_err) = match online_lyrics::rotate_cache_epoch(&config_dir)
            {
                Ok(rotated) => (rotated, None),
                Err(err) => (None, Some(err)),
            };
            let legacy_err = online_lyrics::remove_legacy_cache_files(&config_dir).err();
            let (primary_base, primary_parents) = managed_cache_target(&config_dir, &cache_dir);
            let cache_err = clear_managed_cache_dir(primary_base, primary_parents).err();

            let fallback_err = if fallback_cache_dir != cache_dir {
                clear_managed_cache_dir(&config_dir, &["cache", ONLINE_LYRICS_FOLDER]).err()
            } else {
                None
            };

            {
                let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                epoch.fetch_add(1, Ordering::SeqCst);
                cache_generation.fetch_add(1, Ordering::SeqCst);
                replace_cancel_token(&cancel);
                cache.clear();
                clear_in_flight_map(&in_flight);
                if let Some(rotated) = &rotated_consent {
                    allowed.store(rotated.enabled, Ordering::SeqCst);
                }
                *active_cache_epoch
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) =
                    rotated_consent.map(|rotated| rotated.cache_epoch);
                epoch_aligned.store(false, Ordering::Release);
            }
            let scan = scan_disk_entries(&config_dir, &cache_dir, false, Some(&usage));
            if let Some(err) = rotate_err {
                return Err(
                    anyhow::Error::new(err).context("could not rotate online lyrics cache epoch")
                );
            }
            let legacy_file = kept_lyrics_folder(&config_dir).join(LEGACY_LYRICS_FILE);
            verify_absent(&legacy_file, "legacy online lyrics cache file", legacy_err)?;
            verify_absent(&entries, "online lyrics cache entries", cache_err)?;
            verify_absent(&epoch_file, "online lyrics cache epoch stamp", None)?;
            if fallback_cache_dir != cache_dir {
                verify_absent(
                    &fallback_entries,
                    "fallback online lyrics cache entries",
                    fallback_err,
                )?;
                verify_absent(
                    &fallback_epoch_file,
                    "fallback online lyrics cache epoch stamp",
                    None,
                )?;
            }
            Ok(stats_from_scanned(scan.entries()))
        })
        .await
        .context("online lyrics clear cache task failed")?
    }

    /// Turns online lookups off and deletes the kept consent and cache folders on disk, as a
    /// factory reset does. Persists `consent = false` before removing the folders so lookups stay
    /// off on next launch even if directory removal fails, and always attempts folder deletion.
    ///
    /// Uses strict lock order `io_lock -> lifecycle -> in_flight/cancel` for finalization.
    pub(crate) async fn reset(&self) -> Result<()> {
        {
            let _guard = self
                .lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.allowed.store(false, Ordering::SeqCst);
            self.epoch.fetch_add(1, Ordering::SeqCst);
            self.reset_epoch.fetch_add(1, Ordering::SeqCst);
            replace_cancel_token(&self.cancel);
            self.cache.clear();
            clear_in_flight_map(&self.in_flight);
            *self
                .active_cache_epoch
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            self.epoch_aligned.store(false, Ordering::Release);
        }
        *self
            .not_before
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let config_dir = self.config_dir.clone();
        let cache_dir = self.cache_dir.clone();
        let io_lock = Arc::clone(&self.io_lock);
        let lifecycle = Arc::clone(&self.lifecycle);
        let epoch = Arc::clone(&self.epoch);
        let reset_epoch = Arc::clone(&self.reset_epoch);
        let cancel = Arc::clone(&self.cancel);
        let cache_generation = Arc::clone(&self.cache_generation);
        let cache = Arc::clone(&self.cache);
        let in_flight = Arc::clone(&self.in_flight);
        let usage = Arc::clone(&self.usage);
        let active_cache_epoch = Arc::clone(&self.active_cache_epoch);
        let epoch_aligned = Arc::clone(&self.epoch_aligned);
        tokio::task::spawn_blocking(move || -> Result<()> {
            let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
            let consent_write_err = if online_lyrics::consent_exists(&config_dir) {
                online_lyrics::disable_and_rotate_cache_epoch(&config_dir).err()
            } else {
                None
            };
            let cache_folder = cache_root(&cache_dir);
            let config_folder = kept_lyrics_folder(&config_dir);
            let fallback_cache_dir = config_dir.join("cache");
            let fallback_entries = entries_dir(&fallback_cache_dir);
            let fallback_epoch_file = epoch_file_path(&fallback_cache_dir);

            let cache_err = if cache_dir == fallback_cache_dir {
                match validate_managed_dir_chain(&config_dir, &["cache"]) {
                    Ok(true) => {
                        let err = remove_dir_all_best_effort(&cache_folder).err();
                        if err.is_none() {
                            remove_dir_if_empty(&fallback_cache_dir);
                        }
                        err
                    }
                    Ok(false) => None,
                    Err(err) => Some(err),
                }
            } else {
                remove_dir_all_best_effort(&cache_folder).err()
            };
            let fallback_err = if fallback_cache_dir != cache_dir {
                clear_managed_cache_dir(&config_dir, &["cache", ONLINE_LYRICS_FOLDER]).err()
            } else {
                None
            };
            let config_err = if config_folder != cache_folder {
                remove_dir_all_best_effort(&config_folder).err()
            } else {
                None
            };
            {
                let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                epoch.fetch_add(1, Ordering::SeqCst);
                reset_epoch.fetch_add(1, Ordering::SeqCst);
                cache_generation.fetch_add(1, Ordering::SeqCst);
                replace_cancel_token(&cancel);
                cache.clear();
                clear_in_flight_map(&in_flight);
                *active_cache_epoch
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                epoch_aligned.store(false, Ordering::Release);
            }
            let _ = scan_disk_entries(&config_dir, &cache_dir, false, Some(&usage));
            verify_absent(&cache_folder, "online lyrics cache folder", cache_err)?;
            if fallback_cache_dir != cache_dir {
                verify_absent(
                    &fallback_entries,
                    "fallback online lyrics cache entries",
                    fallback_err,
                )?;
                verify_absent(
                    &fallback_epoch_file,
                    "fallback online lyrics cache epoch stamp",
                    None,
                )?;
            }
            if let Some(err) = config_err {
                return Err(
                    anyhow::Error::new(err).context("could not delete online lyrics folder")
                );
            }
            match fs::symlink_metadata(&config_folder) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(anyhow::Error::new(error)
                        .context("could not verify deletion of online lyrics folder"));
                }
                Ok(_) => {
                    if let Some(err) = consent_write_err {
                        return Err(anyhow::Error::new(err)
                            .context("could not disable or delete online lyrics folder"));
                    }
                    anyhow::bail!(
                        "could not delete online lyrics folder {}",
                        config_folder.display()
                    );
                }
            }
            Ok(())
        })
        .await
        .context("online lyrics reset task failed")?
    }

    fn spawn_touch_disk(&self, key: String, epoch: u64, now: u64, expected_epoch: Option<String>) {
        let config_dir = self.config_dir.clone();
        let cache_dir = self.cache_dir.clone();
        let io_lock = Arc::clone(&self.io_lock);
        let lifecycle = Arc::clone(&self.lifecycle);
        let allowed = Arc::clone(&self.allowed);
        let epoch_ref = Arc::clone(&self.epoch);
        let usage = Arc::clone(&self.usage);
        tokio::task::spawn_blocking(move || {
            let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
            {
                let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                if !allowed.load(Ordering::SeqCst) || epoch_ref.load(Ordering::SeqCst) != epoch {
                    return;
                }
            }
            let path = cache_entry_path(&cache_dir, &key);
            if let Some(mut entry) = read_entry_file(&path, &key)
                && now.saturating_sub(entry.accessed_at) >= ACCESS_TOUCH_INTERVAL_SECONDS
            {
                entry.accessed_at = now;
                let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                if allowed.load(Ordering::SeqCst)
                    && epoch_ref.load(Ordering::SeqCst) == epoch
                    && let Ok((_, new_size, prev_size)) =
                        write_entry_file(&config_dir, &cache_dir, &entry, expected_epoch.as_deref())
                {
                    usage.record_write(new_size, prev_size);
                }
            }
        });
    }

    /// The lyrics of `song`: as kept under its normalised metadata key, or else looked up at
    /// LRCLIB. Fresh synced/plain lyrics are served for 30 days (falling back to stale cached
    /// lyrics if a refresh fails or is rate-limited), instrumental results for 7 days, and misses
    /// for 24 hours. Transient failures are never cached. Concurrent lookups for the same song
    /// share one network request.
    pub(crate) async fn lyrics_of(&self, song: &SongQuery) -> Option<Lyrics> {
        let (epoch, reset_epoch, cancel) = {
            let _life = self
                .lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !self.allowed() || !song.is_usable() {
                return None;
            }
            (
                self.epoch.load(Ordering::SeqCst),
                self.reset_epoch.load(Ordering::SeqCst),
                current_cancel_token(&self.cancel),
            )
        };
        let Ok(expected_epoch) = self.ensure_epoch_aligned().await else {
            return None;
        };
        self.ensure_legacy_migrated(expected_epoch.as_deref()).await;
        // The user may have stopped, cleared, or reset lookups while alignment or migration ran.
        if !self.allowed() || self.epoch.load(Ordering::SeqCst) != epoch || cancel.is_cancelled() {
            return None;
        }
        let key = song.cache_key();
        let now = self.now_unix_secs();
        let mut stale_fallback: Option<Lyrics> = None;

        match self.cache.known(&key, now) {
            Known::Lyrics {
                lyrics,
                accessed_at,
            } => {
                if now.saturating_sub(accessed_at) >= ACCESS_TOUCH_INTERVAL_SECONDS {
                    self.cache.touch(&key, now);
                    self.spawn_touch_disk(key, epoch, now, expected_epoch.clone());
                }
                return Some(lyrics);
            }
            Known::StaleLyrics(lyrics) => {
                stale_fallback = Some(lyrics);
            }
            Known::Missing => return None,
            Known::Unknown => {
                let config_dir = self.config_dir.clone();
                let cache_dir = self.cache_dir.clone();
                let io_lock = Arc::clone(&self.io_lock);
                let lifecycle = Arc::clone(&self.lifecycle);
                let allowed = Arc::clone(&self.allowed);
                let epoch_ref = Arc::clone(&self.epoch);
                let usage = Arc::clone(&self.usage);
                let disk_key = key.clone();
                let touch_epoch = expected_epoch.clone();
                let disk_entry = tokio::task::spawn_blocking(move || {
                    let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
                    {
                        let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                        if !allowed.load(Ordering::SeqCst)
                            || epoch_ref.load(Ordering::SeqCst) != epoch
                        {
                            return None;
                        }
                    }
                    let path = cache_entry_path(&cache_dir, &disk_key);
                    let mut entry = read_entry_file(&path, &disk_key)?;
                    if !is_entry_expired(&entry, now)
                        && now.saturating_sub(entry.accessed_at) >= ACCESS_TOUCH_INTERVAL_SECONDS
                    {
                        entry.accessed_at = now;
                        let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                        if !allowed.load(Ordering::SeqCst)
                            || epoch_ref.load(Ordering::SeqCst) != epoch
                        {
                            return None;
                        }
                        if let Ok((_, new_size, prev_size)) = write_entry_file(
                            &config_dir,
                            &cache_dir,
                            &entry,
                            touch_epoch.as_deref(),
                        ) {
                            usage.record_write(new_size, prev_size);
                        }
                    }
                    Some(entry)
                })
                .await
                .ok()
                .flatten();

                if !self.allowed() || self.epoch.load(Ordering::SeqCst) != epoch {
                    return None;
                }
                if let Some(entry) = disk_entry {
                    let classified = LyricsCache::classify(&entry, now);
                    {
                        let _guard = self
                            .lifecycle
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if !self.allowed() || self.epoch.load(Ordering::SeqCst) != epoch {
                            return None;
                        }
                        if !matches!(classified, Known::Unknown) {
                            self.cache.put_if_not_older(entry);
                        }
                    }
                    match classified {
                        Known::Lyrics { lyrics, .. } => return Some(lyrics),
                        Known::StaleLyrics(lyrics) => stale_fallback = Some(lyrics),
                        Known::Missing => return None,
                        Known::Unknown => {}
                    }
                }
            }
        }

        // Deduplicate concurrent network lookups for the same `(epoch, cache_key)`.
        // If a leader is aborted/dropped before finishing, it publishes `Cancelled` so followers
        // re-check cache and compete for leadership instead of returning `None`.
        let guard = loop {
            if !self.allowed()
                || self.epoch.load(Ordering::SeqCst) != epoch
                || cancel.is_cancelled()
            {
                return None;
            }
            let flight_key = (epoch, key.clone());
            enum FlightRole<'a> {
                Leader(InFlightGuard<'a>),
                Follower(watch::Receiver<InFlightState>),
            }
            let role = {
                let mut map = self
                    .in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if !self.allowed()
                    || self.epoch.load(Ordering::SeqCst) != epoch
                    || cancel.is_cancelled()
                {
                    return None;
                }
                if let Some(existing) = map.get(&flight_key) {
                    FlightRole::Follower(existing.subscribe())
                } else {
                    let (tx, _rx) = watch::channel(InFlightState::Pending);
                    map.insert(flight_key.clone(), tx.clone());
                    FlightRole::Leader(InFlightGuard {
                        map: &self.in_flight,
                        key: flight_key,
                        tx,
                    })
                }
            };

            match role {
                FlightRole::Follower(mut rx) => {
                    let retry_leadership = loop {
                        let state = rx.borrow_and_update().clone();
                        match state {
                            InFlightState::Done(result) => {
                                return if self.allowed()
                                    && self.epoch.load(Ordering::SeqCst) == epoch
                                {
                                    result
                                } else {
                                    None
                                };
                            }
                            InFlightState::Cancelled => break true,
                            InFlightState::Pending => {
                                if rx.changed().await.is_err() {
                                    if let InFlightState::Done(result) =
                                        rx.borrow_and_update().clone()
                                    {
                                        return if self.allowed()
                                            && self.epoch.load(Ordering::SeqCst) == epoch
                                        {
                                            result
                                        } else {
                                            None
                                        };
                                    }
                                    break true;
                                }
                            }
                        }
                    };
                    if retry_leadership {
                        if !self.allowed()
                            || self.epoch.load(Ordering::SeqCst) != epoch
                            || cancel.is_cancelled()
                        {
                            return None;
                        }
                        continue;
                    }
                }
                FlightRole::Leader(guard) => {
                    // Re-check memory cache after winning leadership to close the check-then-join
                    // window when a previous leader just persisted its answer.
                    match self.cache.known(&key, now) {
                        Known::Lyrics { lyrics, .. } => {
                            guard
                                .tx
                                .send_replace(InFlightState::Done(Some(lyrics.clone())));
                            return Some(lyrics);
                        }
                        Known::Missing => {
                            guard.tx.send_replace(InFlightState::Done(None));
                            return None;
                        }
                        Known::StaleLyrics(lyrics) => {
                            stale_fallback = Some(lyrics);
                        }
                        Known::Unknown => {}
                    }
                    break guard;
                }
            }
        };

        let lookup_id = NEXT_LOOKUP_ID.fetch_add(1, Ordering::Relaxed);
        let remaining = {
            let now_instant = self.clock.now();
            self.not_before
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .and_then(|until| until.checked_duration_since(now_instant))
                .filter(|duration| !duration.is_zero())
        };
        if let Some(remaining) = remaining {
            if !self.allowed()
                || self.epoch.load(Ordering::SeqCst) != epoch
                || cancel.is_cancelled()
            {
                guard.tx.send_replace(InFlightState::Cancelled);
                return None;
            }
            emit_info(&format_held_log(lookup_id, remaining, song));
            guard
                .tx
                .send_replace(InFlightState::Done(stale_fallback.clone()));
            return stale_fallback;
        }

        match find_cancellable(&self.lrclib, song, &cancel).await {
            Ok(found) => {
                // Do not repopulate memory cache or disk if lookups were disabled, cleared, or
                // reset while the HTTP request was in flight.
                let entry = DiskEntry {
                    version: CACHE_ENTRY_FORMAT,
                    key,
                    lyrics: found.clone(),
                    fetched_at: now,
                    accessed_at: now,
                };
                let config_dir = self.config_dir.clone();
                let cache_dir = self.cache_dir.clone();
                let io_lock = Arc::clone(&self.io_lock);
                let lifecycle = Arc::clone(&self.lifecycle);
                let allowed = Arc::clone(&self.allowed);
                let epoch_ref = Arc::clone(&self.epoch);
                let cache = Arc::clone(&self.cache);
                let usage = Arc::clone(&self.usage);
                let limits = self.limits;
                let write_epoch = expected_epoch.clone();
                let still_valid = tokio::task::spawn_blocking(move || {
                    let _io = io_lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let written = {
                        let _life = lifecycle.lock().unwrap_or_else(PoisonError::into_inner);
                        if !allowed.load(Ordering::SeqCst)
                            || epoch_ref.load(Ordering::SeqCst) != epoch
                        {
                            return false;
                        }
                        cache.put(entry.clone());
                        write_entry_file(&config_dir, &cache_dir, &entry, write_epoch.as_deref())
                    };
                    match written {
                        Ok((written_path, new_size, prev_size)) => {
                            usage.record_write(new_size, prev_size);
                            if usage.needs_eviction(limits) {
                                evict_entries_if_needed(
                                    &config_dir,
                                    &cache_dir,
                                    Some(&written_path),
                                    limits,
                                    &usage,
                                );
                            }
                        }
                        Err(error) => {
                            log::warn!("Could not persist online lyrics cache entry: {error}");
                        }
                    }
                    true
                })
                .await
                .unwrap_or(false);
                let publish = still_valid && {
                    let _life = self
                        .lifecycle
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    self.allowed()
                        && self.epoch.load(Ordering::SeqCst) == epoch
                        && !cancel.is_cancelled()
                };
                if !publish {
                    guard.tx.send_replace(InFlightState::Cancelled);
                    return None;
                }
                guard.tx.send_replace(InFlightState::Done(found.clone()));
                found
            }
            Err(error) => {
                if let Some(wait) = error.retry_after {
                    let mut hold = self
                        .not_before
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if self.allowed() && self.reset_epoch.load(Ordering::SeqCst) == reset_epoch {
                        *hold = Some(self.clock.now() + wait);
                    }
                }
                let cancelled = {
                    let _life = self
                        .lifecycle
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    !self.allowed()
                        || self.epoch.load(Ordering::SeqCst) != epoch
                        || cancel.is_cancelled()
                };
                if cancelled {
                    guard.tx.send_replace(InFlightState::Cancelled);
                    return None;
                }
                emit_warn(&format_failure_log(lookup_id, song, &error));
                guard
                    .tx
                    .send_replace(InFlightState::Done(stale_fallback.clone()));
                stale_fallback
            }
        }
    }
}

fn line(start: i32, end: i32, content: String) -> LyricContentLine {
    LyricContentLine {
        start_time: start,
        end_time: end,
        sections: vec![LyricContentLineSection {
            start_time: start,
            end_time: end,
            content,
        }],
    }
}

/// The lines the UI shows for lyrics: timed ones from LRC text; unsynced lyrics, which may
/// still carry times, as the Subsonic library shows them.
pub(crate) fn lines(lyrics: &Lyrics) -> Vec<LyricContentLine> {
    let (Lyrics::Synced(text) | Lyrics::Plain(text)) = lyrics else {
        return Vec::new();
    };
    if let Some(parsed) = parse_lrc(text)
        .ok()
        .map(|parsed| parsed.lyrics)
        .filter(|lines| !lines.is_empty())
    {
        return parsed
            .into_iter()
            .map(|parsed| {
                line(
                    parsed.start_time.into(),
                    parsed.end_time.into(),
                    parsed.text,
                )
            })
            .collect();
    }
    text.lines()
        .filter(|text| !text.trim().is_empty())
        .map(|text| line(0, 0, text.to_owned()))
        .collect()
}

#[cfg(test)]
mod test_log {
    use std::sync::{Arc, Mutex};

    tokio::task_local! {
        static CAPTURED: Arc<Mutex<Vec<(&'static str, String)>>>;
    }

    pub(super) async fn capture<F, T>(future: F) -> (T, Vec<(&'static str, String)>)
    where
        F: std::future::Future<Output = T>,
    {
        let sink = Arc::new(Mutex::new(Vec::new()));
        let output = CAPTURED.scope(Arc::clone(&sink), future).await;
        let entries = sink.lock().unwrap().clone();
        (output, entries)
    }

    pub(super) fn record(level: &'static str, message: &str) {
        let _ = CAPTURED.try_with(|sink| {
            sink.lock().unwrap().push((level, message.to_owned()));
        });
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::sync::Mutex;

    use super::*;

    type Scripted = Vec<(String, Option<(u16, String)>)>;

    /// Where the fake answers, which is not LRCLIB's own address.
    pub(crate) const FAKE_BASE_URL: &str = "http://lrclib.test";

    /// Answers by a path prefix, and counts what it was asked.
    #[derive(Default)]
    pub(crate) struct FakeLrclib {
        answers: Mutex<Scripted>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeLrclib {
        /// Looking lyrics up at this fake.
        pub(crate) fn lrclib(self: &Arc<Self>) -> Lrclib {
            Lrclib::new(Arc::clone(self) as Arc<dyn LrclibHttp>, FAKE_BASE_URL)
        }

        /// Answers requests whose address starts with `prefix`; `None` fails to connect.
        pub(crate) fn answer(&self, prefix: &str, answer: Option<(u16, &str)>) {
            let mut answers = self.answers.lock().unwrap();
            answers.retain(|(kept, _)| kept != prefix);
            answers.push((
                prefix.to_owned(),
                answer.map(|(status, body)| (status, body.to_owned())),
            ));
        }

        pub(crate) fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl LrclibHttp for FakeLrclib {
        fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
            self.asked.lock().unwrap().push(url.to_owned());
            // An address elsewhere reaches nothing.
            let answer = url.strip_prefix(FAKE_BASE_URL).and_then(|path| {
                self.answers
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(prefix, _)| path.starts_with(prefix.as_str()))
                    .map(|(_, answer)| answer.clone())
            });
            Box::pin(async move {
                match answer {
                    Some(Some((status, body))) => Ok(HttpAnswer {
                        status,
                        body,
                        retry_after: None,
                    }),
                    Some(None) | None => Err(TransportError {
                        phase: Phase::Send,
                        kind: FailureKind::Connect,
                        cause: "no connection".into(),
                    }
                    .into()),
                }
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeLrclib;
    use super::*;

    fn song(seconds: u64) -> SongQuery {
        SongQuery {
            title: "Night & Day".into(),
            artist: "Some Artist".into(),
            album: Some("The Album".into()),
            duration: Some(Duration::from_secs(seconds)),
        }
    }

    const SYNCED: &str = r#"{"duration":200.0,"instrumental":false,"plainLyrics":"one\ntwo","syncedLyrics":"[00:01.00]one\n[00:03.50]two"}"#;

    #[tokio::test]
    async fn a_song_is_asked_for_by_its_facts_with_the_duration_in_whole_seconds() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        let found = find(&http.lrclib(), &song(200)).await.unwrap();
        assert!(matches!(found, Some(Lyrics::Synced(_))));
        let asked = http.asked();
        assert_eq!(asked.len(), 1);
        // The database is asked where it was set up to answer.
        assert!(
            asked[0].starts_with("http://lrclib.test/api/get?"),
            "{asked:?}"
        );
        assert!(asked[0].contains("track_name=Night+%26+Day"), "{asked:?}");
        assert!(asked[0].contains("artist_name=Some+Artist"), "{asked:?}");
        assert!(asked[0].contains("album_name=The+Album"), "{asked:?}");
        assert!(asked[0].ends_with("&duration=200"), "{asked:?}");
    }

    #[tokio::test]
    async fn synced_lyrics_become_timed_lines() {
        let lines = lines(&Lyrics::Synced("[00:01.00]one\n[00:03.50]two".into()));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].sections[0].content, "one");
        assert_eq!(lines[0].start_time, 1000);
        assert_eq!(lines[1].start_time, 3500);
    }

    #[tokio::test]
    async fn plain_lyrics_become_untimed_lines() {
        let lines = lines(&Lyrics::Plain("one\n\ntwo".into()));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].sections[0].content, "two");
        assert_eq!((lines[1].start_time, lines[1].end_time), (0, 0));
    }

    #[tokio::test]
    async fn plain_lyrics_are_used_when_nothing_is_synced_and_instrumentals_are_told_so() {
        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"one\ntwo","syncedLyrics":null}"#,
            )),
        );
        assert_eq!(
            find(&http.lrclib(), &song(200)).await.unwrap(),
            Some(Lyrics::Plain("one\ntwo".into()))
        );
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":true,"plainLyrics":"la","syncedLyrics":"[00:01.00]la"}"#,
            )),
        );
        assert_eq!(
            find(&http.lrclib(), &song(200)).await.unwrap(),
            Some(Lyrics::Instrumental)
        );
        assert!(lines(&Lyrics::Instrumental).is_empty());
    }

    #[tokio::test]
    async fn a_rate_limit_is_an_error_that_names_the_wait() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((429, "")));
        let error = find(&http.lrclib(), &song(200)).await.unwrap_err();
        assert_eq!(error.endpoint, Endpoint::Get);
        assert_eq!(error.phase, Phase::Status);
        assert_eq!(error.kind, FailureKind::RateLimited);
        assert_eq!(error.retry_after, Some(DEFAULT_RETRY_AFTER));
        assert_eq!(http.asked().len(), 1);
        let answer = HttpAnswer {
            status: 429,
            body: String::new(),
            retry_after: Some(7),
        };
        let error = LookupError::from_status(Endpoint::Get, Duration::from_millis(12), &answer);
        assert_eq!(error.kind, FailureKind::RateLimited);
        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
        assert!(
            error.cause.contains("429") && error.cause.contains("7s"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn without_an_exact_match_the_search_gives_the_first_result_of_the_right_length() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((404, "{}")));
        http.answer(
            "/api/search",
            Some((
                200,
                r#"[
                    {"trackName":"Night & Day","duration":260,"instrumental":false,"plainLyrics":"wrong length","syncedLyrics":null},
                    {"trackName":"Night & Day","duration":199,"instrumental":false,"plainLyrics":null,"syncedLyrics":null},
                    {"trackName":" night & DAY ","duration":201.5,"instrumental":false,"plainLyrics":"right","syncedLyrics":null},
                    {"trackName":"Night & Day","duration":200,"instrumental":false,"plainLyrics":"later","syncedLyrics":null}
                ]"#,
            )),
        );
        assert_eq!(
            find(&http.lrclib(), &song(200)).await.unwrap(),
            Some(Lyrics::Plain("right".into()))
        );
        let asked = http.asked();
        assert_eq!(asked.len(), 2);
        assert!(asked[1].starts_with("http://lrclib.test/api/search?track_name="));
        assert!(!asked[1].contains("duration"), "{asked:?}");
    }

    #[tokio::test]
    async fn nothing_anywhere_is_no_lyrics_and_a_failure_is_an_error() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((404, "{}")));
        http.answer("/api/search", Some((200, "[]")));
        assert_eq!(find(&http.lrclib(), &song(200)).await.unwrap(), None);
        http.answer("/api/search", Some((500, "")));
        assert!(find(&http.lrclib(), &song(200)).await.is_err());
        http.answer("/api/get", Some((503, "")));
        assert!(find(&http.lrclib(), &song(200)).await.is_err());
        http.answer("/api/get", None);
        assert!(find(&http.lrclib(), &song(200)).await.is_err());
    }

    #[test]
    fn cache_ttls_distinguish_lyrics_instrumental_and_misses() {
        let cache = LyricsCache::default();
        let entry = |key: &str, lyrics: Option<Lyrics>, at: u64| DiskEntry {
            version: CACHE_ENTRY_FORMAT,
            key: key.to_owned(),
            lyrics,
            fetched_at: at,
            accessed_at: at,
        };
        cache.put(entry("miss", None, 1000));
        cache.put(entry("plain", Some(Lyrics::Plain("x".into())), 1000));
        cache.put(entry("inst", Some(Lyrics::Instrumental), 1000));

        assert!(matches!(cache.known("miss", 1000 + 60), Known::Missing));
        assert!(matches!(
            cache.known("miss", 1000 + MISS_RETRY_SECONDS),
            Known::Unknown
        ));
        assert!(matches!(
            cache.known("inst", 1000 + INSTRUMENTAL_TTL_SECONDS - 1),
            Known::Lyrics {
                lyrics: Lyrics::Instrumental,
                ..
            }
        ));
        assert!(matches!(
            cache.known("inst", 1000 + INSTRUMENTAL_TTL_SECONDS),
            Known::Unknown
        ));
        assert!(matches!(
            cache.known("plain", 1000 + LYRICS_TTL_SECONDS - 1),
            Known::Lyrics { .. }
        ));
        assert!(matches!(
            cache.known("plain", 1000 + LYRICS_TTL_SECONDS),
            Known::StaleLyrics(Lyrics::Plain(_))
        ));
        assert!(matches!(cache.known("missing_key", 1000), Known::Unknown));
    }

    #[tokio::test]
    async fn the_search_is_skipped_without_a_duration_and_takes_only_the_same_title() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((404, "{}")));
        http.answer(
            "/api/search",
            Some((
                200,
                r#"[
                    {"trackName":"Another Song","duration":200,"instrumental":false,"plainLyrics":"other","syncedLyrics":null},
                    {"instrumental":false,"plainLyrics":"unnamed","syncedLyrics":null},
                    {"trackName":"NIGHT & day","duration":200,"instrumental":false,"plainLyrics":"same","syncedLyrics":null}
                ]"#,
            )),
        );
        let mut unknown_length = song(200);
        unknown_length.duration = None;
        assert_eq!(find(&http.lrclib(), &unknown_length).await.unwrap(), None);
        assert_eq!(http.asked().len(), 1);
        assert_eq!(
            find(&http.lrclib(), &song(200)).await.unwrap(),
            Some(Lyrics::Plain("same".into()))
        );
    }

    #[tokio::test]
    async fn a_search_result_without_a_length_is_not_taken_for_a_song_of_known_length() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((404, "{}")));
        http.answer(
            "/api/search",
            Some((
                200,
                r#"[
                    {"trackName":"Night & Day","instrumental":false,"plainLyrics":"no length","syncedLyrics":null},
                    {"trackName":"Night & Day","duration":200,"instrumental":false,"plainLyrics":"right","syncedLyrics":null}
                ]"#,
            )),
        );
        assert_eq!(
            find(&http.lrclib(), &song(200)).await.unwrap(),
            Some(Lyrics::Plain("right".into()))
        );
    }

    #[tokio::test]
    async fn a_song_without_an_artist_or_title_is_not_looked_up() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        let mut nameless = song(200);
        nameless.artist = "  ".into();
        assert_eq!(find(&http.lrclib(), &nameless).await.unwrap(), None);
        nameless = song(200);
        nameless.title.clear();
        assert_eq!(find(&http.lrclib(), &nameless).await.unwrap(), None);
        assert!(http.asked().is_empty());
    }

    #[tokio::test]
    async fn a_bad_request_is_a_miss_not_an_error() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((400, "{}")));
        http.answer("/api/search", Some((400, "{}")));
        assert_eq!(find(&http.lrclib(), &song(200)).await.unwrap(), None);
        http.answer("/api/get", Some((404, "{}")));
        assert_eq!(find(&http.lrclib(), &song(200)).await.unwrap(), None);
    }

    /// A clock that does not move.
    struct Still(Instant);

    impl Clock for Still {
        fn now(&self) -> Instant {
            self.0
        }

        fn system_time(&self) -> std::time::SystemTime {
            std::time::SystemTime::UNIX_EPOCH
        }
    }

    #[tokio::test]
    async fn lookups_stopped_while_the_answers_kept_are_read_ask_nothing() {
        use futures::FutureExt;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(Still(Instant::now())),
        );
        lyrics.set_allowed(true);
        // Migration is in progress, as the first lookup waits for it, until the test lets it end.
        let migration_guard = lyrics.migration_lock.lock().await;
        let song = song(200);
        let mut lookup = Box::pin(lyrics.lyrics_of(&song));
        assert!(lookup.as_mut().now_or_never().is_none());
        // The user stops the lookups meanwhile.
        lyrics.set_allowed(false);
        drop(migration_guard);
        assert_eq!(lookup.await, None);
        assert!(http.asked().is_empty());
    }

    #[test]
    fn cache_key_normalises_metadata_and_distinguishes_edited_tags() {
        let a = SongQuery {
            title: "  Night & Day ".into(),
            artist: "Some Artist".into(),
            album: Some(" The Album ".into()),
            duration: Some(Duration::from_millis(200_400)),
        };
        let b = SongQuery {
            title: "night & day".into(),
            artist: " SOME ARTIST ".into(),
            album: Some("the album".into()),
            duration: Some(Duration::from_secs(200)),
        };
        assert_eq!(a.cache_key(), b.cache_key());

        let edited_title = SongQuery {
            title: "Night and Day".into(),
            ..b.clone()
        };
        assert_ne!(a.cache_key(), edited_title.cache_key());

        let no_album_a = SongQuery {
            album: None,
            ..b.clone()
        };
        let no_album_b = SongQuery {
            album: Some("   ".into()),
            ..b.clone()
        };
        assert_eq!(no_album_a.cache_key(), no_album_b.cache_key());
        assert_ne!(no_album_a.cache_key(), a.cache_key());
    }

    #[tokio::test]
    async fn online_lyrics_deduplicates_equivalent_queries_and_resets_folder() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(Still(Instant::now())),
        );
        assert!(lyrics.allowed());

        let first = song(200);
        let same_other_case = SongQuery {
            title: "  NIGHT & DAY ".into(),
            artist: "some artist".into(),
            album: Some("the album".into()),
            duration: Some(Duration::from_millis(199_800)),
        };
        assert!(matches!(
            lyrics.lyrics_of(&first).await,
            Some(Lyrics::Synced(_))
        ));
        assert!(matches!(
            lyrics.lyrics_of(&same_other_case).await,
            Some(Lyrics::Synced(_))
        ));
        assert_eq!(http.asked().len(), 1);

        // Editing a tag misses the old cache entry and queries LRCLIB again.
        let edited = SongQuery {
            album: Some("Deluxe Edition".into()),
            ..first
        };
        assert!(matches!(
            lyrics.lyrics_of(&edited).await,
            Some(Lyrics::Synced(_))
        ));
        assert_eq!(http.asked().len(), 2);

        // Reset clears in-memory state, disables lookups, and removes both config and cache folders.
        lyrics.reset().await.unwrap();
        assert!(!lyrics.allowed());
        assert!(!kept_lyrics_folder(&config_dir).exists());
        assert!(!cache_root(&cache_dir).exists());
        assert!(!online_lyrics::allowed(&config_dir));
    }

    #[tokio::test]
    async fn opt_out_or_reset_while_lookup_is_in_flight_does_not_cache_result() {
        use tokio::sync::Notify;

        struct BlockingLrclib {
            started: Arc<Notify>,
            release: Arc<Notify>,
        }

        impl LrclibHttp for BlockingLrclib {
            fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
                Box::pin(async {
                    self.started.notify_one();
                    self.release.notified().await;
                    Ok(HttpAnswer {
                        status: 200,
                        body: SYNCED.to_owned(),
                        retry_after: None,
                    })
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let client = Lrclib::new(
            Arc::new(BlockingLrclib {
                started: Arc::clone(&started),
                release: Arc::clone(&release),
            }),
            "https://lrclib.test",
        );
        let lyrics = Arc::new(OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            client,
            Arc::new(Still(Instant::now())),
        ));

        let query = song(200);
        let lookup = {
            let lyrics = Arc::clone(&lyrics);
            let query = query.clone();
            tokio::spawn(async move { lyrics.lyrics_of(&query).await })
        };

        started.notified().await;
        lyrics.set_allowed(false);
        assert!(lookup.await.unwrap().is_none());
        // Memory cache must remain empty (Unknown) so re-enabling does not serve stale data
        // cached after opt-out, and no sharded entry file was written.
        assert!(matches!(
            lyrics.cache.known(&query.cache_key(), 0),
            Known::Unknown
        ));
        assert!(!cache_entry_path(&cache_dir, &query.cache_key()).exists());

        // Same invariant when clear_cache() runs while a lookup is in flight.
        lyrics.set_allowed(true);
        let lookup = {
            let lyrics = Arc::clone(&lyrics);
            let query = query.clone();
            tokio::spawn(async move { lyrics.lyrics_of(&query).await })
        };
        started.notified().await;
        lyrics.clear_cache().await.unwrap();
        assert!(lookup.await.unwrap().is_none());
        assert!(matches!(
            lyrics.cache.known(&query.cache_key(), 0),
            Known::Unknown
        ));
        assert!(!cache_entry_path(&cache_dir, &query.cache_key()).exists());
        assert!(lyrics.allowed());
        assert!(online_lyrics::allowed(&config_dir));

        // Same invariant when reset() runs while a lookup is in flight.
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        lyrics.set_allowed(true);
        let lookup = {
            let lyrics = Arc::clone(&lyrics);
            let query = query.clone();
            tokio::spawn(async move { lyrics.lyrics_of(&query).await })
        };
        started.notified().await;
        lyrics.reset().await.unwrap();
        assert!(lookup.await.unwrap().is_none());
        assert!(matches!(
            lyrics.cache.known(&query.cache_key(), 0),
            Known::Unknown
        ));
        assert!(!kept_lyrics_folder(&config_dir).exists());
        assert!(!cache_root(&cache_dir).exists());
        let _ = release;
    }

    #[test]
    fn disk_entry_round_trips_and_rejects_wrong_version_or_key() {
        let dir = tempfile::tempdir().unwrap();
        let entry = DiskEntry {
            version: CACHE_ENTRY_FORMAT,
            key: "k1".into(),
            lyrics: Some(Lyrics::Plain("hello".into())),
            fetched_at: 1000,
            accessed_at: 1005,
        };
        let (path, _, _) = write_entry_file(dir.path(), dir.path(), &entry, None).unwrap();
        assert!(read_entry_file(&path, "k1").is_some());
        assert!(read_entry_file(&path, "wrong-key").is_none());
        assert!(!path.exists());

        let old_ver = DiskEntry {
            version: 1,
            key: "k2".into(),
            lyrics: Some(Lyrics::Plain("old".into())),
            fetched_at: 1000,
            accessed_at: 1000,
        };
        let (path2, _, _) = write_entry_file(dir.path(), dir.path(), &old_ver, None).unwrap();
        assert!(read_entry_file(&path2, "k2").is_none());
        assert!(!path2.exists());

        let corrupt_path = cache_entry_path(dir.path(), "k3");
        fs::create_dir_all(corrupt_path.parent().unwrap()).unwrap();
        fs::write(&corrupt_path, b"{broken").unwrap();
        assert!(read_entry_file(&corrupt_path, "k3").is_none());
        assert!(!corrupt_path.exists());
    }

    /// A clock tests can advance manually.
    struct ManualClock(Mutex<Instant>);

    impl ManualClock {
        fn new() -> Self {
            Self(Mutex::new(Instant::now()))
        }

        fn advance(&self, by: Duration) {
            *self.0.lock().unwrap() += by;
        }
    }

    impl Clock for ManualClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }

        fn system_time(&self) -> std::time::SystemTime {
            UNIX_EPOCH
        }
    }

    const SECRET_TITLE: &str = "SecretSongTitleXYZ";
    const SECRET_ARTIST: &str = "SecretArtistNameXYZ";
    const SECRET_ALBUM: &str = "SecretAlbumNameXYZ";

    fn secret_song() -> SongQuery {
        SongQuery {
            title: SECRET_TITLE.into(),
            artist: SECRET_ARTIST.into(),
            album: Some(SECRET_ALBUM.into()),
            duration: Some(Duration::from_secs(200)),
        }
    }

    fn assert_privacy_clean(text: &str) {
        for forbidden in [
            SECRET_TITLE,
            SECRET_ARTIST,
            SECRET_ALBUM,
            "track_name=",
            "artist_name=",
            "album_name=",
            "http://",
            "https://",
        ] {
            assert!(
                !text.contains(forbidden),
                "diagnostic leaked {forbidden:?}: {text}"
            );
        }
    }

    fn reqwest_lrclib(base_url: String, timeout: Duration) -> Lrclib {
        Lrclib::new(Arc::new(ReqwestLrclib::for_test(timeout)), base_url)
    }

    async fn spawn_raw_server<F, Fut>(handler: F) -> (String, tokio::task::JoinHandle<()>)
    where
        F: Fn(tokio::net::TcpStream) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    handler(stream).await;
                });
            }
        });
        (format!("http://{addr}"), task)
    }

    async fn read_request_line(stream: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;

        let mut buf = vec![0u8; 4096];
        let mut read = 0;
        loop {
            let n = stream.read(&mut buf[read..]).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            read += n;
            if buf[..read].windows(4).any(|w| w == b"\r\n\r\n") || read == buf.len() {
                break;
            }
        }
        String::from_utf8_lossy(&buf[..read])
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn sanitize_urls_redacts_http_https_and_schemeless_query_urls() {
        let raw = "error sending request for url (https://lrclib.net/api/get?track_name=Secret&artist_name=Artist): timed out after http://127.0.0.1:8080/api/search?track_name=Other and lrclib.net/api/get?track_name=Secret&artist_name=Artist";
        let sanitized = sanitize_urls(raw);
        assert_eq!(
            sanitized,
            "error sending request for url (<redacted-url>): timed out after <redacted-url> and <redacted-url>"
        );
        assert_eq!(
            single_line("bad\r\nline\x1b[31mred\x1b[0m\x07bell"),
            "bad  linered bell"
        );
    }

    #[tokio::test]
    async fn reqwest_timeout_reports_endpoint_phase_kind_and_cause_without_url() {
        let (base_url, server) = spawn_raw_server(|mut stream| async move {
            let _ = read_request_line(&mut stream).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            reqwest_lrclib(base_url, Duration::from_millis(80)),
            Arc::new(Still(Instant::now())),
        );
        lyrics.set_allowed(true);

        let song = secret_song();
        let (result, logs) = test_log::capture(lyrics.lyrics_of(&song)).await;
        assert_eq!(result, None);
        assert_eq!(logs.len(), 1, "{logs:?}");
        let (level, msg) = &logs[0];
        assert_eq!(*level, "WARN");
        assert!(msg.contains("Lyrics lookup #"), "{msg}");
        assert!(msg.contains("endpoint=/api/get"), "{msg}");
        assert!(msg.contains("phase=send"), "{msg}");
        assert!(msg.contains("kind=timeout"), "{msg}");
        assert!(msg.contains("elapsed_ms="), "{msg}");
        assert!(msg.contains("cause="), "{msg}");
        assert!(msg.contains("timed out"), "{msg}");
        assert!(msg.contains("has_album=true"), "{msg}");
        assert!(msg.contains("has_duration=true"), "{msg}");
        assert_privacy_clean(msg);

        server.abort();
    }

    #[tokio::test]
    async fn reqwest_connect_failure_reports_connect_cause_without_url() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let lrclib = reqwest_lrclib(format!("http://{addr}"), Duration::from_secs(5));
        let song = secret_song();
        let error = find(&lrclib, &song).await.unwrap_err();
        assert_eq!(error.endpoint, Endpoint::Get);
        assert_eq!(error.phase, Phase::Send);
        assert_eq!(error.kind, FailureKind::Connect);
        let display = error.to_string();
        let debug = format!("{error:?}");
        assert!(display.contains("endpoint=/api/get"), "{display}");
        assert!(display.contains("phase=send"), "{display}");
        assert!(display.contains("kind=connect"), "{display}");
        assert!(display.contains("elapsed_ms="), "{display}");
        let cause_lower = error.cause.to_lowercase();
        assert!(
            cause_lower.contains("connect") || cause_lower.contains("refused"),
            "{}",
            error.cause
        );
        assert_privacy_clean(&display);
        assert_privacy_clean(&debug);
    }

    #[tokio::test]
    async fn reqwest_truncated_body_reports_body_transport_cause_without_url() {
        use tokio::io::AsyncWriteExt;

        let (base_url, server) = spawn_raw_server(|mut stream| async move {
            let _ = read_request_line(&mut stream).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: close\r\n\r\n{\"plain",
                )
                .await;
            let _ = stream.shutdown().await;
        })
        .await;

        let lrclib = reqwest_lrclib(base_url, Duration::from_secs(2));
        let error = find(&lrclib, &secret_song()).await.unwrap_err();
        assert_eq!(error.endpoint, Endpoint::Get);
        assert_eq!(error.phase, Phase::Body);
        assert_eq!(error.kind, FailureKind::Transport);
        let display = error.to_string();
        assert!(display.contains("endpoint=/api/get"), "{display}");
        assert!(display.contains("phase=body"), "{display}");
        assert!(display.contains("kind=transport"), "{display}");
        let cause_lower = error.cause.to_lowercase();
        assert!(
            cause_lower.contains("eof")
                || cause_lower.contains("body")
                || cause_lower.contains("incomplete"),
            "{}",
            error.cause
        );
        assert_privacy_clean(&display);
        assert_privacy_clean(&format!("{error:?}"));

        server.abort();
    }

    #[tokio::test]
    async fn http_status_and_decode_failures_preserve_endpoint_kind_and_cause() {
        use tokio::io::AsyncWriteExt;

        let (base_url, server) = spawn_raw_server(|mut stream| async move {
            let line = read_request_line(&mut stream).await;
            let response = if line.starts_with("GET /api/get?") {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 17\r\nConnection: close\r\n\r\n<html>oops</html>"
            };
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            reqwest_lrclib(base_url, Duration::from_secs(2)),
            Arc::new(Still(Instant::now())),
        );
        lyrics.set_allowed(true);

        let mut song = secret_song();
        song.album = None;
        let (result, logs) = test_log::capture(lyrics.lyrics_of(&song)).await;
        assert_eq!(result, None);
        assert_eq!(logs.len(), 1, "{logs:?}");
        let (level, msg) = &logs[0];
        assert_eq!(*level, "WARN");
        assert!(msg.contains("endpoint=/api/search"), "{msg}");
        assert!(msg.contains("phase=decode"), "{msg}");
        assert!(msg.contains("kind=decode"), "{msg}");
        assert!(
            msg.contains("invalid JSON (Syntax) at line 1 column 1"),
            "{msg}"
        );
        assert!(msg.contains("has_album=false"), "{msg}");
        assert!(msg.contains("has_duration=true"), "{msg}");
        assert_privacy_clean(msg);

        server.abort();

        // Wrong-typed JSON string payloads must not echo response text into logs.
        let fake_echo = Arc::new(FakeLrclib::default());
        fake_echo.answer(
            "/api/get",
            Some((200, &format!(r#"{{"duration":"{SECRET_TITLE}"}}"#))),
        );
        let err_data = find(&fake_echo.lrclib(), &secret_song()).await.unwrap_err();
        assert_eq!(err_data.kind, FailureKind::Decode);
        assert!(err_data.cause.contains("Data"), "{}", err_data.cause);
        assert_privacy_clean(&err_data.to_string());

        // Also check HTTP 503 status on /api/get and HTTP 500 on /api/search.
        let fake = Arc::new(FakeLrclib::default());
        fake.answer("/api/get", Some((503, "")));
        let err_get = find(&fake.lrclib(), &secret_song()).await.unwrap_err();
        assert_eq!(err_get.endpoint, Endpoint::Get);
        assert_eq!(err_get.phase, Phase::Status);
        assert_eq!(err_get.kind, FailureKind::Status);
        assert!(err_get.to_string().contains("HTTP 503"), "{err_get}");
        assert_privacy_clean(&err_get.to_string());

        fake.answer("/api/get", Some((404, "{}")));
        fake.answer("/api/search", Some((500, "")));
        let err_search = find(&fake.lrclib(), &secret_song()).await.unwrap_err();
        assert_eq!(err_search.endpoint, Endpoint::Search);
        assert_eq!(err_search.phase, Phase::Status);
        assert_eq!(err_search.kind, FailureKind::Status);
        assert!(err_search.to_string().contains("HTTP 500"), "{err_search}");
        assert_privacy_clean(&err_search.to_string());

        // Also check invalid JSON on /api/get.
        fake.answer("/api/get", Some((200, "{broken")));
        let err_decode = find(&fake.lrclib(), &secret_song()).await.unwrap_err();
        assert_eq!(err_decode.endpoint, Endpoint::Get);
        assert_eq!(err_decode.phase, Phase::Decode);
        assert_eq!(err_decode.kind, FailureKind::Decode);
        assert!(err_decode.cause.contains("line 1"), "{err_decode}");
        assert_privacy_clean(&err_decode.to_string());
    }

    #[tokio::test]
    async fn rate_limit_logs_retry_after_and_skipped_lookups_during_hold() {
        use tokio::io::AsyncWriteExt;

        let (base_url, server) = spawn_raw_server(|mut stream| async move {
            let _ = read_request_line(&mut stream).await;
            let response =
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 45\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        })
        .await;

        let clock = Arc::new(ManualClock::new());
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            reqwest_lrclib(base_url, Duration::from_secs(2)),
            clock.clone(),
        );
        lyrics.set_allowed(true);

        let song = secret_song();
        let (_, logs) = test_log::capture(async {
            assert_eq!(lyrics.lyrics_of(&song).await, None);
            clock.advance(Duration::from_secs(10));
            let mut second_song = secret_song();
            second_song.duration = None;
            assert_eq!(lyrics.lyrics_of(&second_song).await, None);
        })
        .await;

        assert_eq!(logs.len(), 2, "{logs:?}");
        let (first_level, first_msg) = &logs[0];
        assert_eq!(*first_level, "WARN");
        assert!(first_msg.contains("Lyrics lookup #"), "{first_msg}");
        assert!(first_msg.contains("endpoint=/api/get"), "{first_msg}");
        assert!(first_msg.contains("phase=status"), "{first_msg}");
        assert!(first_msg.contains("kind=rate_limited"), "{first_msg}");
        assert!(first_msg.contains("HTTP 429"), "{first_msg}");
        assert!(first_msg.contains("Retry-After: 45s"), "{first_msg}");
        assert_privacy_clean(first_msg);

        let (second_level, second_msg) = &logs[1];
        assert_eq!(*second_level, "INFO");
        assert!(second_msg.contains("Lyrics lookup #"), "{second_msg}");
        assert!(second_msg.contains("skipped"), "{second_msg}");
        assert!(second_msg.contains("remaining_s=35"), "{second_msg}");
        assert!(second_msg.contains("has_album=true"), "{second_msg}");
        assert!(second_msg.contains("has_duration=false"), "{second_msg}");
        assert_privacy_clean(second_msg);

        server.abort();
    }

    #[tokio::test]
    async fn custom_transport_error_is_sanitized_and_classified() {
        struct LeakingTransport;

        impl LrclibHttp for LeakingTransport {
            fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
                let schemeless = url.strip_prefix("https://").unwrap_or(url);
                let message = format!(
                    "socket reset while requesting {url} (and {schemeless})\x1b[31m\nfake line"
                );
                Box::pin(async move { Err(anyhow::anyhow!(message)) })
            }
        }

        let lrclib = Lrclib::new(Arc::new(LeakingTransport), "https://lrclib.test");
        let error = find(&lrclib, &secret_song()).await.unwrap_err();
        assert_eq!(error.endpoint, Endpoint::Get);
        assert_eq!(error.phase, Phase::Send);
        assert_eq!(error.kind, FailureKind::Transport);
        assert!(error.cause.contains("socket reset"), "{error}");
        assert!(error.cause.contains("<redacted-url>"), "{error}");
        let formatted = error.to_string();
        assert!(
            !formatted.contains('\n') && !formatted.contains('\x1b'),
            "{formatted}"
        );
        assert_privacy_clean(&formatted);
        assert_privacy_clean(&format!("{error:?}"));
    }

    #[test]
    fn failure_and_held_logs_report_has_album_as_the_request_sends_it() {
        let error = LookupError {
            endpoint: Endpoint::Get,
            phase: Phase::Send,
            elapsed: Duration::from_millis(5),
            kind: FailureKind::Timeout,
            cause: "timed out".into(),
            retry_after: None,
        };
        let cases: [(Option<&str>, bool); 5] = [
            (None, false),
            (Some(""), false),
            (Some("   "), false),
            (Some("\t\n "), false),
            (Some(" Album "), true),
        ];
        for (album, expected) in cases {
            let song = SongQuery {
                album: album.map(str::to_owned),
                ..song(200)
            };
            let marker = format!("has_album={expected}");
            let failure = format_failure_log(1, &song, &error);
            assert!(failure.contains(&marker), "{album:?}: {failure}");
            let held = format_held_log(2, Duration::from_secs(3), &song);
            assert!(held.contains(&marker), "{album:?}: {held}");
            assert_eq!(
                get_url("https://lrclib.test", &song).contains("&album_name="),
                expected,
                "{album:?}"
            );
        }
    }

    struct SteppedClock {
        instant: Mutex<Instant>,
        unix_secs: AtomicU64,
    }

    impl SteppedClock {
        fn new(unix_secs: u64) -> Self {
            Self {
                instant: Mutex::new(Instant::now()),
                unix_secs: AtomicU64::new(unix_secs),
            }
        }

        fn advance_secs(&self, secs: u64) {
            *self.instant.lock().unwrap() += Duration::from_secs(secs);
            self.unix_secs.fetch_add(secs, Ordering::SeqCst);
        }
    }

    impl Clock for SteppedClock {
        fn now(&self) -> Instant {
            *self.instant.lock().unwrap()
        }

        fn system_time(&self) -> std::time::SystemTime {
            UNIX_EPOCH + Duration::from_secs(self.unix_secs.load(Ordering::SeqCst))
        }
    }

    #[tokio::test]
    async fn legacy_lyrics_json_migrates_to_sharded_cache_without_touching_consent() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();

        let fresh_song = song(200);
        let expired_miss = SongQuery {
            title: "Expired Miss".into(),
            ..song(201)
        };
        let now = 1_700_000_000u64;
        let legacy_json = serde_json::json!({
            "version": 1,
            "account": null,
            "value": {
                fresh_song.cache_key(): {
                    "lyrics": { "Plain": "migrated line" },
                    "at": now - 60
                },
                expired_miss.cache_key(): {
                    "lyrics": null,
                    "at": now - MISS_RETRY_SECONDS - 10
                }
            }
        });
        let legacy_folder = kept_lyrics_folder(&config_dir);
        fs::write(
            legacy_folder.join(LEGACY_LYRICS_FILE),
            serde_json::to_vec(&legacy_json).unwrap(),
        )
        .unwrap();
        fs::write(legacy_folder.join(".lyrics.json.dead.tmp"), b"orphan").unwrap();

        let http = Arc::new(FakeLrclib::default());
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(SteppedClock::new(now)),
        );

        let stats = lyrics.cache_stats().await;
        assert_eq!(stats.cached_tracks, 1);
        assert_eq!(stats.cache_entries, 1);
        assert!(stats.cache_size_bytes > 0);
        assert!(!legacy_folder.join(LEGACY_LYRICS_FILE).exists());
        assert!(!legacy_folder.join(".lyrics.json.dead.tmp").exists());
        assert!(online_lyrics::allowed(&config_dir));
        assert!(cache_entry_path(&cache_dir, &fresh_song.cache_key()).exists());

        // Migrated lyrics are served without asking LRCLIB.
        assert_eq!(
            lyrics.lyrics_of(&fresh_song).await,
            Some(Lyrics::Plain("migrated line".into()))
        );
        assert!(http.asked().is_empty());
    }

    #[tokio::test]
    async fn stale_lyrics_fall_back_on_error_and_rate_limit_and_refresh_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let clock = Arc::new(SteppedClock::new(1_000_000));
        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"old","syncedLyrics":null}"#,
            )),
        );
        let lyrics = OnlineLyrics::new(&config_dir, &cache_dir, http.lrclib(), clock.clone());
        let s = song(200);
        assert_eq!(
            lyrics.lyrics_of(&s).await,
            Some(Lyrics::Plain("old".into()))
        );
        assert_eq!(http.asked().len(), 1);

        // Advance past 30-day TTL: network failure serves stale lyrics.
        clock.advance_secs(LYRICS_TTL_SECONDS + 1);
        http.answer("/api/get", Some((503, "")));
        assert_eq!(
            lyrics.lyrics_of(&s).await,
            Some(Lyrics::Plain("old".into()))
        );
        assert_eq!(http.asked().len(), 2);

        // Rate-limit hold also falls back to stale lyrics without hitting the network again.
        *lyrics.not_before.lock().unwrap() = Some(clock.now() + Duration::from_secs(60));
        assert_eq!(
            lyrics.lyrics_of(&s).await,
            Some(Lyrics::Plain("old".into()))
        );
        assert_eq!(http.asked().len(), 2);

        // Once hold expires and network succeeds, cache refreshes.
        clock.advance_secs(61);
        http.answer("/api/get", Some((200, SYNCED)));
        assert!(matches!(
            lyrics.lyrics_of(&s).await,
            Some(Lyrics::Synced(_))
        ));
        assert_eq!(http.asked().len(), 3);
    }

    #[tokio::test]
    async fn instrumental_expires_after_7_days_and_miss_after_24_hours() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let clock = Arc::new(SteppedClock::new(2_000_000));
        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((200, r#"{"duration":200,"instrumental":true}"#)),
        );
        let lyrics = OnlineLyrics::new(&config_dir, &cache_dir, http.lrclib(), clock.clone());
        let inst = song(200);
        assert_eq!(lyrics.lyrics_of(&inst).await, Some(Lyrics::Instrumental));
        assert_eq!(http.asked().len(), 1);

        clock.advance_secs(INSTRUMENTAL_TTL_SECONDS - 1);
        assert_eq!(lyrics.lyrics_of(&inst).await, Some(Lyrics::Instrumental));
        assert_eq!(http.asked().len(), 1);

        clock.advance_secs(1);
        http.answer("/api/get", Some((200, SYNCED)));
        assert!(matches!(
            lyrics.lyrics_of(&inst).await,
            Some(Lyrics::Synced(_))
        ));
        assert_eq!(http.asked().len(), 2);

        let missing = SongQuery {
            title: "No Lyrics".into(),
            ..song(205)
        };
        http.answer("/api/get", Some((404, "{}")));
        http.answer("/api/search", Some((200, "[]")));
        assert_eq!(lyrics.lyrics_of(&missing).await, None);
        let asked_after_miss = http.asked().len();

        clock.advance_secs(MISS_RETRY_SECONDS - 1);
        assert_eq!(lyrics.lyrics_of(&missing).await, None);
        assert_eq!(http.asked().len(), asked_after_miss);

        clock.advance_secs(1);
        assert_eq!(lyrics.lyrics_of(&missing).await, None);
        assert!(http.asked().len() > asked_after_miss);
    }

    #[tokio::test]
    async fn disk_cache_evicts_by_count_and_bytes_and_reconciles_external_purge() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let clock = Arc::new(SteppedClock::new(3_000_000));
        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"short line","syncedLyrics":null}"#,
            )),
        );
        // Count cap = 2
        let lyrics = OnlineLyrics::new(&config_dir, &cache_dir, http.lrclib(), clock.clone())
            .with_limits(2, 1024 * 1024, 1);

        let s1 = SongQuery {
            title: "One".into(),
            ..song(200)
        };
        let s2 = SongQuery {
            title: "Two".into(),
            ..song(200)
        };
        let s3 = SongQuery {
            title: "Three".into(),
            ..song(200)
        };

        lyrics.lyrics_of(&s1).await.unwrap();
        clock.advance_secs(ACCESS_TOUCH_INTERVAL_SECONDS + 1);
        lyrics.lyrics_of(&s2).await.unwrap();
        clock.advance_secs(ACCESS_TOUCH_INTERVAL_SECONDS + 1);
        // Touch s1 so s2 becomes LRU.
        lyrics.lyrics_of(&s1).await.unwrap();
        clock.advance_secs(ACCESS_TOUCH_INTERVAL_SECONDS + 1);
        lyrics.lyrics_of(&s3).await.unwrap();

        assert_eq!(lyrics.cache_stats().await.cache_entries, 2);
        assert!(cache_entry_path(&cache_dir, &s1.cache_key()).exists());
        assert!(!cache_entry_path(&cache_dir, &s2.cache_key()).exists());
        assert!(cache_entry_path(&cache_dir, &s3.cache_key()).exists());

        // Byte cap: inserting a large entry evicts older entries until within byte bound.
        let large_lyrics = "x".repeat(400);
        let large_body = format!(
            r#"{{"duration":200,"instrumental":false,"plainLyrics":"{large_lyrics}","syncedLyrics":null}}"#
        );
        http.answer("/api/get", Some((200, &large_body)));
        let lyrics_bytes = OnlineLyrics::new(&config_dir, &cache_dir, http.lrclib(), clock.clone())
            .with_limits(10, 600, 1);
        let s4 = SongQuery {
            title: "Four".into(),
            ..song(200)
        };
        lyrics_bytes.lyrics_of(&s4).await.unwrap();
        let stats = lyrics_bytes.cache_stats().await;
        assert_eq!(stats.cache_entries, 1);
        assert!(cache_entry_path(&cache_dir, &s4.cache_key()).exists());

        // External OS cache purge is reconciled accurately by cache_stats().
        fs::remove_dir_all(cache_root(&cache_dir)).unwrap();
        let purged_stats = lyrics_bytes.cache_stats().await;
        assert_eq!(purged_stats, OnlineLyricsCacheStats::default());
        assert!(matches!(
            lyrics_bytes.cache.known(&s4.cache_key(), 3_000_000),
            Known::Unknown
        ));
    }

    #[tokio::test]
    async fn reqwest_body_cap_rejects_oversized_response_without_leaking_url() {
        use tokio::io::AsyncWriteExt;

        let (base_url, server) = spawn_raw_server(|mut stream| async move {
            let _ = read_request_line(&mut stream).await;
            let payload = vec![b'a'; MAX_RESPONSE_BYTES + 1024];
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(&payload).await;
            let _ = stream.shutdown().await;
        })
        .await;

        let lrclib = reqwest_lrclib(base_url, Duration::from_secs(2));
        let error = find(&lrclib, &secret_song()).await.unwrap_err();
        assert_eq!(error.phase, Phase::Body);
        assert_eq!(error.kind, FailureKind::Transport);
        assert!(error.cause.contains("exceeded"), "{}", error.cause);
        assert_privacy_clean(&error.to_string());
        server.abort();

        // Also reject chunked responses without Content-Length when streamed bytes exceed cap.
        let (chunked_url, chunked_server) = spawn_raw_server(|mut stream| async move {
            let _ = read_request_line(&mut stream).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .await;
            let chunk = vec![b'b'; MAX_RESPONSE_BYTES + 16];
            let size_line = format!("{:x}\r\n", chunk.len());
            let _ = stream.write_all(size_line.as_bytes()).await;
            let _ = stream.write_all(&chunk).await;
            let _ = stream.write_all(b"\r\n0\r\n\r\n").await;
            let _ = stream.shutdown().await;
        })
        .await;
        let lrclib = reqwest_lrclib(chunked_url, Duration::from_secs(2));
        let error = find(&lrclib, &secret_song()).await.unwrap_err();
        assert_eq!(error.phase, Phase::Body);
        assert_eq!(error.kind, FailureKind::Transport);
        assert!(error.cause.contains("exceeded"), "{}", error.cause);
        assert_privacy_clean(&error.to_string());
        chunked_server.abort();
    }

    #[tokio::test]
    async fn concurrent_lookups_for_same_song_share_one_http_request() {
        use tokio::sync::Notify;

        struct CountingBlockingLrclib {
            calls: AtomicU64,
            started: Arc<Notify>,
            release: Arc<Notify>,
        }

        impl LrclibHttp for CountingBlockingLrclib {
            fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let started = Arc::clone(&self.started);
                let release = Arc::clone(&self.release);
                Box::pin(async move {
                    started.notify_one();
                    release.notified().await;
                    Ok(HttpAnswer {
                        status: 200,
                        body: SYNCED.to_owned(),
                        retry_after: None,
                    })
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let http = Arc::new(CountingBlockingLrclib {
            calls: AtomicU64::new(0),
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        });
        let lyrics = Arc::new(OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            Lrclib::new(http.clone(), "http://lrclib.test"),
            Arc::new(Still(Instant::now())),
        ));
        let q = song(200);
        let t1 = tokio::spawn({
            let lyrics = Arc::clone(&lyrics);
            let q = q.clone();
            async move { lyrics.lyrics_of(&q).await }
        });
        started.notified().await;
        let t2 = tokio::spawn({
            let lyrics = Arc::clone(&lyrics);
            let q = q.clone();
            async move { lyrics.lyrics_of(&q).await }
        });
        // Deterministically wait until t2 has subscribed as a follower.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let subscribed = lyrics
                .in_flight
                .lock()
                .unwrap()
                .values()
                .any(|tx| tx.receiver_count() >= 1);
            if subscribed {
                break;
            }
            assert!(Instant::now() < deadline, "follower did not subscribe");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        release.notify_waiters();

        let (r1, r2) = (t1.await.unwrap(), t2.await.unwrap());
        assert!(matches!(r1, Some(Lyrics::Synced(_))));
        assert_eq!(r1, r2);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn search_ranking_prefers_artist_then_lyrics_kind_then_album() {
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((404, "{}")));
        http.answer(
            "/api/search",
            Some((
                200,
                r#"[
                    {"trackName":"Night & Day","artistName":"Other","albumName":"Other","duration":200,"syncedLyrics":"[00:01.00]wrong artist synced"},
                    {"trackName":"Night & Day","albumName":"Other","duration":200,"syncedLyrics":"[00:01.00]missing artist synced"},
                    {"trackName":"Night & Day","artistName":"Some Artist","albumName":"Other","duration":200,"plainLyrics":"exact artist plain"},
                    {"trackName":"Night & Day","artistName":"Some Artist","albumName":"The Album","duration":200,"plainLyrics":"exact artist album plain"}
                ]"#,
            )),
        );
        // Exact-artist plain beats wrong-artist and missing-artist synced; album breaks tie.
        assert_eq!(
            find(&http.lrclib(), &song(200)).await.unwrap(),
            Some(Lyrics::Plain("exact artist album plain".into()))
        );

        // When exact-artist synced exists, it beats exact-artist plain and keeps tie order.
        http.answer(
            "/api/search",
            Some((
                200,
                r#"[
                    {"trackName":"Night & Day","artistName":"Some Artist","albumName":"The Album","duration":200,"plainLyrics":"plain"},
                    {"trackName":"Night & Day","artistName":"Some Artist","albumName":"Other","duration":200,"syncedLyrics":"[00:01.00]artist synced"},
                    {"trackName":"Night & Day","artistName":"Some Artist","albumName":"The Album","duration":200,"syncedLyrics":"[00:01.00]exact synced"},
                    {"trackName":"Night & Day","artistName":"Some Artist","albumName":"The Album","duration":200,"syncedLyrics":"[00:01.00]tie later"}
                ]"#,
            )),
        );
        assert_eq!(
            find(&http.lrclib(), &song(200)).await.unwrap(),
            Some(Lyrics::Synced("[00:01.00]exact synced".into()))
        );
    }

    #[tokio::test]
    async fn writes_under_limits_skip_full_disk_scan_and_eviction_cleans_corrupt_entries() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let clock = Arc::new(SteppedClock::new(4_000_000));
        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"compact","syncedLyrics":null}"#,
            )),
        );
        let lyrics = OnlineLyrics::new(&config_dir, &cache_dir, http.lrclib(), clock.clone())
            .with_limits(5, 1024 * 1024, 10);

        // Prime usage_initialized via migration / first write (1 scan).
        let s1 = SongQuery {
            title: "Track 1".into(),
            ..song(200)
        };
        lyrics.lyrics_of(&s1).await.unwrap();
        let scans_after_init = lyrics.usage.scan_count.load(Ordering::Relaxed);
        assert_eq!(scans_after_init, 1);

        // Subsequent writes under limits update approx usage O(1) without scanning disk.
        for i in 2..=5 {
            let s = SongQuery {
                title: format!("Track {i}"),
                ..song(200)
            };
            lyrics.lyrics_of(&s).await.unwrap();
        }
        assert_eq!(
            lyrics.usage.scan_count.load(Ordering::Relaxed),
            scans_after_init
        );
        assert_eq!(lyrics.usage.entries.load(Ordering::Acquire), 5);

        // Plant a corrupt .json file and a wrong-version .json file inside entries/.
        let corrupt = cache_entry_path(&cache_dir, "corrupt-key");
        fs::create_dir_all(corrupt.parent().unwrap()).unwrap();
        fs::write(&corrupt, b"{not json").unwrap();
        let wrong_ver = cache_entry_path(&cache_dir, "wrong-ver-key");
        fs::create_dir_all(wrong_ver.parent().unwrap()).unwrap();
        fs::write(
            &wrong_ver,
            br#"{"version":1,"key":"wrong-ver-key","lyrics":null,"fetched_at":1,"accessed_at":1}"#,
        )
        .unwrap();

        // The 6th write exceeds max_entries (5) -> triggers 1 full scan + eviction + cleanup.
        let s6 = SongQuery {
            title: "Track 6".into(),
            ..song(200)
        };
        lyrics.lyrics_of(&s6).await.unwrap();
        assert_eq!(
            lyrics.usage.scan_count.load(Ordering::Relaxed),
            scans_after_init + 1
        );
        assert!(!corrupt.exists());
        assert!(!wrong_ver.exists());
        assert_eq!(lyrics.usage.entries.load(Ordering::Acquire), 5);
        assert_eq!(lyrics.cache_stats().await.cache_entries, 5);
    }

    #[tokio::test]
    async fn clear_cache_returns_error_when_legacy_lyrics_json_cannot_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();

        // Place a non-empty directory at legacy `lyrics.json` so `remove_file` fails cleanly
        // even when running as root.
        let legacy_path = kept_lyrics_folder(&config_dir).join(LEGACY_LYRICS_FILE);
        fs::create_dir_all(legacy_path.join("blocker")).unwrap();

        let http = Arc::new(FakeLrclib::default());
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(Still(Instant::now())),
        );
        let err = lyrics.clear_cache().await.unwrap_err();
        assert!(
            format!("{err:#}").contains("legacy online lyrics cache file"),
            "{err:#}"
        );
        assert!(legacy_path.exists());
        // Consent remains intact.
        assert!(online_lyrics::allowed(&config_dir));
    }

    #[tokio::test]
    async fn opt_out_or_reset_during_get_cancels_before_search() {
        use tokio::sync::Notify;

        struct BlockingNotFoundLrclib {
            calls: Mutex<Vec<String>>,
            started: Arc<Notify>,
            release: Arc<Notify>,
        }

        impl LrclibHttp for BlockingNotFoundLrclib {
            fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
                self.calls.lock().unwrap().push(url.to_owned());
                let started = Arc::clone(&self.started);
                let release = Arc::clone(&self.release);
                Box::pin(async move {
                    started.notify_one();
                    release.notified().await;
                    Ok(HttpAnswer {
                        status: 404,
                        body: "{}".into(),
                        retry_after: None,
                    })
                })
            }
        }

        for do_reset in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let config_dir = dir.path().join("config");
            let cache_dir = dir.path().join("cache");
            online_lyrics::set_allowed(&config_dir, true).unwrap();
            let started = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let http = Arc::new(BlockingNotFoundLrclib {
                calls: Mutex::new(Vec::new()),
                started: Arc::clone(&started),
                release: Arc::clone(&release),
            });
            let lyrics = Arc::new(OnlineLyrics::new(
                &config_dir,
                &cache_dir,
                Lrclib::new(http.clone(), "http://lrclib.test"),
                Arc::new(Still(Instant::now())),
            ));
            let q = song(200);
            let task = tokio::spawn({
                let lyrics = Arc::clone(&lyrics);
                let q = q.clone();
                async move { lyrics.lyrics_of(&q).await }
            });
            started.notified().await;
            if do_reset {
                lyrics.reset().await.unwrap();
            } else {
                lyrics.set_allowed(false);
            }
            release.notify_waiters();
            assert_eq!(task.await.unwrap(), None);
            let calls = http.calls.lock().unwrap().clone();
            assert_eq!(
                calls.len(),
                1,
                "do_reset={do_reset}: /api/search must never fire: {calls:?}"
            );
            assert!(calls[0].contains("/api/get?"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn clear_cache_with_symlinked_cache_dir_preserves_consent() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_link = dir.path().join("cache-link");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        symlink(&config_dir, &cache_link).unwrap();

        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_link,
            http.lrclib(),
            Arc::new(Still(Instant::now())),
        );
        assert!(lyrics.lyrics_of(&song(200)).await.is_some());
        assert_eq!(lyrics.cache_stats().await.cache_entries, 1);

        let cleared = lyrics.clear_cache().await.unwrap();
        assert_eq!(cleared.cache_entries, 0);
        assert!(lyrics.allowed());
        assert!(online_lyrics::allowed(&config_dir));
        assert!(
            kept_lyrics_folder(&config_dir)
                .join("consent.json")
                .exists()
        );
    }

    #[tokio::test]
    async fn aborted_in_flight_leader_lets_follower_take_over() {
        use tokio::sync::Notify;

        struct AbortAwareLrclib {
            calls: AtomicU64,
            first_started: Arc<Notify>,
            release_first: Arc<Notify>,
        }

        impl LrclibHttp for AbortAwareLrclib {
            fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                let first_started = Arc::clone(&self.first_started);
                let release_first = Arc::clone(&self.release_first);
                Box::pin(async move {
                    if n == 0 {
                        first_started.notify_one();
                        release_first.notified().await;
                    }
                    Ok(HttpAnswer {
                        status: 200,
                        body: SYNCED.to_owned(),
                        retry_after: None,
                    })
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let first_started = Arc::new(Notify::new());
        let release_first = Arc::new(Notify::new());
        let http = Arc::new(AbortAwareLrclib {
            calls: AtomicU64::new(0),
            first_started: Arc::clone(&first_started),
            release_first: Arc::clone(&release_first),
        });
        let lyrics = Arc::new(OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            Lrclib::new(http.clone(), "http://lrclib.test"),
            Arc::new(Still(Instant::now())),
        ));
        let q = song(200);
        let leader = tokio::spawn({
            let lyrics = Arc::clone(&lyrics);
            let q = q.clone();
            async move { lyrics.lyrics_of(&q).await }
        });
        first_started.notified().await;
        let follower = tokio::spawn({
            let lyrics = Arc::clone(&lyrics);
            let q = q.clone();
            async move { lyrics.lyrics_of(&q).await }
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if lyrics
                .in_flight
                .lock()
                .unwrap()
                .values()
                .any(|tx| tx.receiver_count() >= 1)
            {
                break;
            }
            assert!(Instant::now() < deadline, "follower did not subscribe");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        leader.abort();
        let _ = leader.await;

        let result = follower.await.unwrap();
        assert!(matches!(result, Some(Lyrics::Synced(_))), "{result:?}");
        assert_eq!(http.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn stale_refresh_error_after_clear_returns_none_and_late_429_after_reset_does_not_arm_hold()
     {
        use tokio::sync::Notify;

        struct ScriptedBlockingLrclib {
            status: AtomicU64,
            retry_after: Mutex<Option<u64>>,
            started: Arc<Notify>,
            release: Arc<Notify>,
        }

        impl LrclibHttp for ScriptedBlockingLrclib {
            fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<HttpAnswer>> {
                let status = self.status.load(Ordering::SeqCst) as u16;
                let retry_after = *self.retry_after.lock().unwrap();
                let started = Arc::clone(&self.started);
                let release = Arc::clone(&self.release);
                Box::pin(async move {
                    started.notify_one();
                    release.notified().await;
                    Ok(HttpAnswer {
                        status,
                        body: if status == 200 {
                            r#"{"duration":200,"plainLyrics":"stale"}"#.into()
                        } else {
                            String::new()
                        },
                        retry_after,
                    })
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let clock = Arc::new(SteppedClock::new(5_000_000));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let http = Arc::new(ScriptedBlockingLrclib {
            status: AtomicU64::new(200),
            retry_after: Mutex::new(None),
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        });
        let lyrics = Arc::new(OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            Lrclib::new(http.clone(), "http://lrclib.test"),
            clock.clone(),
        ));
        let q = song(200);
        // Populate stale entry.
        let seed_task = tokio::spawn({
            let lyrics = Arc::clone(&lyrics);
            let q = q.clone();
            async move { lyrics.lyrics_of(&q).await }
        });
        started.notified().await;
        release.notify_waiters();
        assert_eq!(
            seed_task.await.unwrap(),
            Some(Lyrics::Plain("stale".into()))
        );

        // Advance past TTL, trigger 503 during refresh, clear cache while in flight -> None.
        clock.advance_secs(LYRICS_TTL_SECONDS + 1);
        http.status.store(503, Ordering::SeqCst);
        let refresh = tokio::spawn({
            let lyrics = Arc::clone(&lyrics);
            let q = q.clone();
            async move { lyrics.lyrics_of(&q).await }
        });
        started.notified().await;
        lyrics.clear_cache().await.unwrap();
        release.notify_waiters();
        assert_eq!(refresh.await.unwrap(), None);

        // Late 429 returning after reset() must NOT arm not_before.
        http.status.store(429, Ordering::SeqCst);
        *http.retry_after.lock().unwrap() = Some(120);
        let late_429 = tokio::spawn({
            let lyrics = Arc::clone(&lyrics);
            let q = q.clone();
            async move { lyrics.lyrics_of(&q).await }
        });
        started.notified().await;
        lyrics.reset().await.unwrap();
        release.notify_waiters();
        assert_eq!(late_429.await.unwrap(), None);
        assert!(lyrics.not_before.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn legacy_migration_preserves_newer_sharded_entry_and_keeps_file_on_write_error() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let now = 6_000_000u64;

        let kept_song = SongQuery {
            title: "Kept Newer".into(),
            ..song(200)
        };
        let blocked_song = SongQuery {
            title: "Blocked".into(),
            ..song(201)
        };

        // Pre-populate a newer sharded entry for kept_song.
        let newer = DiskEntry {
            version: CACHE_ENTRY_FORMAT,
            key: kept_song.cache_key(),
            lyrics: Some(Lyrics::Plain("newer sharded".into())),
            fetched_at: now - 10,
            accessed_at: now - 10,
        };
        let ConsentCacheEpoch::Present(test_epoch) = online_lyrics::read_cache_epoch(&config_dir)
        else {
            panic!("expected Present cache_epoch after set_allowed(true)");
        };
        write_entry_file(&config_dir, &cache_dir, &newer, Some(&test_epoch)).unwrap();

        // Block blocked_song's target path with a directory so writing fails.
        let blocked_path = cache_entry_path(&cache_dir, &blocked_song.cache_key());
        fs::create_dir_all(blocked_path.join("blocker")).unwrap();

        let legacy_json = serde_json::json!({
            "version": 1,
            "account": null,
            "value": {
                kept_song.cache_key(): { "lyrics": { "Plain": "older legacy" }, "at": now - 600 },
                blocked_song.cache_key(): { "lyrics": { "Plain": "blocked legacy" }, "at": now - 60 }
            }
        });
        let legacy_path = kept_lyrics_folder(&config_dir).join(LEGACY_LYRICS_FILE);
        fs::write(&legacy_path, serde_json::to_vec(&legacy_json).unwrap()).unwrap();

        let http = Arc::new(FakeLrclib::default());
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(SteppedClock::new(now)),
        );
        // Legacy file must remain because blocked_song failed to write, and migrated stays false.
        lyrics.ensure_legacy_migrated(Some(&test_epoch)).await;
        assert!(legacy_path.exists());
        assert!(!lyrics.migrated.load(Ordering::Acquire));

        // Newer sharded entry was preserved intact.
        assert_eq!(
            lyrics.lyrics_of(&kept_song).await,
            Some(Lyrics::Plain("newer sharded".into()))
        );

        // Once blocker is removed, retry finishes migration and removes legacy lyrics.json.
        fs::remove_dir_all(&blocked_path).unwrap();
        lyrics.ensure_legacy_migrated(Some(&test_epoch)).await;
        assert!(!legacy_path.exists());
        assert!(lyrics.migrated.load(Ordering::Acquire));
        assert_eq!(
            lyrics.lyrics_of(&blocked_song).await,
            Some(Lyrics::Plain("blocked legacy".into()))
        );
    }

    #[tokio::test]
    async fn clear_cache_and_reset_clean_fallback_config_cache_entries() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("platform-cache");
        let fallback_cache = config_dir.join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();

        let s = song(200);
        let fallback_entry = DiskEntry {
            version: CACHE_ENTRY_FORMAT,
            key: s.cache_key(),
            lyrics: Some(Lyrics::Plain("fallback".into())),
            fetched_at: 1000,
            accessed_at: 1000,
        };
        let (fallback_path, _, _) =
            write_entry_file(&config_dir, &fallback_cache, &fallback_entry, None).unwrap();
        assert!(fallback_path.exists());

        let http = Arc::new(FakeLrclib::default());
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(SteppedClock::new(1000)),
        );
        lyrics.clear_cache().await.unwrap();
        assert!(!fallback_path.exists());
        assert!(!entries_dir(&fallback_cache).exists());
        assert!(online_lyrics::allowed(&config_dir));

        let (fallback_path2, _, _) =
            write_entry_file(&config_dir, &fallback_cache, &fallback_entry, None).unwrap();
        assert!(fallback_path2.exists());
        lyrics.reset().await.unwrap();
        assert!(!fallback_path2.exists());
        assert!(!kept_lyrics_folder(&config_dir).exists());
    }

    #[tokio::test]
    async fn corrupt_cache_decode_log_does_not_leak_secret_title() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();

        let s = secret_song();
        let path = cache_entry_path(&cache_dir, &s.cache_key());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Wrong-typed integer field holding SECRET_TITLE triggers serde Data error.
        fs::write(
            &path,
            format!(r#"{{"version":"{SECRET_TITLE}","key":"x","lyrics":null,"fetched_at":0,"accessed_at":0}}"#),
        )
        .unwrap();

        let (_, logs) = test_log::capture(async {
            assert!(read_entry_file(&path, &s.cache_key()).is_none());
        })
        .await;
        assert!(!path.exists());
        assert!(
            logs.iter()
                .any(|(_, msg)| msg.contains("Removed corrupt cached online lyrics entry")),
            "{logs:?}"
        );
        for (_, msg) in logs {
            assert_privacy_clean(&msg);
        }
    }

    #[tokio::test]
    async fn eviction_leaves_ten_percent_headroom_at_cap() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let clock = Arc::new(SteppedClock::new(7_000_000));
        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"h","syncedLyrics":null}"#,
            )),
        );
        let lyrics = OnlineLyrics::new(&config_dir, &cache_dir, http.lrclib(), clock.clone())
            .with_limits(10, 1024 * 1024, 20);
        for i in 1..=10 {
            let s = SongQuery {
                title: format!("H {i}"),
                ..song(200)
            };
            lyrics.lyrics_of(&s).await.unwrap();
        }
        let scans_before = lyrics.usage.scan_count.load(Ordering::Relaxed);
        // 11th write triggers eviction down to target 9 (10% headroom).
        let s11 = SongQuery {
            title: "H 11".into(),
            ..song(200)
        };
        lyrics.lyrics_of(&s11).await.unwrap();
        assert_eq!(
            lyrics.usage.scan_count.load(Ordering::Relaxed),
            scans_before + 1
        );
        assert_eq!(lyrics.usage.entries.load(Ordering::Acquire), 9);

        // 12th write brings count to 10 (still <= cap), so NO scan occurs!
        let s12 = SongQuery {
            title: "H 12".into(),
            ..song(200)
        };
        lyrics.lyrics_of(&s12).await.unwrap();
        assert_eq!(
            lyrics.usage.scan_count.load(Ordering::Relaxed),
            scans_before + 1
        );
        assert_eq!(lyrics.usage.entries.load(Ordering::Acquire), 10);
    }

    #[cfg(unix)]
    struct RestoreModeGuard {
        path: PathBuf,
        mode: u32,
    }

    #[cfg(unix)]
    impl Drop for RestoreModeGuard {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn clear_cache_and_reset_do_not_traverse_intermediate_symlinks() {
        use std::os::unix::fs::symlink;

        let http = Arc::new(FakeLrclib::default());

        // Subcase A: <cache_dir>/online-lyrics -> external
        let dir_a = tempfile::tempdir().unwrap();
        let config_a = dir_a.path().join("config");
        let cache_a = dir_a.path().join("cache");
        let external_a = dir_a.path().join("external");
        let sentinel_a = external_a.join("entries").join("sentinel.txt");
        fs::create_dir_all(sentinel_a.parent().unwrap()).unwrap();
        fs::write(&sentinel_a, b"keep-me").unwrap();
        fs::create_dir_all(&cache_a).unwrap();
        online_lyrics::set_allowed(&config_a, true).unwrap();
        let link_a = cache_a.join(ONLINE_LYRICS_FOLDER);
        symlink(&external_a, &link_a).unwrap();

        let lyrics_a = OnlineLyrics::new(
            &config_a,
            &cache_a,
            http.lrclib(),
            Arc::new(SteppedClock::new(8_000_000)),
        );
        assert!(lyrics_a.clear_cache().await.is_err());
        assert_eq!(fs::read(&sentinel_a).unwrap(), b"keep-me");
        assert!(
            fs::symlink_metadata(&link_a)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        lyrics_a.reset().await.unwrap();
        assert!(fs::symlink_metadata(&link_a).is_err());
        assert_eq!(fs::read(&sentinel_a).unwrap(), b"keep-me");

        // Subcase B: <config_dir>/cache -> external (separate platform cache_dir)
        let dir_b = tempfile::tempdir().unwrap();
        let config_b = dir_b.path().join("config");
        let cache_b = dir_b.path().join("platform-cache");
        let external_b = dir_b.path().join("external");
        let sentinel_b = external_b
            .join("online-lyrics")
            .join("entries")
            .join("sentinel.txt");
        fs::create_dir_all(sentinel_b.parent().unwrap()).unwrap();
        fs::write(&sentinel_b, b"keep-me-b").unwrap();
        online_lyrics::set_allowed(&config_b, true).unwrap();
        let link_b = config_b.join("cache");
        symlink(&external_b, &link_b).unwrap();

        let lyrics_b = OnlineLyrics::new(
            &config_b,
            &cache_b,
            http.lrclib(),
            Arc::new(SteppedClock::new(8_000_000)),
        );
        assert!(lyrics_b.clear_cache().await.is_err());
        assert_eq!(fs::read(&sentinel_b).unwrap(), b"keep-me-b");

        assert!(lyrics_b.reset().await.is_err());
        assert_eq!(fs::read(&sentinel_b).unwrap(), b"keep-me-b");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn legacy_migration_skips_unreadable_newer_shard_and_keeps_legacy_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let now = 8_500_000u64;

        let target_song = SongQuery {
            title: "Protected Newer".into(),
            ..song(210)
        };
        let newer = DiskEntry {
            version: CACHE_ENTRY_FORMAT,
            key: target_song.cache_key(),
            lyrics: Some(Lyrics::Plain("newer sharded".into())),
            fetched_at: now - 10,
            accessed_at: now - 10,
        };
        let ConsentCacheEpoch::Present(test_epoch) = online_lyrics::read_cache_epoch(&config_dir)
        else {
            panic!("expected Present cache_epoch after set_allowed(true)");
        };
        let (shard_path, _, _) =
            write_entry_file(&config_dir, &cache_dir, &newer, Some(&test_epoch)).unwrap();

        let legacy_json = serde_json::json!({
            "version": 1,
            "account": null,
            "value": {
                target_song.cache_key(): { "lyrics": { "Plain": "older legacy" }, "at": now - 600 }
            }
        });
        let legacy_path = kept_lyrics_folder(&config_dir).join(LEGACY_LYRICS_FILE);
        fs::write(&legacy_path, serde_json::to_vec(&legacy_json).unwrap()).unwrap();

        fs::set_permissions(&shard_path, fs::Permissions::from_mode(0o000)).unwrap();
        let guard = RestoreModeGuard {
            path: shard_path.clone(),
            mode: 0o600,
        };

        let http = Arc::new(FakeLrclib::default());
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(SteppedClock::new(now)),
        );
        lyrics.ensure_legacy_migrated(Some(&test_epoch)).await;

        assert!(legacy_path.exists());
        assert!(!lyrics.migrated.load(Ordering::Acquire));

        drop(guard);
        let preserved = read_entry_file(&shard_path, &target_song.cache_key()).unwrap();
        assert_eq!(
            preserved.lyrics,
            Some(Lyrics::Plain("newer sharded".into()))
        );
        assert_eq!(preserved.fetched_at, now - 10);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn clear_cache_propagates_permission_denied_when_parent_unsearchable() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("platform-cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();

        let fallback_cache = config_dir.join("cache");
        let fallback_entries = entries_dir(&fallback_cache);
        fs::create_dir_all(&fallback_entries).unwrap();
        fs::set_permissions(&fallback_cache, fs::Permissions::from_mode(0o000)).unwrap();
        let _guard = RestoreModeGuard {
            path: fallback_cache.clone(),
            mode: 0o700,
        };

        // `exists()` returns false under an unsearchable parent, which used to mask the error.
        assert!(!fallback_entries.exists());

        let http = Arc::new(FakeLrclib::default());
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(SteppedClock::new(9_000_000)),
        );
        assert!(lyrics.clear_cache().await.is_err());
    }

    #[tokio::test]
    async fn platform_cache_purged_after_clear_cache_on_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let platform_cache = dir.path().join("platform-cache");
        let fallback_cache = config_dir.join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let s = song(200);

        let http1 = Arc::new(FakeLrclib::default());
        http1.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"old cached","syncedLyrics":null}"#,
            )),
        );
        let instance1 = OnlineLyrics::new(
            &config_dir,
            &platform_cache,
            http1.lrclib(),
            Arc::new(SteppedClock::new(10_000_000)),
        );
        assert_eq!(
            instance1.lyrics_of(&s).await,
            Some(Lyrics::Plain("old cached".into()))
        );
        assert!(entries_dir(&platform_cache).exists());
        assert!(epoch_file_path(&platform_cache).exists());

        // Fallback instance simulates getApplicationCacheDirectory() failure during clear_cache().
        let http2 = Arc::new(FakeLrclib::default());
        let instance2 = OnlineLyrics::new(
            &config_dir,
            &fallback_cache,
            http2.lrclib(),
            Arc::new(SteppedClock::new(10_000_010)),
        );
        instance2.clear_cache().await.unwrap();
        assert!(online_lyrics::allowed(&config_dir));
        // Unreachable platform cache still exists until recovery.
        assert!(entries_dir(&platform_cache).exists());

        // Recovery on platform cache purges stale entries and fetches fresh lyrics.
        let http3 = Arc::new(FakeLrclib::default());
        http3.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"fresh lyrics","syncedLyrics":null}"#,
            )),
        );
        let instance3 = OnlineLyrics::new(
            &config_dir,
            &platform_cache,
            http3.lrclib(),
            Arc::new(SteppedClock::new(10_000_020)),
        );
        let stats = instance3.cache_stats().await;
        assert_eq!(stats, OnlineLyricsCacheStats::default());
        assert!(!entries_dir(&platform_cache).exists());

        assert_eq!(
            instance3.lyrics_of(&s).await,
            Some(Lyrics::Plain("fresh lyrics".into()))
        );
        assert_eq!(http3.asked().len(), 1);
    }

    #[tokio::test]
    async fn platform_cache_purged_after_reset_on_fallback_before_and_after_reenable() {
        let s = song(200);

        // Subcase 1: cache_stats() before user re-enables purges stale platform cache.
        let dir1 = tempfile::tempdir().unwrap();
        let config1 = dir1.path().join("config");
        let platform1 = dir1.path().join("platform-cache");
        let fallback1 = config1.join("cache");
        online_lyrics::set_allowed(&config1, true).unwrap();

        let http1 = Arc::new(FakeLrclib::default());
        http1.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"pre-reset","syncedLyrics":null}"#,
            )),
        );
        let i1 = OnlineLyrics::new(
            &config1,
            &platform1,
            http1.lrclib(),
            Arc::new(SteppedClock::new(11_000_000)),
        );
        assert!(i1.lyrics_of(&s).await.is_some());
        assert!(entries_dir(&platform1).exists());

        let i1_fallback = OnlineLyrics::new(
            &config1,
            &fallback1,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(11_000_010)),
        );
        i1_fallback.reset().await.unwrap();
        assert!(!online_lyrics::consent_exists(&config1));
        assert!(entries_dir(&platform1).exists());

        let i1_recovered = OnlineLyrics::new(
            &config1,
            &platform1,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(11_000_020)),
        );
        assert_eq!(
            i1_recovered.cache_stats().await,
            OnlineLyricsCacheStats::default()
        );
        assert!(!entries_dir(&platform1).exists());

        // Subcase 2: user re-enables immediately without calling cache_stats() first.
        let dir2 = tempfile::tempdir().unwrap();
        let config2 = dir2.path().join("config");
        let platform2 = dir2.path().join("platform-cache");
        let fallback2 = config2.join("cache");
        online_lyrics::set_allowed(&config2, true).unwrap();

        let http2_old = Arc::new(FakeLrclib::default());
        http2_old.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"pre-reset","syncedLyrics":null}"#,
            )),
        );
        let i2 = OnlineLyrics::new(
            &config2,
            &platform2,
            http2_old.lrclib(),
            Arc::new(SteppedClock::new(11_000_000)),
        );
        assert!(i2.lyrics_of(&s).await.is_some());

        let i2_fallback = OnlineLyrics::new(
            &config2,
            &fallback2,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(11_000_010)),
        );
        i2_fallback.reset().await.unwrap();

        let http2_new = Arc::new(FakeLrclib::default());
        http2_new.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"post-reset","syncedLyrics":null}"#,
            )),
        );
        online_lyrics::set_allowed(&config2, true).unwrap();
        let i2_recovered = OnlineLyrics::new(
            &config2,
            &platform2,
            http2_new.lrclib(),
            Arc::new(SteppedClock::new(11_000_020)),
        );
        assert_eq!(
            i2_recovered.lyrics_of(&s).await,
            Some(Lyrics::Plain("post-reset".into()))
        );
        assert_eq!(http2_new.asked().len(), 1);
    }

    #[tokio::test]
    async fn clear_cache_while_disabled_on_fallback_purges_platform_cache_on_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let platform_cache = dir.path().join("platform-cache");
        let fallback_cache = config_dir.join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let s = song(200);

        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"residual","syncedLyrics":null}"#,
            )),
        );
        let i1 = OnlineLyrics::new(
            &config_dir,
            &platform_cache,
            http.lrclib(),
            Arc::new(SteppedClock::new(12_000_000)),
        );
        assert!(i1.lyrics_of(&s).await.is_some());

        // Disabling without clearing preserves the same epoch and keeps residual cache on recovery.
        online_lyrics::set_allowed(&config_dir, false).unwrap();
        let i_disabled = OnlineLyrics::new(
            &config_dir,
            &platform_cache,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(12_000_010)),
        );
        assert_eq!(i_disabled.cache_stats().await.cached_tracks, 1);

        // Clearing on fallback while disabled rotates the epoch; recovery purges platform cache.
        let i_fallback = OnlineLyrics::new(
            &config_dir,
            &fallback_cache,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(12_000_020)),
        );
        i_fallback.clear_cache().await.unwrap();
        assert!(!online_lyrics::allowed(&config_dir));

        let i_recovered = OnlineLyrics::new(
            &config_dir,
            &platform_cache,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(12_000_030)),
        );
        assert_eq!(
            i_recovered.cache_stats().await,
            OnlineLyricsCacheStats::default()
        );
        assert!(!entries_dir(&platform_cache).exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn epoch_mismatch_purge_failure_does_not_serve_stale_lyrics_or_overwrite_stamp() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let platform_cache = dir.path().join("platform-cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let s = song(200);

        let http1 = Arc::new(FakeLrclib::default());
        http1.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"stale before clear","syncedLyrics":null}"#,
            )),
        );
        let i1 = OnlineLyrics::new(
            &config_dir,
            &platform_cache,
            http1.lrclib(),
            Arc::new(SteppedClock::new(13_000_000)),
        );
        assert!(i1.lyrics_of(&s).await.is_some());
        let CacheEpochStampState::Valid(old_epoch) =
            read_cache_epoch_stamp(&config_dir, &platform_cache).unwrap()
        else {
            panic!("expected valid old epoch stamp");
        };
        let new_epoch = online_lyrics::rotate_cache_epoch(&config_dir)
            .unwrap()
            .unwrap()
            .cache_epoch;
        assert_ne!(old_epoch, new_epoch);

        // Lock both `entries/` and shard directories so purge fails to delete cached files.
        let entries = entries_dir(&platform_cache);
        let mut guards = Vec::new();
        for entry in fs::read_dir(&entries).unwrap() {
            let shard = entry.unwrap().path();
            if shard.is_dir() {
                fs::set_permissions(&shard, fs::Permissions::from_mode(0o500)).unwrap();
                guards.push(RestoreModeGuard {
                    path: shard,
                    mode: 0o700,
                });
            }
        }
        fs::set_permissions(&entries, fs::Permissions::from_mode(0o500)).unwrap();
        guards.push(RestoreModeGuard {
            path: entries.clone(),
            mode: 0o700,
        });

        let http2 = Arc::new(FakeLrclib::default());
        http2.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"fresh after unlock","syncedLyrics":null}"#,
            )),
        );
        let i2 = OnlineLyrics::new(
            &config_dir,
            &platform_cache,
            http2.lrclib(),
            Arc::new(SteppedClock::new(13_000_010)),
        );
        // Must not serve stale lyrics, must not touch LRCLIB, and must keep old epoch.json stamp.
        assert!(i2.lyrics_of(&s).await.is_none());
        assert!(http2.asked().is_empty());
        assert_eq!(
            read_cache_epoch_stamp(&config_dir, &platform_cache).unwrap(),
            CacheEpochStampState::Valid(old_epoch)
        );
        // Honest disk scan still reports the remaining entry.
        assert_eq!(i2.cache_stats().await.cached_tracks, 1);

        // Restoring write permissions lets the next call purge stale files and fetch fresh lyrics.
        drop(guards);
        assert_eq!(i2.cache_stats().await, OnlineLyricsCacheStats::default());
        assert_eq!(
            read_cache_epoch_stamp(&config_dir, &platform_cache).unwrap(),
            CacheEpochStampState::Missing
        );
        assert_eq!(
            i2.lyrics_of(&s).await,
            Some(Lyrics::Plain("fresh after unlock".into()))
        );
        assert_eq!(
            read_cache_epoch_stamp(&config_dir, &platform_cache).unwrap(),
            CacheEpochStampState::Valid(new_epoch)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn active_fallback_symlink_cache_dir_is_not_traversed_on_reconcile_clear_or_reset() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let fallback_cache = config_dir.join("cache");
        let external = dir.path().join("external");
        let sentinel = external
            .join(ONLINE_LYRICS_FOLDER)
            .join(ENTRIES_DIR)
            .join("sentinel.txt");
        fs::create_dir_all(sentinel.parent().unwrap()).unwrap();
        fs::write(&sentinel, b"do-not-touch").unwrap();
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        symlink(&external, &fallback_cache).unwrap();

        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &fallback_cache,
            http.lrclib(),
            Arc::new(SteppedClock::new(14_000_000)),
        );

        assert_eq!(
            lyrics.cache_stats().await,
            OnlineLyricsCacheStats::default()
        );
        assert!(lyrics.lyrics_of(&song(200)).await.is_none());
        assert!(http.asked().is_empty());
        assert_eq!(fs::read(&sentinel).unwrap(), b"do-not-touch");

        assert!(lyrics.clear_cache().await.is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"do-not-touch");

        assert!(lyrics.reset().await.is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"do-not-touch");
        assert!(
            fs::symlink_metadata(&fallback_cache)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_config_online_lyrics_folder_does_not_overwrite_or_delete_external_files() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("platform-cache");
        let external = dir.path().join("external");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&external).unwrap();

        let ext_consent = external.join("consent.json");
        let ext_legacy = external.join(LEGACY_LYRICS_FILE);
        let original_consent = br#"{"enabled":true,"cache_epoch":"ext-epoch"}"#;
        let original_legacy = br#"{"version":1,"account":null,"value":{}}"#;
        fs::write(&ext_consent, original_consent).unwrap();
        fs::write(&ext_legacy, original_legacy).unwrap();

        let config_link = kept_lyrics_folder(&config_dir);
        symlink(&external, &config_link).unwrap();

        assert!(!online_lyrics::allowed(&config_dir));
        assert_eq!(
            online_lyrics::read_cache_epoch(&config_dir),
            ConsentCacheEpoch::Unreadable
        );
        assert!(online_lyrics::set_allowed(&config_dir, false).is_err());
        assert!(online_lyrics::ensure_cache_epoch(&config_dir).is_err());
        assert!(online_lyrics::rotate_cache_epoch(&config_dir).is_err());
        assert!(online_lyrics::remove_legacy_cache_files(&config_dir).is_err());
        assert_eq!(fs::read(&ext_consent).unwrap(), original_consent);
        assert_eq!(fs::read(&ext_legacy).unwrap(), original_legacy);

        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(14_500_000)),
        );
        assert!(lyrics.clear_cache().await.is_err());
        assert_eq!(fs::read(&ext_consent).unwrap(), original_consent);
        assert_eq!(fs::read(&ext_legacy).unwrap(), original_legacy);

        // `reset()` refuses to overwrite external consent.json and only unlinks the symlink.
        lyrics.reset().await.unwrap();
        assert!(fs::symlink_metadata(&config_link).is_err());
        assert_eq!(fs::read(&ext_consent).unwrap(), original_consent);
        assert_eq!(fs::read(&ext_legacy).unwrap(), original_legacy);
    }

    #[tokio::test]
    async fn legacy_consent_upgrade_serialized_with_concurrent_disable() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        let folder = kept_lyrics_folder(&config_dir);
        fs::create_dir_all(&folder).unwrap();
        // Legacy consent.json without cache_epoch.
        fs::write(folder.join("consent.json"), br#"{"enabled":true}"#).unwrap();

        let lyrics = Arc::new(OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(15_000_000)),
        ));
        assert!(lyrics.allowed());

        // Hold io_lock while both align (legacy upgrade) and disable queue behind it, ensuring
        // they cannot race and revert `enabled: false` back to `true`.
        let hold = lyrics.io_lock.lock().unwrap();
        let align_task = {
            let lyrics = Arc::clone(&lyrics);
            tokio::spawn(async move { lyrics.ensure_epoch_aligned().await })
        };
        let disable_task = {
            let lyrics = Arc::clone(&lyrics);
            tokio::spawn(async move { lyrics.persist_allowed(false).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(hold);

        let _ = align_task.await.unwrap();
        disable_task.await.unwrap().unwrap();

        assert!(!lyrics.allowed());
        assert!(!online_lyrics::allowed(&config_dir));
        let restarted = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(15_000_010)),
        );
        assert!(!restarted.allowed());
    }

    #[tokio::test]
    async fn corrupt_epoch_stamp_without_entries_is_repaired_so_new_cache_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("platform-cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let ConsentCacheEpoch::Present(expected_epoch) =
            online_lyrics::read_cache_epoch(&config_dir)
        else {
            panic!("expected Present cache_epoch");
        };

        // Plant a corrupt epoch.json with no entries/ directory (e.g., OS evicted entries).
        let stamp_path = epoch_file_path(&cache_dir);
        fs::create_dir_all(stamp_path.parent().unwrap()).unwrap();
        fs::write(&stamp_path, b"{not valid json").unwrap();
        assert!(!entries_dir(&cache_dir).exists());

        let s = song(200);
        let http1 = Arc::new(FakeLrclib::default());
        http1.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"kept across restart","syncedLyrics":null}"#,
            )),
        );
        let i1 = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http1.lrclib(),
            Arc::new(SteppedClock::new(16_000_000)),
        );
        assert_eq!(
            i1.lyrics_of(&s).await,
            Some(Lyrics::Plain("kept across restart".into()))
        );
        assert_eq!(
            read_cache_epoch_stamp(&config_dir, &cache_dir).unwrap(),
            CacheEpochStampState::Valid(expected_epoch)
        );

        // Restart with an offline HTTP fake: cached entry must hit without asking LRCLIB.
        let http2 = Arc::new(FakeLrclib::default());
        let i2 = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http2.lrclib(),
            Arc::new(SteppedClock::new(16_000_010)),
        );
        assert_eq!(
            i2.lyrics_of(&s).await,
            Some(Lyrics::Plain("kept across restart".into()))
        );
        assert!(http2.asked().is_empty());
    }

    #[tokio::test]
    async fn clear_cache_with_corrupt_consent_disables_live_allowed_state() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        online_lyrics::set_allowed(&config_dir, true).unwrap();

        let s = song(200);
        let http = Arc::new(FakeLrclib::default());
        http.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":200,"instrumental":false,"plainLyrics":"before corrupt","syncedLyrics":null}"#,
            )),
        );
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            http.lrclib(),
            Arc::new(SteppedClock::new(17_000_000)),
        );
        assert!(lyrics.allowed());
        assert!(lyrics.lyrics_of(&s).await.is_some());
        assert_eq!(http.asked().len(), 1);

        // Corrupt consent.json during the enabled session; clear_cache repairs it to enabled=false
        // and must synchronize live self.allowed immediately so no further lookups occur.
        fs::write(
            kept_lyrics_folder(&config_dir).join("consent.json"),
            b"{corrupt consent",
        )
        .unwrap();
        let stats = lyrics.clear_cache().await.unwrap();
        assert_eq!(stats, OnlineLyricsCacheStats::default());
        assert!(!lyrics.allowed());
        assert!(!online_lyrics::allowed(&config_dir));

        assert_eq!(lyrics.lyrics_of(&s).await, None);
        assert_eq!(http.asked().len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_entries_or_shard_dir_is_rejected_on_scan_read_write_and_unlinked_on_clear() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        let cache_dir = dir.path().join("cache");
        let external = dir.path().join("external");
        let external_shard = external.join("aa");
        fs::create_dir_all(&external_shard).unwrap();
        let ext_tmp = external_shard.join("keep.tmp");
        let ext_json = external_shard.join("keep.json");
        fs::write(&ext_tmp, b"temp-sentinel").unwrap();
        fs::write(&ext_json, b"{not-v2-sentinel").unwrap();

        online_lyrics::set_allowed(&config_dir, true).unwrap();
        let ConsentCacheEpoch::Present(epoch) = online_lyrics::read_cache_epoch(&config_dir) else {
            panic!("expected Present cache_epoch");
        };
        write_cache_epoch_stamp(&config_dir, &cache_dir, &epoch).unwrap();

        // Case 1: entries/ itself is a symlink to an external directory.
        let entries_link = entries_dir(&cache_dir);
        symlink(&external, &entries_link).unwrap();

        let s = song(200);
        let entry = DiskEntry {
            version: CACHE_ENTRY_FORMAT,
            key: s.cache_key(),
            lyrics: Some(Lyrics::Plain("should not write".into())),
            fetched_at: 18_000_000,
            accessed_at: 18_000_000,
        };
        assert!(write_entry_file(&config_dir, &cache_dir, &entry, Some(&epoch)).is_err());
        let entry_path = cache_entry_path(&cache_dir, &entry.key);
        assert!(matches!(
            read_entry_file_outcome(&entry_path, &entry.key),
            ReadEntryOutcome::IoError(_)
        ));
        let usage = CacheUsage::default();
        let scan = scan_disk_entries(&config_dir, &cache_dir, true, Some(&usage));
        assert!(matches!(scan, DiskScan::Partial(ref items) if items.is_empty()));
        assert_eq!(fs::read(&ext_tmp).unwrap(), b"temp-sentinel");
        assert_eq!(fs::read(&ext_json).unwrap(), b"{not-v2-sentinel");

        // Clearing cache safely unlinks the entries/ symlink without touching external contents.
        let lyrics = OnlineLyrics::new(
            &config_dir,
            &cache_dir,
            Arc::new(FakeLrclib::default()).lrclib(),
            Arc::new(SteppedClock::new(18_000_000)),
        );
        lyrics.clear_cache().await.unwrap();
        assert!(fs::symlink_metadata(&entries_link).is_err());
        assert_eq!(fs::read(&ext_tmp).unwrap(), b"temp-sentinel");
        assert_eq!(fs::read(&ext_json).unwrap(), b"{not-v2-sentinel");

        // Case 2: a shard directory inside entries/ is a symlink to an external directory.
        let ConsentCacheEpoch::Present(epoch2) = online_lyrics::read_cache_epoch(&config_dir)
        else {
            panic!("expected Present cache_epoch");
        };
        write_cache_epoch_stamp(&config_dir, &cache_dir, &epoch2).unwrap();
        fs::create_dir_all(entries_dir(&cache_dir)).unwrap();
        let shard_link = entry_path.parent().unwrap().to_path_buf();
        symlink(&external_shard, &shard_link).unwrap();

        assert!(write_entry_file(&config_dir, &cache_dir, &entry, Some(&epoch2)).is_err());
        assert!(matches!(
            read_entry_file_outcome(&entry_path, &entry.key),
            ReadEntryOutcome::IoError(_)
        ));
        let scan2 = scan_disk_entries(&config_dir, &cache_dir, true, Some(&usage));
        assert!(scan2.entries().is_empty());
        assert_eq!(fs::read(&ext_tmp).unwrap(), b"temp-sentinel");
        assert_eq!(fs::read(&ext_json).unwrap(), b"{not-v2-sentinel");

        lyrics.clear_cache().await.unwrap();
        assert!(fs::symlink_metadata(&shard_link).is_err());
        assert_eq!(fs::read(&ext_tmp).unwrap(), b"temp-sentinel");
        assert_eq!(fs::read(&ext_json).unwrap(), b"{not-v2-sentinel");
    }
}
