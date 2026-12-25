//! Encrypted token storage, browser probe cache, and full sign-out/wipe lifecycle.
//!
//! - Stores `musicUserToken` exclusively through Rune's `CredentialStore` (`CHACHA20_POLY1305`).
//! - Persists non-secret host metadata (`credential_ref`, `preferred_port`, `browser_cache`) in
//!   `<config_dir>/apple_music_desktop_host.json` with `0600` atomic writes.
//! - `wipe_all()` deletes the encrypted credential, resets metadata, and recursively removes the
//!   dedicated browser profile directory so no Apple cookies or `localStorage` survive.

use std::collections::BTreeMap;
use std::fs;
use std::mem;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use database::credentials::{
    Credential, CredentialRef, CredentialStore, CredentialStoreError, Secret,
};
use serde::{Deserialize, Serialize};

use crate::apple_music_desktop::developer_token::write_private_atomic;

/// Node-local metadata file for the desktop Apple Music host.
pub(crate) const HOST_STATE_FILE: &str = "apple_music_desktop_host.json";

/// Dedicated isolated browser profile directory inside `<config_dir>`.
pub(crate) const BROWSER_PROFILE_DIR: &str = "apple_music_browser_profile";

/// Runtime directory holding short-lived `0600` bootstrap HTML files.
pub(crate) const RUNTIME_DIR: &str = "apple_music_runtime";

/// Negative probe cache lifetime (24 hours).
pub(crate) const NEGATIVE_CACHE_TTL_SECS: i64 = 24 * 60 * 60;

const CREDENTIAL_USERNAME: &str = "apple_music_user_token";

/// Fingerprint invalidating cached DRM probe results when the binary or environment changes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct BrowserFingerprint {
    pub(crate) browser_id: String,
    pub(crate) arch: String,
    pub(crate) canonical_path: String,
    pub(crate) mtime_secs: u64,
    pub(crate) size: u64,
    pub(crate) mode: u32,
}

impl BrowserFingerprint {
    /// Builds a cache key string suitable for JSON map indexing.
    pub(crate) fn cache_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{:o}",
            self.browser_id, self.arch, self.canonical_path, self.mtime_secs, self.size, self.mode
        )
    }
}

/// Cached capability result for one browser fingerprint.
///
/// `capability_passed` (EME probe) and `full_track_verified` (actual full-track DRM playback)
/// are intentionally stored separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BrowserCacheEntry {
    pub(crate) fingerprint: BrowserFingerprint,
    pub(crate) capability_passed: bool,
    pub(crate) full_track_verified: bool,
    pub(crate) checked_at_secs: i64,
    pub(crate) failure_reason: Option<String>,
}

impl BrowserCacheEntry {
    /// Whether this cached entry is still valid at `now_secs`.
    ///
    /// Positive entries stay valid until the fingerprint changes; negative entries expire after
    /// [`NEGATIVE_CACHE_TTL_SECS`].
    pub(crate) fn is_valid(&self, current_fp: &BrowserFingerprint, now_secs: i64) -> bool {
        if &self.fingerprint != current_fp {
            return false;
        }
        if self.capability_passed {
            true
        } else {
            now_secs.saturating_sub(self.checked_at_secs) < NEGATIVE_CACHE_TTL_SECS
        }
    }
}

/// Non-secret state persisted at `<config_dir>/apple_music_desktop_host.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct DesktopHostState {
    pub(crate) credential_ref: Option<CredentialRef>,
    /// Credential references whose removal failed and must be retried on later cleanup.
    #[serde(default)]
    pub(crate) pending_credential_removals: Vec<CredentialRef>,
    /// Set when a sign-out or removal wipe partially failed and must be retried before reuse.
    #[serde(default)]
    pub(crate) pending_wipe: bool,
    /// Random preferred loopback port for Option (b) fallback when `musicUserToken` setter fails.
    pub(crate) preferred_port: Option<u16>,
    /// Whether Option (b) fallback is active (prefer `preferred_port` on headless launches).
    #[serde(default)]
    pub(crate) use_preferred_port: bool,
    #[serde(default)]
    pub(crate) browser_cache: BTreeMap<String, BrowserCacheEntry>,
}

/// Coordinates encrypted token storage, host state JSON, and browser profile cleanup.
pub(crate) struct DesktopTokenStore {
    config_dir: PathBuf,
    credentials: std::sync::Arc<CredentialStore>,
}

impl DesktopTokenStore {
    /// Opens a token store rooted at `config_dir` backed by the node's [`CredentialStore`].
    pub(crate) fn new(config_dir: &Path, credentials: std::sync::Arc<CredentialStore>) -> Self {
        Self {
            config_dir: config_dir.to_owned(),
            credentials,
        }
    }

    pub(crate) fn state_path(&self) -> PathBuf {
        self.config_dir.join(HOST_STATE_FILE)
    }

    pub(crate) fn profile_dir(&self) -> PathBuf {
        self.config_dir.join(BROWSER_PROFILE_DIR)
    }

    pub(crate) fn runtime_dir(&self) -> PathBuf {
        self.config_dir.join(RUNTIME_DIR)
    }

    pub(crate) fn load_state(&self) -> DesktopHostState {
        let Ok(raw) = fs::read_to_string(self.state_path()) else {
            return DesktopHostState::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub(crate) fn save_state(&self, state: &DesktopHostState) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(state).context("serialize desktop host state")?;
        write_private_atomic(&self.state_path(), &bytes)
    }

    /// Saves `music_user_token` encrypted in [`CredentialStore`] and records its reference.
    /// Refuses to persist a new credential while a previous sign-out wipe is still pending so
    /// a later cleanup retry cannot overwrite or wipe the new session.
    pub(crate) async fn save_user_token(&self, music_user_token: &str) -> Result<CredentialRef> {
        let mut state = self.load_state();
        if state.pending_wipe {
            anyhow::bail!("previous desktop Apple Music cleanup is still pending");
        }
        let cred = Credential {
            username: CREDENTIAL_USERNAME.to_owned(),
            secret: Secret::new(music_user_token.as_bytes().to_vec()),
        };
        let reference = if let Some(existing) = state.credential_ref {
            match self.credentials.replace(existing, &cred).await {
                Ok(()) => existing,
                Err(CredentialStoreError::CredentialMissing(_)) => {
                    self.credentials.put(cred).await?
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            self.credentials.put(cred).await?
        };
        state.credential_ref = Some(reference);
        self.save_state(&state)?;
        Ok(reference)
    }

    /// Reads the decrypted `musicUserToken`, if present and not awaiting cleanup.
    pub(crate) async fn load_user_token(&self) -> Result<Option<String>> {
        let state = self.load_state();
        if state.pending_wipe {
            return Ok(None);
        }
        let Some(reference) = state.credential_ref else {
            return Ok(None);
        };
        match self.credentials.get(reference).await {
            Ok(cred) => {
                let text = std::str::from_utf8(cred.secret.as_bytes())
                    .context("stored musicUserToken is not UTF-8")?;
                Ok((!text.is_empty()).then(|| text.to_owned()))
            }
            Err(CredentialStoreError::CredentialMissing(_)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Whether durable cleanup metadata from a prior failed clear or wipe still needs retry.
    pub(crate) fn has_pending_cleanup(&self) -> bool {
        let state = self.load_state();
        state.pending_wipe || !state.pending_credential_removals.is_empty()
    }

    /// Whether a prior full sign-out/removal wipe still has not completed cleanly.
    pub(crate) fn has_pending_wipe(&self) -> bool {
        self.load_state().pending_wipe
    }

    /// Retries any previously failed credential deletions without disturbing an active sign-in.
    pub(crate) async fn retry_pending_cleanup(&self) -> Result<()> {
        let mut state = self.load_state();
        if state.pending_wipe {
            return self.wipe_all().await;
        }
        if state.pending_credential_removals.is_empty() {
            return Ok(());
        }
        let first_err = self.drain_pending_credential_removals(&mut state).await;
        let save_res = self.save_state(&state);
        match (first_err, save_res) {
            (Some(err), _) => Err(err),
            (None, Err(err)) => Err(err),
            (None, Ok(())) => Ok(()),
        }
    }

    async fn drain_pending_credential_removals(
        &self,
        state: &mut DesktopHostState,
    ) -> Option<anyhow::Error> {
        let mut first_error: Option<anyhow::Error> = None;
        let mut remaining = Vec::new();
        for reference in mem::take(&mut state.pending_credential_removals) {
            match self.credentials.remove(reference).await {
                Ok(()) | Err(CredentialStoreError::CredentialMissing(_)) => {}
                Err(error) => {
                    if !remaining.contains(&reference) {
                        remaining.push(reference);
                    }
                    if first_error.is_none() {
                        first_error = Some(error.into());
                    }
                }
            }
        }
        state.pending_credential_removals = remaining;
        first_error
    }

    /// Stores the Option (b) fallback preferred loopback port.
    pub(crate) fn set_preferred_port(&self, port: Option<u16>) -> Result<()> {
        let mut state = self.load_state();
        state.preferred_port = port;
        self.save_state(&state)
    }

    /// Enables or disables Option (b) preferred-port mode for future headless launches.
    pub(crate) fn set_use_preferred_port(&self, enabled: bool) -> Result<()> {
        let mut state = self.load_state();
        state.use_preferred_port = enabled;
        self.save_state(&state)
    }

    /// Returns a cached browser probe entry if its fingerprint matches and it has not expired.
    pub(crate) fn cached_browser(
        &self,
        fingerprint: &BrowserFingerprint,
        now_secs: i64,
    ) -> Option<BrowserCacheEntry> {
        let state = self.load_state();
        let entry = state.browser_cache.get(&fingerprint.cache_key())?;
        entry.is_valid(fingerprint, now_secs).then(|| entry.clone())
    }

    /// Updates the browser probe cache entry for `fingerprint`.
    pub(crate) fn record_browser_probe(
        &self,
        fingerprint: BrowserFingerprint,
        capability_passed: bool,
        full_track_verified: bool,
        failure_reason: Option<String>,
        now_secs: i64,
    ) -> Result<()> {
        let mut state = self.load_state();
        let key = fingerprint.cache_key();
        state.browser_cache.insert(
            key,
            BrowserCacheEntry {
                fingerprint,
                capability_passed,
                full_track_verified,
                checked_at_secs: now_secs,
                failure_reason,
            },
        );
        self.save_state(&state)
    }

    /// Clears the encrypted `musicUserToken` and detaches `credential_ref` while leaving caches.
    ///
    /// If credential deletion fails, `credential_ref` is still detached and persisted as `None`
    /// while the failed reference is retained in `pending_credential_removals` so the rejected
    /// token can never be reused and later cleanup can retry deletion.
    pub(crate) async fn clear_user_token(&self) -> Result<()> {
        let mut state = self.load_state();
        if let Some(reference) = state.credential_ref.take()
            && !state.pending_credential_removals.contains(&reference)
        {
            state.pending_credential_removals.push(reference);
        }
        let remove_err = self.drain_pending_credential_removals(&mut state).await;
        let save_res = self.save_state(&state);
        match (remove_err, save_res) {
            (Some(err), _) => Err(err),
            (None, Err(err)) => Err(err),
            (None, Ok(())) => Ok(()),
        }
    }

    /// Full wipe on sign-out, library removal, or account switch:
    /// Always runs all 4 cleanup steps (credential store, state JSON, profile dir, runtime dir)
    /// so a failure in one step never leaves browser cookies or tokens untracked. Failed
    /// credential removals stay in `pending_credential_removals` and `pending_wipe` stays true
    /// until a subsequent wipe completes cleanly.
    pub(crate) async fn wipe_all(&self) -> Result<()> {
        let mut first_error: Option<anyhow::Error> = None;

        let mut state = self.load_state();
        if let Some(reference) = state.credential_ref.take()
            && !state.pending_credential_removals.contains(&reference)
        {
            state.pending_credential_removals.push(reference);
        }
        if let Some(err) = self.drain_pending_credential_removals(&mut state).await
            && first_error.is_none()
        {
            first_error = Some(err);
        }
        state.preferred_port = None;
        state.use_preferred_port = false;

        let profile = self.profile_dir();
        if profile.exists()
            && let Err(error) = fs::remove_dir_all(&profile)
                .with_context(|| format!("remove browser profile {}", profile.display()))
            && first_error.is_none()
        {
            first_error = Some(error);
        }
        let runtime = self.runtime_dir();
        if runtime.exists()
            && let Err(error) = fs::remove_dir_all(&runtime)
                .with_context(|| format!("remove runtime dir {}", runtime.display()))
            && first_error.is_none()
        {
            first_error = Some(error);
        }

        state.pending_wipe = first_error.is_some();
        if let Err(error) = self.save_state(&state)
            && first_error.is_none()
        {
            first_error = Some(error);
        }

        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

pub(crate) fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tempfile::TempDir;

    fn sample_fp(path: &str) -> BrowserFingerprint {
        BrowserFingerprint {
            browser_id: "chrome".to_owned(),
            arch: "aarch64".to_owned(),
            canonical_path: path.to_owned(),
            mtime_secs: 100,
            size: 200,
            mode: 0o100755,
        }
    }

    #[tokio::test]
    async fn token_is_encrypted_and_wipe_all_clears_credentials_port_and_profile() {
        let dir = TempDir::new().unwrap();
        let creds = Arc::new(CredentialStore::open(dir.path()));
        let store = DesktopTokenStore::new(dir.path(), creds);

        let secret = "super-secret-music-user-token-xyz";
        let _ref = store.save_user_token(secret).await.unwrap();
        store.set_preferred_port(Some(49123)).unwrap();
        fs::create_dir_all(store.profile_dir().join("Default")).unwrap();
        fs::write(store.profile_dir().join("Default/Cookies"), b"apple").unwrap();
        fs::create_dir_all(store.runtime_dir()).unwrap();
        fs::write(store.runtime_dir().join("boot-1.html"), b"secret").unwrap();

        // Plaintext token must never appear in state JSON or credentials.enc.
        let state_raw = fs::read_to_string(store.state_path()).unwrap();
        assert!(!state_raw.contains(secret));
        let enc_raw = fs::read(dir.path().join("credentials.enc")).unwrap();
        assert!(
            !enc_raw
                .windows(secret.len())
                .any(|w| w == secret.as_bytes())
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.state_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert_eq!(
            store.load_user_token().await.unwrap().as_deref(),
            Some(secret)
        );
        assert_eq!(store.load_state().preferred_port, Some(49123));

        store.wipe_all().await.unwrap();
        assert_eq!(store.load_user_token().await.unwrap(), None);
        assert_eq!(store.load_state().credential_ref, None);
        assert_eq!(store.load_state().preferred_port, None);
        assert!(!store.profile_dir().exists());
        assert!(!store.runtime_dir().exists());
    }

    #[test]
    fn browser_cache_separates_capability_from_full_track_and_expires_negative_entries() {
        let dir = TempDir::new().unwrap();
        let creds = Arc::new(CredentialStore::open(dir.path()));
        let store = DesktopTokenStore::new(dir.path(), creds);
        let fp = sample_fp("/opt/google/chrome/google-chrome");

        store
            .record_browser_probe(fp.clone(), false, false, Some("no_eme".to_owned()), 1_000)
            .unwrap();
        assert!(store.cached_browser(&fp, 1_000 + 60).is_some());
        assert!(
            store
                .cached_browser(&fp, 1_000 + NEGATIVE_CACHE_TTL_SECS)
                .is_none()
        );

        store
            .record_browser_probe(fp.clone(), true, false, None, 2_000)
            .unwrap();
        let entry = store
            .cached_browser(&fp, 2_000 + 10 * NEGATIVE_CACHE_TTL_SECS)
            .unwrap();
        assert!(entry.capability_passed);
        assert!(!entry.full_track_verified);

        let changed_fp = BrowserFingerprint {
            mtime_secs: 101,
            ..fp
        };
        assert!(store.cached_browser(&changed_fp, 2_000).is_none());
    }

    #[tokio::test]
    async fn pending_wipe_blocks_token_load_and_retries_cleanup_cleanly() {
        let dir = TempDir::new().unwrap();
        let creds = Arc::new(CredentialStore::open(dir.path()));
        let store = DesktopTokenStore::new(dir.path(), creds);

        let reference = store.save_user_token("secret-token-pending").await.unwrap();
        let mut state = store.load_state();
        state.pending_wipe = true;
        state.pending_credential_removals.push(reference);
        store.save_state(&state).unwrap();

        assert!(store.has_pending_cleanup());
        assert!(store.has_pending_wipe());
        assert_eq!(store.load_user_token().await.unwrap(), None);
        assert!(
            store
                .save_user_token("new-token-while-pending")
                .await
                .is_err()
        );

        store.retry_pending_cleanup().await.unwrap();
        assert!(!store.has_pending_cleanup());
        assert!(!store.has_pending_wipe());
        assert_eq!(store.load_user_token().await.unwrap(), None);
        assert!(store.load_state().pending_credential_removals.is_empty());
    }
}
