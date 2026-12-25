//! Shared Apple Music developer token policy and hot-refresh store.
//!
//! Mirrors `android/apple_music/.../DeveloperToken.kt` and `DeveloperTokens.kt`:
//! - Optional compile-time JWT (`RUNE_APPLE_MUSIC_DEVELOPER_TOKEN`).
//! - Persisted fetched JWT at `<config_dir>/apple_music_developer_token.jwt` (`0600`).
//! - Single-flight HTTPS refresh with `redirect::Policy::none()`, 15s timeout, 4096B body cap.
//! - Distinguishes `UpToDate` (HTTP 200 valid non-newer token) from `Rejected` / `TransportFailed`
//!   so `credentialRejected` never clears a user's login when developer token health is unknown.
//! - Never logs or includes token text in error messages.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use log::{info, warn};
use reqwest::{Client, StatusCode, redirect::Policy};
use serde_json::Value;
#[cfg(test)]
use tokio::sync::watch;

use crate::apple_music_desktop::hmac_auth::{hex_encode, random_key_256};

/// Filename used to persist a fetched developer JWT inside `<config_dir>`.
pub(crate) const PERSISTED_TOKEN_FILE: &str = "apple_music_developer_token.jwt";

/// Compile-time optional JWT injected by `build.rs`. Empty when built without a JWT.
pub(crate) const COMPILED_DEVELOPER_TOKEN: &str = env!("RUNE_APPLE_MUSIC_DEVELOPER_TOKEN");

/// Compile-time optional token refresh URL injected by `build.rs`. Empty disables fetching.
pub(crate) const COMPILED_DEVELOPER_TOKEN_URL: &str = env!("RUNE_APPLE_MUSIC_DEVELOPER_TOKEN_URL");

const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// Callback invoked after a newer valid developer token is stored.
pub(crate) type TokenUpdatedCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Pure policy decisions matching `android/apple_music`'s `TokenPolicy`.
pub(crate) struct TokenPolicy;

impl TokenPolicy {
    /// A token expiring within this window is replaced when a newer one is available.
    pub(crate) const RENEW_WITHIN_SECONDS: i64 = 7 * 24 * 60 * 60;

    /// Minimum interval between normal fetch attempts.
    pub(crate) const ATTEMPT_INTERVAL: Duration = Duration::from_secs(60 * 60);

    /// Minimum interval between forced fetch attempts.
    pub(crate) const FORCED_INTERVAL: Duration = Duration::from_secs(5 * 60);

    /// Minimum interval after a transport failure (no HTTP answer).
    pub(crate) const FAILED_INTERVAL: Duration = Duration::from_secs(60);

    /// Maximum developer token lifetime permitted by Apple, plus clock slack.
    pub(crate) const MAX_LIFETIME_SECONDS: i64 = 15_777_000;
    pub(crate) const CLOCK_SLACK_SECONDS: i64 = 24 * 60 * 60;

    /// Upper bound on fetched response body size.
    pub(crate) const MAX_BYTES: usize = 4096;

    /// Returns the `exp` claim in epoch seconds if `token` is a 3-part base64url JWT.
    pub(crate) fn expiry(token: &str) -> Option<i64> {
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(sig), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        if header.is_empty() || payload.is_empty() || sig.is_empty() {
            return None;
        }
        let decoded = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
        let json: Value = serde_json::from_slice(&decoded).ok()?;
        let exp = json.get("exp").and_then(Value::as_i64)?;
        (exp > 0).then_some(exp)
    }

    /// Whether `token` is a valid JWT whose `exp` lies after `now_seconds`.
    #[cfg(test)]
    pub(crate) fn holds(token: &str, now_seconds: i64) -> bool {
        Self::expiry(token).is_some_and(|exp| exp > now_seconds)
    }

    /// Picks the valid candidate with the latest `exp`, or an empty string if none holds.
    pub(crate) fn best<'a>(
        candidates: impl IntoIterator<Item = &'a str>,
        now_seconds: i64,
    ) -> String {
        candidates
            .into_iter()
            .filter_map(|candidate| {
                let trimmed = candidate.trim();
                let exp = Self::expiry(trimmed)?;
                (exp > now_seconds).then_some((exp, trimmed))
            })
            .max_by_key(|(exp, _)| *exp)
            .map(|(_, token)| token.to_owned())
            .unwrap_or_default()
    }

    /// Whether the current best token is missing or expires within [`Self::RENEW_WITHIN_SECONDS`].
    pub(crate) fn refresh_due(best: &str, now_seconds: i64) -> bool {
        match Self::expiry(best) {
            None => true,
            Some(exp) => exp - now_seconds <= Self::RENEW_WITHIN_SECONDS,
        }
    }

    /// Whether a fetch attempt is allowed after `since_last` elapsed.
    pub(crate) fn attempt_allowed(
        since_last: Option<Duration>,
        forced: bool,
        last_failed: bool,
    ) -> bool {
        let Some(elapsed) = since_last else {
            return true;
        };
        let mut wait = if forced {
            Self::FORCED_INTERVAL
        } else {
            Self::ATTEMPT_INTERVAL
        };
        if last_failed {
            wait = wait.min(Self::FAILED_INTERVAL);
        }
        elapsed >= wait
    }

    /// Validates a fetched candidate against the current best token and Apple's max lifetime.
    pub(crate) fn accept(text: &str, best: &str, now_seconds: i64) -> Option<String> {
        let token = text.trim();
        let expiry = Self::expiry(token)?;
        if expiry <= now_seconds {
            return None;
        }
        if expiry
            > now_seconds.saturating_add(Self::MAX_LIFETIME_SECONDS + Self::CLOCK_SLACK_SECONDS)
        {
            return None;
        }
        let best_expiry = Self::expiry(best).unwrap_or(0);
        (expiry > best_expiry).then(|| token.to_owned())
    }
}

/// Outcome of a single refresh request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshOutcome {
    /// A newer valid token was stored and broadcast.
    Updated,
    /// HTTP 200 returned a valid non-expired token that is not newer than the active one.
    UpToDate,
    /// No refresh was needed or URL is disabled.
    NotNeeded,
    /// Rate-limited or another refresh is already in flight.
    Skipped,
    /// Server responded with a non-OK status or invalid token payload.
    Rejected,
    /// Network or transport error (eligible for shorter retry interval).
    TransportFailed,
}

/// Verification result used by `credentialRejected` before deciding whether to clear `musicUserToken`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DevTokenVerification {
    /// A newer developer token was fetched, stored, and broadcast.
    Refreshed(String),
    /// Developer token was verified healthy against the remote source (or fetch is disabled).
    ConfirmedValid,
    /// Developer token health could not be confirmed (offline, 5xx, in-flight, or missing).
    Unverified,
}

#[derive(Default)]
struct RefreshState {
    in_flight: bool,
    last_attempt: Option<Duration>,
    last_failed: bool,
    last_confirmed_ok: bool,
}

/// Manages the active Apple Music developer token, single-flight HTTPS updates, and broadcasts.
pub(crate) struct DeveloperTokenStore {
    compiled: String,
    token_url: String,
    token_path: PathBuf,
    persisted: Mutex<String>,
    refresh_state: Mutex<RefreshState>,
    #[cfg(test)]
    tx: watch::Sender<String>,
    callbacks: Mutex<Vec<TokenUpdatedCallback>>,
    client: Client,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    monotonic: Arc<dyn Fn() -> Duration + Send + Sync>,
}

impl DeveloperTokenStore {
    /// Creates a store using the compile-time token/URL and `<config_dir>` persistence.
    pub(crate) fn open(config_dir: &Path) -> Self {
        Self::with_config(
            config_dir,
            COMPILED_DEVELOPER_TOKEN.to_owned(),
            COMPILED_DEVELOPER_TOKEN_URL.to_owned(),
            Arc::new(epoch_seconds_now),
            Arc::new(monotonic_duration_now),
        )
    }

    /// Creates a store with explicit token, URL, and clocks (for deterministic tests).
    pub(crate) fn with_config(
        config_dir: &Path,
        compiled: String,
        token_url: String,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
        monotonic: Arc<dyn Fn() -> Duration + Send + Sync>,
    ) -> Self {
        let token_path = config_dir.join(PERSISTED_TOKEN_FILE);
        let persisted = fs::read_to_string(&token_path)
            .ok()
            .map(|text| text.trim().to_owned())
            .unwrap_or_default();
        #[cfg(test)]
        let initial = TokenPolicy::best([compiled.as_str(), persisted.as_str()], clock());
        #[cfg(test)]
        let (tx, _) = watch::channel(initial);
        let client = Client::builder()
            .redirect(Policy::none())
            .timeout(FETCH_TIMEOUT)
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            compiled,
            token_url,
            token_path,
            persisted: Mutex::new(persisted),
            refresh_state: Mutex::new(RefreshState::default()),
            #[cfg(test)]
            tx,
            callbacks: Mutex::new(Vec::new()),
            client,
            clock,
            monotonic,
        }
    }

    /// Returns the currently valid developer token (or empty string if none holds).
    pub(crate) fn current(&self) -> String {
        let persisted = self
            .persisted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        TokenPolicy::best([self.compiled.as_str(), persisted.as_str()], (self.clock)())
    }

    /// Subscribes to updates whenever a newer valid developer token is stored.
    #[cfg(test)]
    pub(crate) fn subscribe(&self) -> watch::Receiver<String> {
        self.tx.subscribe()
    }

    /// Registers a synchronous callback invoked after a newer token is persisted and published.
    pub(crate) fn on_updated(&self, callback: TokenUpdatedCallback) {
        self.callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(callback);
    }

    /// Performs a single-flight HTTPS refresh if allowed by [`TokenPolicy`].
    pub(crate) async fn refresh(&self, forced: bool) -> RefreshOutcome {
        if self.token_url.is_empty() {
            return RefreshOutcome::NotNeeded;
        }
        let now_mono = (self.monotonic)();
        let now_epoch = (self.clock)();
        let current = self.current();

        {
            let mut state = self
                .refresh_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.in_flight {
                return RefreshOutcome::Skipped;
            }
            let since = state.last_attempt.map(|last| now_mono.saturating_sub(last));
            if !TokenPolicy::attempt_allowed(since, forced, state.last_failed) {
                return RefreshOutcome::Skipped;
            }
            if !forced && !TokenPolicy::refresh_due(&current, now_epoch) {
                return RefreshOutcome::NotNeeded;
            }
            state.in_flight = true;
            state.last_attempt = Some(now_mono);
        }

        let outcome = self.fetch_and_store(&current, now_epoch).await;

        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.in_flight = false;
        state.last_failed = outcome == RefreshOutcome::TransportFailed;
        match outcome {
            RefreshOutcome::Updated | RefreshOutcome::UpToDate => state.last_confirmed_ok = true,
            RefreshOutcome::Rejected | RefreshOutcome::TransportFailed => {
                state.last_confirmed_ok = false;
            }
            RefreshOutcome::NotNeeded | RefreshOutcome::Skipped => {}
        }
        outcome
    }

    /// Verifies or force-refreshes the developer token after a credential rejection.
    ///
    /// Never claims `ConfirmedValid` when the remote check failed, timed out, or is still running.
    pub(crate) async fn verify_or_refresh_for_rejection(&self) -> DevTokenVerification {
        let outcome = self.refresh(true).await;
        let current = self.current();
        match outcome {
            RefreshOutcome::Updated if !current.is_empty() => {
                DevTokenVerification::Refreshed(current)
            }
            RefreshOutcome::UpToDate => DevTokenVerification::ConfirmedValid,
            RefreshOutcome::NotNeeded if !current.is_empty() => {
                DevTokenVerification::ConfirmedValid
            }
            RefreshOutcome::Skipped => {
                let state = self
                    .refresh_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if !state.in_flight && state.last_confirmed_ok && !current.is_empty() {
                    DevTokenVerification::ConfirmedValid
                } else {
                    DevTokenVerification::Unverified
                }
            }
            _ => DevTokenVerification::Unverified,
        }
    }

    async fn fetch_and_store(&self, current_best: &str, now_epoch: i64) -> RefreshOutcome {
        if !self.token_url.starts_with("https://") && !is_loopback_http_test_url(&self.token_url) {
            warn!("Refusing to fetch developer token from a non-HTTPS URL");
            return RefreshOutcome::Rejected;
        }
        let response = match self.client.get(&self.token_url).send().await {
            Ok(resp) => resp,
            Err(error) => {
                warn!("Developer token fetch failed: {error}");
                return RefreshOutcome::TransportFailed;
            }
        };
        if response.status() != StatusCode::OK {
            warn!(
                "Developer token fetch returned HTTP {}",
                response.status().as_u16()
            );
            return RefreshOutcome::Rejected;
        }
        let bytes = match read_capped_body(response, TokenPolicy::MAX_BYTES).await {
            Ok(bytes) => bytes,
            Err(error) => {
                warn!("Developer token body could not be read: {error}");
                return RefreshOutcome::TransportFailed;
            }
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            warn!("Developer token response was not UTF-8");
            return RefreshOutcome::Rejected;
        };
        let trimmed = text.trim();
        let Some(token) = TokenPolicy::accept(trimmed, current_best, now_epoch) else {
            // Distinguish a valid non-newer JWT (confirmed up-to-date) from an invalid/expired payload.
            let fetched_exp = TokenPolicy::expiry(trimmed);
            let max_allowed = now_epoch.saturating_add(
                TokenPolicy::MAX_LIFETIME_SECONDS + TokenPolicy::CLOCK_SLACK_SECONDS,
            );
            let current_exp = TokenPolicy::expiry(current_best).unwrap_or(0);
            if let Some(exp) = fetched_exp
                && exp > now_epoch
                && exp <= max_allowed
                && current_exp > now_epoch
                && exp <= current_exp
            {
                return RefreshOutcome::UpToDate;
            }
            warn!("Fetched developer token was not valid");
            return RefreshOutcome::Rejected;
        };
        if let Err(error) = write_private_atomic(&self.token_path, token.as_bytes()) {
            warn!("Could not persist fetched developer token: {error:#}");
            return RefreshOutcome::TransportFailed;
        }
        *self
            .persisted
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = token.clone();
        #[cfg(test)]
        self.tx.send_replace(token.clone());
        let callbacks = self
            .callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for cb in callbacks {
            cb(&token);
        }
        info!("Stored a newer Apple Music developer token");
        RefreshOutcome::Updated
    }
}

async fn read_capped_body(mut response: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(max_bytes.min(1024));
    while let Some(chunk) = response.chunk().await? {
        let remaining = max_bytes.saturating_sub(out.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        out.extend_from_slice(&chunk[..take]);
        if out.len() >= max_bytes {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
fn is_loopback_http_test_url(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:")
}

#[cfg(not(test))]
fn is_loopback_http_test_url(_url: &str) -> bool {
    false
}

/// Atomically writes `bytes` to `path` with mode `0600` on Unix.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .context("target path has no parent directory")?;
    fs::create_dir_all(parent).context("create parent directory")?;
    let suffix = hex_encode(&random_key_256()[..8]);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let tmp = parent.join(format!(".{file_name}.tmp-{}-{suffix}", std::process::id()));

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).context("create temporary file")?;
    let write_res = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(error).context("write temporary file");
    }
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(error).context("rename temporary file into place");
    }
    Ok(())
}

fn epoch_seconds_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn monotonic_duration_now() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::StatusCode, routing::get};
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
    use tempfile::TempDir;
    use tokio::net::TcpListener;

    fn make_jwt(exp: i64) -> String {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"ES256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(format!(r#"{{"iss":"TEAM","exp":{exp}}}"#));
        let sig = URL_SAFE_NO_PAD.encode("signature-bytes");
        format!("{header}.{payload}.{sig}")
    }

    #[test]
    fn token_policy_matches_android_rules() {
        let now = 1_700_000_000;
        let soon = make_jwt(now + 2 * 24 * 3600);
        let later = make_jwt(now + 30 * 24 * 3600);
        let expired = make_jwt(now - 1);
        let too_long = make_jwt(
            now + TokenPolicy::MAX_LIFETIME_SECONDS + TokenPolicy::CLOCK_SLACK_SECONDS + 10,
        );

        assert_eq!(TokenPolicy::expiry("not-a-jwt"), None);
        assert!(!TokenPolicy::holds(&expired, now));
        assert!(TokenPolicy::holds(&soon, now));
        assert_eq!(
            TokenPolicy::best([expired.as_str(), soon.as_str(), later.as_str()], now),
            later
        );
        assert!(TokenPolicy::refresh_due(&soon, now));
        assert!(!TokenPolicy::refresh_due(&later, now));
        assert!(TokenPolicy::refresh_due("", now));

        assert!(TokenPolicy::attempt_allowed(None, false, false));
        assert!(!TokenPolicy::attempt_allowed(
            Some(Duration::from_secs(10)),
            false,
            false
        ));
        assert!(TokenPolicy::attempt_allowed(
            Some(Duration::from_secs(60)),
            false,
            true
        ));
        assert!(TokenPolicy::attempt_allowed(
            Some(Duration::from_secs(5 * 60)),
            true,
            false
        ));

        assert_eq!(TokenPolicy::accept(&later, &soon, now), Some(later.clone()));
        assert_eq!(TokenPolicy::accept(&soon, &later, now), None);
        assert_eq!(TokenPolicy::accept(&too_long, &soon, now), None);
        assert_eq!(TokenPolicy::accept(&expired, "", now), None);
    }

    #[tokio::test]
    async fn refresh_persists_with_private_mode_and_broadcasts_updates() {
        let dir = TempDir::new().unwrap();
        let now = 1_700_000_000;
        let old_jwt = make_jwt(now + 24 * 3600);
        let new_jwt = make_jwt(now + 60 * 24 * 3600);
        let served = new_jwt.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let app = Router::new().route(
            "/token.jwt",
            get(move || {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let body = served.clone();
                async move { body }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mono_secs = Arc::new(AtomicI64::new(0));
        let mono_clock = Arc::clone(&mono_secs);
        let store = DeveloperTokenStore::with_config(
            dir.path(),
            old_jwt.clone(),
            format!("http://{addr}/token.jwt"),
            Arc::new(move || now),
            Arc::new(move || Duration::from_secs(mono_clock.load(Ordering::SeqCst) as u64)),
        );
        let mut rx = store.subscribe();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_cb = Arc::clone(&seen);
        store.on_updated(Arc::new(move |tok| {
            seen_cb.lock().unwrap().push(tok.to_owned());
        }));

        assert_eq!(store.current(), old_jwt);
        assert_eq!(store.refresh(false).await, RefreshOutcome::Updated);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(store.current(), new_jwt);
        assert_eq!(*rx.borrow_and_update(), new_jwt);
        assert_eq!(seen.lock().unwrap().as_slice(), &[new_jwt.clone()]);

        // Immediate rate-limited call after a confirmed Updated returns ConfirmedValid.
        assert_eq!(
            store.verify_or_refresh_for_rejection().await,
            DevTokenVerification::ConfirmedValid
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join(PERSISTED_TOKEN_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        server.abort();
    }

    #[tokio::test]
    async fn verify_for_rejection_distinguishes_up_to_date_from_5xx_unverified() {
        let now = 1_700_000_000;
        let current_jwt = make_jwt(now + 30 * 24 * 3600);

        // HTTP 200 with same valid JWT -> UpToDate -> ConfirmedValid.
        let dir_ok = TempDir::new().unwrap();
        let served_ok = current_jwt.clone();
        let app_ok =
            Router::new().route("/token.jwt", get(move || async move { served_ok.clone() }));
        let listener_ok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_ok = listener_ok.local_addr().unwrap();
        let srv_ok = tokio::spawn(async move {
            let _ = axum::serve(listener_ok, app_ok).await;
        });
        let store_ok = DeveloperTokenStore::with_config(
            dir_ok.path(),
            current_jwt.clone(),
            format!("http://{addr_ok}/token.jwt"),
            Arc::new(move || now),
            Arc::new(|| Duration::from_secs(0)),
        );
        assert_eq!(
            store_ok.verify_or_refresh_for_rejection().await,
            DevTokenVerification::ConfirmedValid
        );
        srv_ok.abort();

        // HTTP 503 -> Rejected -> Unverified (never clears user token!).
        let dir_err = TempDir::new().unwrap();
        let app_err = Router::new().route(
            "/token.jwt",
            get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
        );
        let listener_err = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_err = listener_err.local_addr().unwrap();
        let srv_err = tokio::spawn(async move {
            let _ = axum::serve(listener_err, app_err).await;
        });
        let store_err = DeveloperTokenStore::with_config(
            dir_err.path(),
            current_jwt,
            format!("http://{addr_err}/token.jwt"),
            Arc::new(move || now),
            Arc::new(|| Duration::from_secs(0)),
        );
        assert_eq!(
            store_err.verify_or_refresh_for_rejection().await,
            DevTokenVerification::Unverified
        );
        // Rate-limited retry after failed verification must STILL report Unverified.
        assert_eq!(
            store_err.verify_or_refresh_for_rejection().await,
            DevTokenVerification::Unverified
        );
        srv_err.abort();
    }
}
