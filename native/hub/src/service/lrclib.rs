//! Lyrics from LRCLIB (https://lrclib.net), a free database of synced and plain lyrics that
//! needs no key. It looks a song up by its title, artist, album and length, and keeps what it
//! learned so a song is not asked for again.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, Result};
use futures::future::BoxFuture;
use lyric::lrc::parse_lrc;
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use crate::messages::{LyricContentLine, LyricContentLineSection};
use crate::service::online_lyrics::{self, kept_lyrics_folder};
use crate::service::registry::Clock;
use crate::service::store::ListStore;

/// Where LRCLIB answers.
const BASE_URL: &str = "https://lrclib.net";

/// How long the database may take to answer before the lookup gives up.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How far a result's length may be from the song's, in seconds.
const DURATION_TOLERANCE: f64 = 2.0;

/// How long a song LRCLIB had nothing for waits before it is asked about again.
const MISS_RETRY_SECONDS: u64 = 24 * 60 * 60;

/// How many answers are kept; the oldest go first.
const MAX_KEPT: usize = 5000;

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
            let response = self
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
            let body = response
                .text()
                .await
                .map_err(|error| TransportError::from_reqwest(Phase::Body, error))?;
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
async fn find(
    lrclib: &Lrclib,
    song: &SongQuery,
) -> std::result::Result<Option<Lyrics>, LookupError> {
    if song.title.trim().is_empty() || song.artist.trim().is_empty() {
        return Ok(None);
    }
    let (answer, started) =
        request_endpoint(lrclib, Endpoint::Get, &get_url(&lrclib.base_url, song)).await?;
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
    let (answer, started) = request_endpoint(
        lrclib,
        Endpoint::Search,
        &search_url(&lrclib.base_url, song),
    )
    .await?;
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
    Ok(records
        .into_iter()
        .filter(|record| record.titled(&song.title) && record.near(song.duration))
        .find_map(Record::lyrics))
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

/// One kept answer: the lyrics, or none, and when it was learned in seconds since the epoch.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Kept {
    lyrics: Option<Lyrics>,
    at: u64,
}

/// What was learned about each song, by the id the owner names it with. Lyrics found are kept
/// for good; a song without lyrics is asked about again after a day.
#[derive(Default)]
struct LyricsCache {
    entries: Entries,
}

/// The kept answers, shared with the saves: a save writes what is kept when it is made, and
/// costs a lookup no copy of them.
#[derive(Clone, Default)]
struct Entries(Arc<Mutex<HashMap<String, Kept>>>);

impl Entries {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Kept>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Serialize for Entries {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.lock().serialize(serializer)
    }
}

/// What a cache knows about a song.
enum Known {
    Lyrics(Lyrics),
    /// The database had none, lately.
    Missing,
    /// Nothing, or a miss old enough to ask again.
    Unknown,
}

impl LyricsCache {
    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, Kept>> {
        self.entries.lock()
    }

    fn known(&self, id: &str, now: u64) -> Known {
        match self.entries().get(id) {
            Some(Kept {
                lyrics: Some(lyrics),
                ..
            }) => Known::Lyrics(lyrics.clone()),
            Some(Kept { lyrics: None, at }) if now.saturating_sub(*at) < MISS_RETRY_SECONDS => {
                Known::Missing
            }
            _ => Known::Unknown,
        }
    }

    /// Keeps an answer and returns the kept answers to be saved, as they are when the save
    /// writes them.
    fn keep(&self, id: &str, lyrics: Option<Lyrics>, now: u64) -> Entries {
        let mut entries = self.entries();
        entries.insert(id.to_owned(), Kept { lyrics, at: now });
        while entries.len() > MAX_KEPT {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, kept)| kept.at)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            entries.remove(&oldest);
        }
        drop(entries);
        self.entries.clone()
    }

    /// Adds what was kept on disk before this run's own answers.
    fn restore(&self, stored: HashMap<String, Kept>) {
        let mut entries = self.entries();
        for (id, kept) in stored {
            entries.entry(id).or_insert(kept);
        }
    }

    /// Drops every kept answer in memory, as a reset of the app does.
    fn clear(&self) {
        self.entries().clear();
    }
}

/// The file the kept answers are in, in the folder of the kept lyrics.
const LYRICS_FILE: &str = "lyrics";

/// Online lyrics looked up at LRCLIB for any track without its own lyrics once the user allowed it
/// on this device, keyed by normalised song metadata and kept under `config_dir/online-lyrics/`.
pub(crate) struct OnlineLyrics {
    config_dir: PathBuf,
    lrclib: Lrclib,
    /// What LRCLIB answered about each song, keyed by `SongQuery::cache_key`.
    cache: LyricsCache,
    /// Where the answers are kept across restarts.
    store: ListStore,
    /// Whether the answers kept on disk were read.
    restored: OnceCell<()>,
    /// LRCLIB is not asked again before this, after it asked to be left alone.
    not_before: Mutex<Option<Instant>>,
    /// Whether the user allowed online lookups on this device. Persisted in `consent.json`.
    allowed: AtomicBool,
    /// Incremented whenever lookups are turned off or reset, so in-flight lookups never keep or
    /// write answers after opt-out.
    epoch: AtomicU64,
    /// Serialises opt-out / reset transitions against cache restore and keep/save writes so an
    /// in-flight task cannot repopulate memory or schedule a disk write after opt-out.
    lifecycle: Mutex<()>,
    /// The clock a wait LRCLIB asked for and miss retries go by.
    clock: Arc<dyn Clock>,
}

impl OnlineLyrics {
    /// Device-wide online lyrics kept in `config_dir/online-lyrics/` and looked up at `lrclib`
    /// once the user allows it. Reads consent from disk and removes any legacy per-library lyrics
    /// caches without migrating consent, so it blocks.
    pub(crate) fn new(config_dir: &Path, lrclib: Lrclib, clock: Arc<dyn Clock>) -> Self {
        online_lyrics::remove_legacy_folders(config_dir);
        Self {
            config_dir: config_dir.to_owned(),
            lrclib,
            cache: LyricsCache::default(),
            store: ListStore::new(kept_lyrics_folder(config_dir), None),
            restored: OnceCell::new(),
            not_before: Mutex::new(None),
            allowed: AtomicBool::new(online_lyrics::allowed(config_dir)),
            epoch: AtomicU64::new(0),
            lifecycle: Mutex::new(()),
            clock,
        }
    }

    /// Whether the user allowed looking lyrics up online on this device.
    pub(crate) fn allowed(&self) -> bool {
        self.allowed.load(Ordering::SeqCst)
    }

    /// The user allowed or stopped online lyrics lookups, which is kept on disk already. The next
    /// lookup follows it, and turning it off invalidates any in-flight lookup.
    pub(crate) fn set_allowed(&self, allowed: bool) {
        let _guard = self
            .lifecycle
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !allowed {
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
        self.allowed.store(allowed, Ordering::SeqCst);
    }

    /// Turns online lookups off and deletes the kept consent and cache folder on disk, as a
    /// factory reset does. Persists `consent = false` before removing the folder so lookups stay
    /// off on next launch even if directory removal fails, and always attempts folder deletion.
    pub(crate) async fn reset(&self) -> Result<()> {
        {
            let _guard = self
                .lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.allowed.store(false, Ordering::SeqCst);
            self.epoch.fetch_add(1, Ordering::SeqCst);
            self.cache.clear();
        }
        *self
            .not_before
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let config_dir = self.config_dir.clone();
        let store = self.store.clone();
        let disk_result = tokio::task::spawn_blocking(move || -> Result<()> {
            let consent_write_err = if online_lyrics::consent_exists(&config_dir) {
                online_lyrics::set_allowed(&config_dir, false).err()
            } else {
                None
            };
            store.clear(None);
            let folder = kept_lyrics_folder(&config_dir);
            if folder.exists() {
                if let Some(err) = consent_write_err {
                    return Err(anyhow::Error::new(err)
                        .context("could not disable or delete online lyrics folder"));
                }
                anyhow::bail!("could not delete online lyrics folder {}", folder.display());
            }
            Ok(())
        })
        .await
        .context("online lyrics reset task failed")?;
        // Clear memory once more after the disk step so no concurrent restore can leave pre-reset
        // entries behind in memory.
        {
            let _guard = self
                .lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.cache.clear();
        }
        disk_result
    }

    /// The lyrics of `song`: as kept under its normalised metadata key, or else looked up at
    /// LRCLIB. A song it has none for is asked about again after a day. Failing to reach it is no
    /// answer: it is logged and nothing is kept, so the next request asks again, and a wait it
    /// asks for holds every lookup back. Without the user's leave there are none, and no one is
    /// asked.
    pub(crate) async fn lyrics_of(&self, song: &SongQuery) -> Option<Lyrics> {
        let epoch = self.epoch.load(Ordering::SeqCst);
        if !self.allowed() || !song.is_usable() {
            return None;
        }
        self.restored
            .get_or_init(|| async {
                let restore_epoch = self.epoch.load(Ordering::SeqCst);
                let restore_generation = self.store.generation();
                let store = self.store.clone();
                let stored = tokio::task::spawn_blocking(move || {
                    store.load::<HashMap<String, Kept>>(LYRICS_FILE)
                })
                .await
                .ok()
                .flatten();
                if let Some(stored) = stored {
                    let _guard = self
                        .lifecycle
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if self.allowed()
                        && self.epoch.load(Ordering::SeqCst) == restore_epoch
                        && self.store.generation() == restore_generation
                    {
                        self.cache.restore(stored);
                    }
                }
            })
            .await;
        // The user may have stopped or reset lookups while the answers kept were read.
        if !self.allowed() || self.epoch.load(Ordering::SeqCst) != epoch {
            return None;
        }
        let key = song.cache_key();
        let now = self
            .clock
            .system_time()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        match self.cache.known(&key, now) {
            Known::Lyrics(lyrics) => return Some(lyrics),
            Known::Missing => return None,
            Known::Unknown => {}
        }
        let lookup_id = NEXT_LOOKUP_ID.fetch_add(1, Ordering::Relaxed);
        let remaining = {
            let now = self.clock.now();
            self.not_before
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .and_then(|until| until.checked_duration_since(now))
                .filter(|duration| !duration.is_zero())
        };
        if let Some(remaining) = remaining {
            emit_info(&format_held_log(lookup_id, remaining, song));
            return None;
        }
        let generation = self.store.generation();
        match find(&self.lrclib, song).await {
            Ok(found) => {
                // Do not repopulate memory cache or disk if lookups were disabled or reset while
                // the HTTP request was in flight.
                let _guard = self
                    .lifecycle
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if !self.allowed()
                    || self.epoch.load(Ordering::SeqCst) != epoch
                    || self.store.generation() != generation
                {
                    return None;
                }
                let kept = self.cache.keep(&key, found.clone(), now);
                self.store.save(generation, LYRICS_FILE, Arc::new(kept));
                found
            }
            Err(error) => {
                if let Some(wait) = error.retry_after {
                    *self
                        .not_before
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(self.clock.now() + wait);
                }
                emit_warn(&format_failure_log(lookup_id, song, &error));
                None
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
    fn a_miss_is_asked_again_after_a_day_and_lyrics_never() {
        let cache = LyricsCache::default();
        cache.keep("a", None, 1000);
        cache.keep("b", Some(Lyrics::Plain("x".into())), 1000);
        assert!(matches!(cache.known("a", 1000 + 60), Known::Missing));
        assert!(matches!(
            cache.known("a", 1000 + MISS_RETRY_SECONDS),
            Known::Unknown
        ));
        assert!(matches!(
            cache.known("b", 1000 + 100 * MISS_RETRY_SECONDS),
            Known::Lyrics(_)
        ));
        assert!(matches!(cache.known("c", 1000), Known::Unknown));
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
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        let lyrics = OnlineLyrics::new(dir.path(), http.lrclib(), Arc::new(Still(Instant::now())));
        lyrics.set_allowed(true);
        // The answers kept are being read, as the first lookup reads them, until the test lets
        // the read end.
        let release = tokio::sync::Notify::new();
        let mut restore = Box::pin(lyrics.restored.get_or_init(|| release.notified()));
        assert!(restore.as_mut().now_or_never().is_none());
        let song = song(200);
        let mut lookup = Box::pin(lyrics.lyrics_of(&song));
        assert!(lookup.as_mut().now_or_never().is_none());
        // The user stops the lookups meanwhile.
        lyrics.set_allowed(false);
        release.notify_one();
        restore.await;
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
        let http = Arc::new(FakeLrclib::default());
        http.answer("/api/get", Some((200, SYNCED)));
        online_lyrics::set_allowed(dir.path(), true).unwrap();
        let lyrics = OnlineLyrics::new(dir.path(), http.lrclib(), Arc::new(Still(Instant::now())));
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

        // Reset clears in-memory state, disables lookups, and removes the folder.
        lyrics.reset().await.unwrap();
        assert!(!lyrics.allowed());
        assert!(!kept_lyrics_folder(dir.path()).exists());
        assert!(!online_lyrics::allowed(dir.path()));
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
        online_lyrics::set_allowed(dir.path(), true).unwrap();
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
            dir.path(),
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
        release.notify_one();

        assert!(lookup.await.unwrap().is_none());
        // Memory cache must remain empty (Unknown) so re-enabling does not serve stale data
        // cached after opt-out, and no lyrics.json was written.
        assert!(matches!(
            lyrics.cache.known(&query.cache_key(), 0),
            Known::Unknown
        ));
        assert!(!kept_lyrics_folder(dir.path()).join("lyrics.json").exists());

        // Same invariant when reset() runs while a lookup is in flight.
        online_lyrics::set_allowed(dir.path(), true).unwrap();
        lyrics.set_allowed(true);
        let lookup = {
            let lyrics = Arc::clone(&lyrics);
            let query = query.clone();
            tokio::spawn(async move { lyrics.lyrics_of(&query).await })
        };
        started.notified().await;
        lyrics.reset().await.unwrap();
        release.notify_one();

        assert!(lookup.await.unwrap().is_none());
        assert!(matches!(
            lyrics.cache.known(&query.cache_key(), 0),
            Known::Unknown
        ));
        assert!(!kept_lyrics_folder(dir.path()).exists());
    }

    #[test]
    fn a_save_writes_the_answers_kept_when_it_is_made() {
        let cache = LyricsCache::default();
        let saved = cache.keep("a", None, 1000);
        cache.keep("b", Some(Lyrics::Plain("x".into())), 1000);
        let json = serde_json::to_string(&saved).unwrap();
        assert!(json.contains("\"a\"") && json.contains("\"b\""), "{json}");
        let restored: HashMap<String, Kept> = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.len(), 2);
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
        let lyrics = OnlineLyrics::new(
            dir.path(),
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
        let lyrics = OnlineLyrics::new(
            dir.path(),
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
        let lyrics = OnlineLyrics::new(
            dir.path(),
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
}
