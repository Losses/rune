//! Runtime wiring between `asset-store` and consumer crates (`name-reading`, `semantic-tone`,
//! and `database::actions::readings`), plus persisted manifest URL settings, pre-commit
//! validation, transactional activation, and status snapshots.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, anyhow};
use asset_store::{
    ASSET_ID_IPADIC, ASSET_ID_SEMANTIC_TONE_285D, ASSET_ID_SEMANTIC_TONE_CLAP,
    ASSET_ID_SEMANTIC_TONE_SAE, AssetManifest, AssetManifestEntry, AssetStore, AssetStoreConfig,
    AssetValidator, DownloadPhase, DownloadProgress, InstallHooks, InstalledAsset,
    atomic_write_file,
};
use database::actions::readings::clear_reading_cache;
use log::{info, warn};
use name_reading::{
    DictionarySource, active_dictionary_source, probe_dictionary_source, reload_dictionary,
    set_external_dictionary_dir, validate_dictionary_dir,
};
use semantic_tone::{
    ModelSource, active_model_source, external_clap_dir, external_sae_dir, probe_model_source,
    reload_default_model, set_external_clap_dir, set_external_model_dir, set_external_sae_dir,
    validate_clap_dir, validate_model_dir, validate_sae_dir,
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::messages::{
    AssetActiveSource, AssetDownloadState, AssetManifestSourceMode, AssetStatusEntry,
};

/// Environment variable allowing operators or tests to configure an optional asset manifest URL.
pub const ENV_ASSET_MANIFEST_URL: &str = "RUNE_ASSET_MANIFEST_URL";
/// Built-in default remote catalog hosting Rune's optional offline assets.
pub const DEFAULT_ASSET_MANIFEST_URL: &str =
    "https://github.com/Losses/rune-assets/releases/latest/download/manifest.json";
const SETTINGS_FILENAME: &str = "settings.json";
const EXPECTED_IPADIC_FORMAT_VERSION: u32 = 3;
const EXPECTED_MODEL_FORMAT_VERSION: u32 = 1;
const SAE_FILENAME: &str = "semantic_tone_sae_htsat_fp16.safetensors";
const CLAP_PROJECTOR_FILENAME: &str = "semantic_tone_clap_projector.bin";

/// Well-known asset IDs always surfaced in the settings UI in stable display order.
pub const WELL_KNOWN_ASSET_IDS: [&str; 4] = [
    ASSET_ID_IPADIC,
    ASSET_ID_SEMANTIC_TONE_285D,
    ASSET_ID_SEMANTIC_TONE_SAE,
    ASSET_ID_SEMANTIC_TONE_CLAP,
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedAssetSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_mode: Option<AssetManifestSourceMode>,
    #[serde(default)]
    manifest_url: Option<String>,
}

/// Live in-memory transfer state and last error for each asset.
#[derive(Debug, Clone)]
pub struct AssetTransferStatus {
    pub last_task_id: u64,
    pub state: AssetDownloadState,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub last_error: Option<String>,
}

impl Default for AssetTransferStatus {
    fn default() -> Self {
        Self {
            last_task_id: 0,
            state: AssetDownloadState::Idle,
            bytes_downloaded: 0,
            total_bytes: None,
            last_error: None,
        }
    }
}

/// Shared tracker storing latest progress events and failure messages for UI snapshot queries.
#[derive(Debug, Default)]
pub struct AssetProgressTracker {
    entries: Mutex<HashMap<String, AssetTransferStatus>>,
}

impl AssetProgressTracker {
    /// Update the live transfer status from an ordered `asset-store` progress event.
    ///
    /// Returns `false` when the event was dropped (stale `task_id`, late non-terminal event after
    /// failure/cancellation, or redundant `task_id == 0` `Connecting` while active) so callers do
    /// not forward dropped events to the UI.
    pub fn record_progress(&self, event: &DownloadProgress) -> bool {
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = map.entry(event.asset_id.clone()).or_default();
        if event.task_id > 0 && event.task_id < entry.last_task_id {
            return false;
        }
        let incoming = map_download_phase(event.phase);
        if event.task_id == 0
            && incoming == AssetDownloadState::Connecting
            && matches!(
                entry.state,
                AssetDownloadState::Connecting
                    | AssetDownloadState::Downloading
                    | AssetDownloadState::Verifying
                    | AssetDownloadState::Extracting
            )
        {
            return false;
        }
        if event.task_id == entry.last_task_id
            && matches!(
                entry.state,
                AssetDownloadState::Failed | AssetDownloadState::Cancelled
            )
            && matches!(
                incoming,
                AssetDownloadState::Downloading
                    | AssetDownloadState::Verifying
                    | AssetDownloadState::Extracting
            )
        {
            return false;
        }
        if event.task_id > entry.last_task_id {
            entry.last_task_id = event.task_id;
        }
        entry.state = incoming;
        entry.bytes_downloaded = event.bytes_downloaded;
        entry.total_bytes = event.total_bytes;
        match event.phase {
            DownloadPhase::Failed => {
                if let Some(err) = &event.error {
                    entry.last_error = Some(err.clone());
                }
            }
            DownloadPhase::Connecting | DownloadPhase::Completed | DownloadPhase::Cancelled => {
                entry.last_error = None;
            }
            _ => {}
        }
        true
    }

    /// Record a failure that occurred before an install task was spawned, without overwriting an
    /// active transfer for the same asset.
    pub fn record_pre_task_failure(&self, asset_id: &str, message: String) {
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = map.entry(asset_id.to_owned()).or_default();
        if matches!(
            entry.state,
            AssetDownloadState::Connecting
                | AssetDownloadState::Downloading
                | AssetDownloadState::Verifying
                | AssetDownloadState::Extracting
        ) {
            return;
        }
        entry.state = AssetDownloadState::Failed;
        entry.last_error = Some(message);
    }

    /// Record a terminal failure reason for `asset_id`.
    #[allow(dead_code)]
    pub fn record_failure(&self, asset_id: &str, message: String) {
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = map.entry(asset_id.to_owned()).or_default();
        entry.state = AssetDownloadState::Failed;
        entry.last_error = Some(message);
    }

    /// Record that a download for `asset_id` was cancelled.
    pub fn record_cancelled(&self, asset_id: &str) {
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = map.entry(asset_id.to_owned()).or_default();
        entry.state = AssetDownloadState::Cancelled;
        entry.last_error = None;
    }

    /// Clear transient status after an asset is removed.
    pub fn clear(&self, asset_id: &str) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(asset_id);
    }

    /// Fetch the latest tracked transfer status for `asset_id`.
    pub fn get(&self, asset_id: &str) -> AssetTransferStatus {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(asset_id)
            .cloned()
            .unwrap_or_default()
    }
}

/// Complete snapshot of known, installed, and manifest-listed assets returned to Dart.
#[derive(Debug, Clone)]
pub struct AssetStatusSnapshot {
    pub source_mode: AssetManifestSourceMode,
    pub manifest_url: Option<String>,
    pub has_manifest: bool,
    pub total_external_bytes: u64,
    pub assets: Vec<AssetStatusEntry>,
}

/// Map an `asset-store` [`DownloadPhase`] to the Rinf [`AssetDownloadState`].
pub fn map_download_phase(phase: DownloadPhase) -> AssetDownloadState {
    match phase {
        DownloadPhase::Connecting => AssetDownloadState::Connecting,
        DownloadPhase::Downloading => AssetDownloadState::Downloading,
        DownloadPhase::Verifying => AssetDownloadState::Verifying,
        DownloadPhase::Extracting => AssetDownloadState::Extracting,
        DownloadPhase::Completed => AssetDownloadState::Completed,
        DownloadPhase::Failed => AssetDownloadState::Failed,
        DownloadPhase::Cancelled => AssetDownloadState::Cancelled,
    }
}

/// Runtime configuration derived from the node's configuration directory.
#[derive(Debug, Clone)]
pub struct AssetRuntimeConfig {
    /// Store root directory (`<config_dir>/models`).
    pub root_dir: PathBuf,
    /// Active remote catalog mode (`Default`, `Custom`, or `Disabled`).
    pub source_mode: AssetManifestSourceMode,
    /// Optional manifest URL; `None` keeps startup completely offline with zero network traffic.
    pub manifest_url: Option<Url>,
}

impl AssetRuntimeConfig {
    /// Build runtime configuration under `<config_dir>/models`.
    ///
    /// If `<config_dir>/models/settings.json` exists, its persisted mode and URL win (legacy
    /// files without `source_mode` map non-empty URL to `Custom` and `null`/empty to `Disabled`).
    /// Otherwise checks `RUNE_ASSET_MANIFEST_URL` (empty string disables remote downloads; valid
    /// URL selects `Custom`), and defaults to [`DEFAULT_ASSET_MANIFEST_URL`].
    pub fn from_config_dir(config_dir: &Path) -> Self {
        let root_dir = config_dir.join("models");
        let settings_path = root_dir.join(SETTINGS_FILENAME);
        let (source_mode, manifest_url) = if settings_path.is_file() {
            load_persisted_manifest_source(&settings_path)
        } else {
            resolve_env_manifest_source(env::var(ENV_ASSET_MANIFEST_URL).ok().as_deref())
        };
        Self {
            root_dir,
            source_mode,
            manifest_url,
        }
    }

    /// Convert into an [`AssetStoreConfig`].
    pub fn into_store_config(self) -> AssetStoreConfig {
        AssetStoreConfig::new(self.root_dir).with_manifest_url(self.manifest_url)
    }
}

/// Parse the built-in default manifest URL.
pub fn default_manifest_url() -> Url {
    Url::parse(DEFAULT_ASSET_MANIFEST_URL).expect("DEFAULT_ASSET_MANIFEST_URL must be valid")
}

/// Infer a [`AssetManifestSourceMode`] from an active store URL when no explicit persisted mode
/// is supplied.
pub fn infer_source_mode(manifest_url: Option<&Url>) -> AssetManifestSourceMode {
    match manifest_url {
        None => AssetManifestSourceMode::Disabled,
        Some(url) if url.as_str() == DEFAULT_ASSET_MANIFEST_URL => {
            AssetManifestSourceMode::DefaultSource
        }
        Some(_) => AssetManifestSourceMode::Custom,
    }
}

fn load_persisted_manifest_source(settings_path: &Path) -> (AssetManifestSourceMode, Option<Url>) {
    let bytes = match fs::read(settings_path) {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!(
                "Failed to read asset settings '{}': {err}",
                settings_path.display()
            );
            return (AssetManifestSourceMode::Disabled, None);
        }
    };
    resolve_persisted_manifest_source(&bytes, settings_path)
}

fn resolve_persisted_manifest_source(
    bytes: &[u8],
    settings_path: &Path,
) -> (AssetManifestSourceMode, Option<Url>) {
    let settings: PersistedAssetSettings = match serde_json::from_slice(bytes) {
        Ok(settings) => settings,
        Err(err) => {
            warn!(
                "Ignoring invalid asset settings '{}': {err}",
                settings_path.display()
            );
            return (AssetManifestSourceMode::Disabled, None);
        }
    };
    match settings.source_mode {
        Some(AssetManifestSourceMode::DefaultSource) => (
            AssetManifestSourceMode::DefaultSource,
            Some(default_manifest_url()),
        ),
        Some(AssetManifestSourceMode::Disabled) => (AssetManifestSourceMode::Disabled, None),
        Some(AssetManifestSourceMode::Custom) | None => {
            let Some(raw) = settings
                .manifest_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (AssetManifestSourceMode::Disabled, None);
            };
            match Url::parse(raw) {
                Ok(url) => (AssetManifestSourceMode::Custom, Some(url)),
                Err(err) => {
                    warn!("Ignoring invalid persisted manifest URL '{raw}': {err}");
                    (AssetManifestSourceMode::Disabled, None)
                }
            }
        }
    }
}

fn resolve_env_manifest_source(raw: Option<&str>) -> (AssetManifestSourceMode, Option<Url>) {
    match raw {
        None => (
            AssetManifestSourceMode::DefaultSource,
            Some(default_manifest_url()),
        ),
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return (AssetManifestSourceMode::Disabled, None);
            }
            match Url::parse(trimmed) {
                Ok(url) => (AssetManifestSourceMode::Custom, Some(url)),
                Err(err) => {
                    warn!("Ignoring invalid {ENV_ASSET_MANIFEST_URL} value '{value}': {err}");
                    (
                        AssetManifestSourceMode::DefaultSource,
                        Some(default_manifest_url()),
                    )
                }
            }
        }
    }
}

/// Atomically persist the configured manifest source mode and optional custom URL to
/// `<config_dir>/models/settings.json`.
pub fn save_manifest_settings(
    config_dir: &Path,
    mode: AssetManifestSourceMode,
    url: Option<&Url>,
) -> Result<()> {
    let models_dir = config_dir.join("models");
    let payload = PersistedAssetSettings {
        source_mode: Some(mode),
        manifest_url: match mode {
            AssetManifestSourceMode::Custom => url.map(ToString::to_string),
            AssetManifestSourceMode::DefaultSource | AssetManifestSourceMode::Disabled => None,
        },
    };
    let json = serde_json::to_vec_pretty(&payload).context("Serialize asset settings")?;
    atomic_write_file(&models_dir.join(SETTINGS_FILENAME), &json)
        .context("Persist asset settings file")?;
    Ok(())
}

/// Atomically persist a custom manifest URL (or `Disabled` when `None`).
#[cfg(test)]
pub fn save_manifest_url(config_dir: &Path, url: Option<&Url>) -> Result<()> {
    let mode = match url {
        Some(_) => AssetManifestSourceMode::Custom,
        None => AssetManifestSourceMode::Disabled,
    };
    save_manifest_settings(config_dir, mode, url)
}

/// Initialize the node's [`AssetStore`] and resolved source mode from `config_dir` without
/// performing any network requests.
pub fn build_asset_store_with_mode(
    config_dir: &Path,
) -> Result<(Arc<AssetStore>, AssetManifestSourceMode)> {
    let runtime_config = AssetRuntimeConfig::from_config_dir(config_dir);
    let mode = runtime_config.source_mode;
    let store = AssetStore::new(runtime_config.into_store_config())?;
    Ok((Arc::new(store), mode))
}

/// Initialize the node's [`AssetStore`] from `config_dir` without performing any network requests.
#[allow(dead_code)]
pub fn build_asset_store(config_dir: &Path) -> Result<Arc<AssetStore>> {
    build_asset_store_with_mode(config_dir).map(|(store, _)| store)
}

/// Pre-commit validator verifying `format_version` and loadability of staged candidate assets
/// before `index.json` is committed or any previous version is removed.
pub fn asset_validator() -> AssetValidator {
    Arc::new(validate_staged_asset)
}

/// Validate `format_version` and consumer-crate loadability for a staged asset directory.
pub fn validate_staged_asset(dir: &Path, entry: &AssetManifestEntry) -> Result<(), String> {
    check_format_version(&entry.id, entry.format_version)?;
    match entry.id.as_str() {
        ASSET_ID_IPADIC => validate_dictionary_dir(dir),
        ASSET_ID_SEMANTIC_TONE_285D => validate_model_dir(dir),
        ASSET_ID_SEMANTIC_TONE_SAE => validate_sae_dir(dir),
        ASSET_ID_SEMANTIC_TONE_CLAP => validate_clap_dir(dir),
        _ => Ok(()),
    }
}

fn check_format_version(asset_id: &str, format_version: u32) -> Result<(), String> {
    let expected = match asset_id {
        ASSET_ID_IPADIC => Some(EXPECTED_IPADIC_FORMAT_VERSION),
        ASSET_ID_SEMANTIC_TONE_285D | ASSET_ID_SEMANTIC_TONE_SAE | ASSET_ID_SEMANTIC_TONE_CLAP => {
            Some(EXPECTED_MODEL_FORMAT_VERSION)
        }
        _ => None,
    };
    if let Some(exp) = expected
        && format_version != exp
    {
        return Err(format!(
            "Unsupported format_version {format_version} for '{asset_id}' (expected {exp})"
        ));
    }
    Ok(())
}

/// Sum the real on-disk byte size of all externally indexed assets (including partially deleted
/// copies retained for retryable cleanup).
pub fn total_external_bytes(store: &AssetStore) -> u64 {
    store
        .list_indexed()
        .into_iter()
        .map(|asset| asset.effective_disk_size_bytes())
        .fold(0u64, u64::saturating_add)
}

/// Build the full status snapshot for well-known assets, manifest entries, and any custom assets
/// already installed on disk, using the explicitly provided `source_mode`.
pub fn build_asset_status_snapshot_for_mode(
    store: &AssetStore,
    tracker: &AssetProgressTracker,
    source_mode: AssetManifestSourceMode,
) -> AssetStatusSnapshot {
    let cached = store.cached_manifest();
    let manifest_url = store.manifest_url().map(|u| u.to_string());
    let has_manifest = cached.is_some();

    let mut ordered_ids: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for id in WELL_KNOWN_ASSET_IDS {
        seen.insert(id.to_owned());
        ordered_ids.push(id.to_owned());
    }
    if let Some(manifest) = &cached {
        for entry in &manifest.assets {
            if seen.insert(entry.id.clone()) {
                ordered_ids.push(entry.id.clone());
            }
        }
    }
    for installed in store.list_indexed() {
        if seen.insert(installed.id.clone()) {
            ordered_ids.push(installed.id);
        }
    }

    let assets = ordered_ids
        .into_iter()
        .map(|id| {
            build_asset_status_entry_for_mode(&id, store, cached.as_ref(), tracker, source_mode)
        })
        .collect();

    AssetStatusSnapshot {
        source_mode,
        manifest_url,
        has_manifest,
        total_external_bytes: total_external_bytes(store),
        assets,
    }
}

/// Build the full status snapshot inferring `source_mode` from the store's active manifest URL.
#[cfg(test)]
pub fn build_asset_status_snapshot(
    store: &AssetStore,
    tracker: &AssetProgressTracker,
) -> AssetStatusSnapshot {
    let source_mode = infer_source_mode(store.manifest_url().as_ref());
    build_asset_status_snapshot_for_mode(store, tracker, source_mode)
}

/// Build a status entry for one `asset_id` using the provided `source_mode`.
pub fn build_asset_status_entry_for_mode(
    asset_id: &str,
    store: &AssetStore,
    cached_manifest: Option<&AssetManifest>,
    tracker: &AssetProgressTracker,
    source_mode: AssetManifestSourceMode,
) -> AssetStatusEntry {
    let installed = store.installed_asset(asset_id);
    let indexed = installed.clone().or_else(|| store.indexed_asset(asset_id));
    let manifest_entry = cached_manifest.and_then(|m| m.find(asset_id));
    let active_source = resolve_active_source(asset_id, installed.as_ref());
    let transfer = tracker.get(asset_id);

    let update_available = match (&installed, manifest_entry) {
        (Some(inst), Some(man)) => !AssetStore::matches_manifest_entry(inst, man),
        _ => false,
    };
    let is_active = matches!(
        transfer.state,
        AssetDownloadState::Connecting
            | AssetDownloadState::Downloading
            | AssetDownloadState::Verifying
            | AssetDownloadState::Extracting
    );
    let available_in_manifest = manifest_entry.is_some();
    let embedded_matches_manifest = asset_id == ASSET_ID_SEMANTIC_TONE_285D
        && installed.is_none()
        && active_source == AssetActiveSource::Embedded
        && manifest_entry.is_some_and(|m| {
            m.sha256
                .eq_ignore_ascii_case(semantic_tone::DEFAULT_MODEL_SHA256)
        });
    let needs_activation = installed.is_some() && active_source != AssetActiveSource::External;
    let can_download = !is_active
        && source_mode != AssetManifestSourceMode::Disabled
        && !embedded_matches_manifest
        && (update_available
            || needs_activation
            || (installed.is_none()
                && (available_in_manifest
                    || (active_source == AssetActiveSource::None && asset_id == ASSET_ID_IPADIC))));

    AssetStatusEntry {
        id: asset_id.to_owned(),
        active_source,
        installed_externally: indexed.is_some(),
        installed_version: indexed.as_ref().map(|a| a.version.clone()),
        installed_sha256: indexed.as_ref().map(|a| a.sha256.clone()),
        installed_size_bytes: indexed.as_ref().map(|a| a.size_bytes),
        installed_disk_size_bytes: indexed
            .as_ref()
            .map(InstalledAsset::effective_disk_size_bytes),
        available_in_manifest,
        manifest_version: manifest_entry.map(|m| m.version.clone()),
        manifest_sha256: manifest_entry.map(|m| m.sha256.clone()),
        manifest_size_bytes: manifest_entry.map(|m| m.size_bytes),
        update_available,
        can_download,
        download_state: transfer.state,
        bytes_downloaded: transfer.bytes_downloaded,
        total_bytes: transfer
            .total_bytes
            .or_else(|| manifest_entry.map(|m| m.size_bytes)),
        last_error: transfer.last_error,
    }
}

/// Build a status entry inferring `source_mode` from the store's active manifest URL.
#[cfg(test)]
pub fn build_asset_status_entry(
    asset_id: &str,
    store: &AssetStore,
    cached_manifest: Option<&AssetManifest>,
    tracker: &AssetProgressTracker,
) -> AssetStatusEntry {
    let source_mode = infer_source_mode(store.manifest_url().as_ref());
    build_asset_status_entry_for_mode(asset_id, store, cached_manifest, tracker, source_mode)
}

fn resolve_active_source(asset_id: &str, installed: Option<&InstalledAsset>) -> AssetActiveSource {
    match asset_id {
        ASSET_ID_IPADIC => match probe_dictionary_source() {
            Some(DictionarySource::External(_)) => AssetActiveSource::External,
            Some(DictionarySource::Bundled(_)) => AssetActiveSource::Bundled,
            Some(DictionarySource::Embedded) => AssetActiveSource::Embedded,
            None => AssetActiveSource::None,
        },
        ASSET_ID_SEMANTIC_TONE_285D => match probe_model_source() {
            Some(ModelSource::External(_)) => AssetActiveSource::External,
            Some(ModelSource::Bundled(_)) => AssetActiveSource::Bundled,
            Some(ModelSource::Embedded) => AssetActiveSource::Embedded,
            None => AssetActiveSource::None,
        },
        ASSET_ID_SEMANTIC_TONE_SAE => {
            if let Some(dir) = external_sae_dir()
                && dir.join(SAE_FILENAME).is_file()
                && installed.is_some_and(|inst| inst.dir_path() == dir)
            {
                AssetActiveSource::External
            } else {
                AssetActiveSource::None
            }
        }
        ASSET_ID_SEMANTIC_TONE_CLAP => {
            if let Some(dir) = external_clap_dir()
                && dir.join(CLAP_PROJECTOR_FILENAME).is_file()
                && installed.is_some_and(|inst| inst.dir_path() == dir)
            {
                AssetActiveSource::External
            } else {
                AssetActiveSource::None
            }
        }
        _ => {
            if installed.is_some() {
                AssetActiveSource::External
            } else {
                AssetActiveSource::None
            }
        }
    }
}

/// Synchronize all well-known assets into their consumer crates.
///
/// Installed assets are activated; missing ones are explicitly deactivated so a recreated node
/// never inherits stale external paths left over by a previous node instance.
pub fn sync_installed_assets(store: &AssetStore) {
    for asset_id in WELL_KNOWN_ASSET_IDS {
        if let Some(installed) = store.installed_asset(asset_id) {
            if let Err(err) = activate_installed_asset(&installed) {
                warn!(
                    "Failed to activate installed asset '{asset_id}' from '{}': {err:#}",
                    installed.dir_path().display()
                );
            } else {
                info!(
                    "Activated installed asset '{asset_id}' version '{}' from '{}'",
                    installed.version,
                    installed.dir_path().display()
                );
            }
        } else {
            deactivate_asset(asset_id);
        }
    }
}

/// Build transactional install hooks (`validator`, `activator`, `rollback`) bound to a node's
/// cancellation token so shutdown prevents late activation while still rolling back any failed
/// in-flight commit cleanly.
pub fn asset_install_hooks(asset_id: &str, node_token: Arc<CancellationToken>) -> InstallHooks {
    let act_token = node_token;
    let rb_asset_id = asset_id.to_owned();
    InstallHooks {
        validator: Some(asset_validator()),
        activator: Some(Arc::new(move |candidate: &InstalledAsset| {
            if act_token.is_cancelled() {
                return Err("Node is shutting down".to_owned());
            }
            activate_installed_asset_unchecked_rollback(candidate).map_err(|err| format!("{err:#}"))
        })),
        // Always execute rollback even during shutdown so a failed index write never leaves a
        // deleted candidate directory registered in global consumer state.
        rollback: Some(Arc::new(move |previous: Option<&InstalledAsset>| {
            rollback_asset(&rb_asset_id, previous);
        })),
    }
}

/// Hot-load a verified installed asset into its consumer crate and verify the active source is
/// actually `External(expected_dir)`. On failure, leaves rollback to the caller (used inside
/// `AssetStore`'s transactional commit).
fn activate_installed_asset_unchecked_rollback(asset: &InstalledAsset) -> Result<()> {
    let dir = asset.dir_path();
    check_format_version(&asset.id, asset.format_version).map_err(|msg| anyhow!(msg))?;

    match asset.id.as_str() {
        ASSET_ID_IPADIC => {
            set_external_dictionary_dir(Some(dir.clone()));
            let _ = reload_dictionary();
            if active_dictionary_source() != Some(DictionarySource::External(dir.clone())) {
                warn!(
                    "External IPADIC dictionary at '{}' failed to activate as External source",
                    dir.display()
                );
                return Err(anyhow!(
                    "Failed to activate external Japanese IPADIC dictionary from '{}'",
                    dir.display()
                ));
            }
            clear_reading_cache();
        }
        ASSET_ID_SEMANTIC_TONE_285D => {
            set_external_model_dir(Some(dir.clone()));
            reload_default_model().map_err(|err| {
                anyhow!(
                    "Failed to load Semantic Tone model from '{}': {err}",
                    dir.display()
                )
            })?;
            if active_model_source() != Some(ModelSource::External(dir.clone())) {
                warn!(
                    "External Semantic Tone model at '{}' fell back instead of activating",
                    dir.display()
                );
                return Err(anyhow!(
                    "External Semantic Tone model at '{}' did not activate as External source",
                    dir.display()
                ));
            }
        }
        ASSET_ID_SEMANTIC_TONE_SAE => {
            validate_sae_dir(&dir).map_err(|msg| anyhow!(msg))?;
            set_external_sae_dir(Some(dir));
        }
        ASSET_ID_SEMANTIC_TONE_CLAP => {
            validate_clap_dir(&dir).map_err(|msg| anyhow!(msg))?;
            set_external_clap_dir(Some(dir));
        }
        _ => {}
    }
    Ok(())
}

/// Restore the previously installed external asset (if any) after a failed activation or index
/// commit. Falls back to built-in defaults only when `previous` is `None`.
pub fn rollback_asset(asset_id: &str, previous: Option<&InstalledAsset>) {
    match previous {
        Some(prev) => {
            let prev_dir = prev.dir_path();
            match asset_id {
                ASSET_ID_IPADIC => {
                    set_external_dictionary_dir(Some(prev_dir));
                    let _ = reload_dictionary();
                    clear_reading_cache();
                }
                ASSET_ID_SEMANTIC_TONE_285D => {
                    set_external_model_dir(Some(prev_dir));
                    let _ = reload_default_model();
                }
                ASSET_ID_SEMANTIC_TONE_SAE => {
                    set_external_sae_dir(Some(prev_dir));
                }
                ASSET_ID_SEMANTIC_TONE_CLAP => {
                    set_external_clap_dir(Some(prev_dir));
                }
                _ => {}
            }
        }
        None => deactivate_asset(asset_id),
    }
}

/// Hot-load a verified installed asset into its consumer crate and verify the active source is
/// actually `External(expected_dir)` rather than silently falling back to bundled/embedded.
///
/// Convenience entry point for startup sync; rolls back to defaults on failure.
pub fn activate_installed_asset(asset: &InstalledAsset) -> Result<()> {
    activate_installed_asset_with_previous(asset, None)
}

/// Hot-load `asset`, restoring `previous` (never blindly clearing to `None`) if activation fails.
pub fn activate_installed_asset_with_previous(
    asset: &InstalledAsset,
    previous: Option<&InstalledAsset>,
) -> Result<()> {
    if let Err(err) = activate_installed_asset_unchecked_rollback(asset) {
        rollback_asset(&asset.id, previous);
        return Err(err);
    }
    Ok(())
}

/// Detach external overrides for all well-known assets, falling back to bundled/embedded defaults.
///
/// Called when `AssetStore` cannot be opened on startup so the node never inherits stale external
/// overrides from an earlier node instance.
pub fn deactivate_all_external_assets() {
    for asset_id in WELL_KNOWN_ASSET_IDS {
        deactivate_asset(asset_id);
    }
}

/// Detach an external asset override and fall back to bundled/embedded defaults (if available).
pub fn deactivate_asset(asset_id: &str) {
    match asset_id {
        ASSET_ID_IPADIC => {
            set_external_dictionary_dir(None);
            let _ = reload_dictionary();
            clear_reading_cache();
        }
        ASSET_ID_SEMANTIC_TONE_285D => {
            set_external_model_dir(None);
            let _ = reload_default_model();
        }
        ASSET_ID_SEMANTIC_TONE_SAE => {
            set_external_sae_dir(None);
        }
        ASSET_ID_SEMANTIC_TONE_CLAP => {
            set_external_clap_dir(None);
        }
        _ => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use asset_store::{
        AssetFormat, AssetManifest, AssetManifestEntry, DownloadPolicy, MANIFEST_SCHEMA_VERSION,
    };
    use axum::Router;
    use axum::extract::State;
    use axum::http::header;
    use axum::routing::get;
    use semantic_tone::{
        ModelSource, active_default_model, active_model_source, is_default_model_available,
        load_active_clap_projector, sha256_hex,
    };
    use tempfile::TempDir;
    use tokio::net::TcpListener;

    /// Process-wide async lock serializing `hub` tests that touch global model/dictionary/SAE/CLAP
    /// registries.
    pub(crate) static GLOBAL_ASSET_TEST_LOCK: tokio::sync::Mutex<()> =
        tokio::sync::Mutex::const_new(());

    pub(crate) fn build_synthetic_rnst0001(input_dim: usize) -> Vec<u8> {
        let h1 = 4usize;
        let h2 = 4usize;
        let emb = 4usize;
        let zeros = |n: usize| vec![0.0_f32; n];
        let ones = |n: usize| vec![1.0_f32; n];
        let specs: Vec<(&str, Vec<usize>, Vec<f32>)> = vec![
            ("input_mean", vec![input_dim], zeros(input_dim)),
            ("input_std", vec![input_dim], ones(input_dim)),
            ("fc1.weight", vec![h1, input_dim], zeros(h1 * input_dim)),
            ("fc1.bias", vec![h1], zeros(h1)),
            ("ln1.weight", vec![h1], ones(h1)),
            ("ln1.bias", vec![h1], zeros(h1)),
            ("fc2.weight", vec![h2, h1], zeros(h2 * h1)),
            ("fc2.bias", vec![h2], zeros(h2)),
            ("ln2.weight", vec![h2], ones(h2)),
            ("ln2.bias", vec![h2], zeros(h2)),
            ("tone_head.weight", vec![6, h2], zeros(6 * h2)),
            ("tone_head.bias", vec![6], zeros(6)),
            ("channel_head.weight", vec![13, h2], zeros(13 * h2)),
            ("channel_head.bias", vec![13], zeros(13)),
            ("channel_temperatures", vec![13], ones(13)),
            ("mtg_tag_head.weight", vec![59, h2], zeros(59 * h2)),
            ("mtg_tag_head.bias", vec![59], zeros(59)),
            ("genre_head.weight", vec![64, h2], zeros(64 * h2)),
            ("genre_head.bias", vec![64], zeros(64)),
            ("instrument_head.weight", vec![32, h2], zeros(32 * h2)),
            ("instrument_head.bias", vec![32], zeros(32)),
            ("embedding_head.weight", vec![emb, h2], zeros(emb * h2)),
            ("embedding_head.bias", vec![emb], ones(emb)),
        ];

        let mut header = Vec::new();
        header.extend_from_slice(b"RNST0001");
        header.extend_from_slice(&1u32.to_le_bytes());
        header.extend_from_slice(&(specs.len() as u32).to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes()); // f32

        let mut payload_start = header.len();
        for (name, shape, _) in &specs {
            payload_start += 2 + name.len() + 1 + shape.len() * 4 + 16;
        }
        let mut payloads = Vec::new();
        for (name, shape, values) in &specs {
            header.extend_from_slice(&(name.len() as u16).to_le_bytes());
            header.extend_from_slice(name.as_bytes());
            header.push(shape.len() as u8);
            for &dim in shape {
                header.extend_from_slice(&(dim as u32).to_le_bytes());
            }
            let offset = (payload_start + payloads.len()) as u64;
            let byte_len = (values.len() * 4) as u64;
            header.extend_from_slice(&offset.to_le_bytes());
            header.extend_from_slice(&byte_len.to_le_bytes());
            for &v in values {
                payloads.extend_from_slice(&v.to_le_bytes());
            }
        }
        header.extend_from_slice(&payloads);
        header
    }

    fn build_synthetic_rnpj0001() -> Vec<u8> {
        let input_dim = 4usize;
        let output_dim = 2usize;
        let specs: Vec<(&str, Vec<usize>, Vec<f32>)> = vec![
            ("input_mean", vec![input_dim], vec![0.0; input_dim]),
            ("input_std", vec![input_dim], vec![1.0; input_dim]),
            (
                "proj.weight",
                vec![output_dim, input_dim],
                vec![0.5; output_dim * input_dim],
            ),
            ("proj.bias", vec![output_dim], vec![0.0; output_dim]),
        ];
        let mut buf = Vec::new();
        buf.extend_from_slice(b"RNPJ0001");
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(specs.len() as u32).to_le_bytes());
        for (name, shape, vals) in specs {
            buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
            buf.extend_from_slice(name.as_bytes());
            buf.push(shape.len() as u8);
            for d in shape {
                buf.extend_from_slice(&(d as u32).to_le_bytes());
            }
            buf.push(0u8); // f32
            buf.extend_from_slice(&((vals.len() * 4) as u32).to_le_bytes());
            for v in vals {
                buf.extend_from_slice(&v.to_le_bytes());
            }
        }
        buf
    }

    fn build_synthetic_safetensors() -> Vec<u8> {
        let make_bytes =
            |vals: &[f32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let w_enc = make_bytes(&[1.0, 0.0, 0.0, 1.0]);
        let b_enc = make_bytes(&[0.0, 0.0]);
        let w_dec = make_bytes(&[1.0, 0.0, 0.0, 1.0]);
        let b_dec = make_bytes(&[0.0, 0.0]);
        let thr = make_bytes(&[0.0]);
        let mut offset = 0usize;
        let mut header_map = serde_json::Map::new();
        for (name, shape, bytes) in [
            ("W_enc", vec![2, 2], &w_enc),
            ("b_enc", vec![2], &b_enc),
            ("W_dec", vec![2, 2], &w_dec),
            ("b_dec", vec![2], &b_dec),
            ("running_threshold", vec![1], &thr),
        ] {
            let end = offset + bytes.len();
            header_map.insert(
                name.to_owned(),
                serde_json::json!({
                    "dtype": "F32",
                    "shape": shape,
                    "data_offsets": [offset, end],
                }),
            );
            offset = end;
        }
        let header_json = serde_json::to_vec(&header_map).expect("header json");
        let mut out = Vec::new();
        out.extend_from_slice(&(header_json.len() as u64).to_le_bytes());
        out.extend_from_slice(&header_json);
        for bytes in [&w_enc, &b_enc, &w_dec, &b_dec, &thr] {
            out.extend_from_slice(bytes);
        }
        out
    }

    #[test]
    fn persists_and_clears_manifest_url() {
        let dir = TempDir::new().expect("tempdir");
        let url = Url::parse("https://assets.example.com/manifest.json").expect("url");
        save_manifest_url(dir.path(), Some(&url)).expect("save url");
        let loaded = AssetRuntimeConfig::from_config_dir(dir.path());
        assert_eq!(loaded.source_mode, AssetManifestSourceMode::Custom);
        assert_eq!(loaded.manifest_url, Some(url));

        save_manifest_settings(dir.path(), AssetManifestSourceMode::DefaultSource, None)
            .expect("save default");
        let default_cfg = AssetRuntimeConfig::from_config_dir(dir.path());
        assert_eq!(
            default_cfg.source_mode,
            AssetManifestSourceMode::DefaultSource
        );
        assert_eq!(default_cfg.manifest_url, Some(default_manifest_url()));

        save_manifest_url(dir.path(), None).expect("clear url");
        let cleared = AssetRuntimeConfig::from_config_dir(dir.path());
        assert_eq!(cleared.source_mode, AssetManifestSourceMode::Disabled);
        assert_eq!(cleared.manifest_url, None);
    }

    #[test]
    fn resolves_env_and_legacy_settings_modes() {
        // Missing env defaults to built-in GitHub Releases catalog.
        let (mode, url) = resolve_env_manifest_source(None);
        assert_eq!(mode, AssetManifestSourceMode::DefaultSource);
        assert_eq!(url, Some(default_manifest_url()));

        // Empty env explicitly disables remote downloads.
        let (mode, url) = resolve_env_manifest_source(Some("  "));
        assert_eq!(mode, AssetManifestSourceMode::Disabled);
        assert_eq!(url, None);

        // Non-empty env selects Custom mode.
        let (mode, url) = resolve_env_manifest_source(Some("https://mirror.example/m.json"));
        assert_eq!(mode, AssetManifestSourceMode::Custom);
        assert_eq!(
            url.as_ref().map(Url::as_str),
            Some("https://mirror.example/m.json")
        );

        // Legacy settings.json without source_mode preserves null=Disabled semantics.
        let p = Path::new("settings.json");
        let (mode, url) = resolve_persisted_manifest_source(br#"{"manifest_url":null}"#, p);
        assert_eq!(mode, AssetManifestSourceMode::Disabled);
        assert_eq!(url, None);

        let (mode, url) = resolve_persisted_manifest_source(
            br#"{"manifest_url":"https://legacy.example/manifest.json"}"#,
            p,
        );
        assert_eq!(mode, AssetManifestSourceMode::Custom);
        assert_eq!(
            url.as_ref().map(Url::as_str),
            Some("https://legacy.example/manifest.json")
        );
    }

    #[tokio::test]
    async fn sae_and_clap_use_independent_slots_and_clap_loads_without_meta_sidecar() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;
        let sae_dir = TempDir::new().expect("sae dir");
        let clap_dir = TempDir::new().expect("clap dir");
        let sae_bytes = build_synthetic_safetensors();
        let clap_bytes = build_synthetic_rnpj0001();
        fs::write(sae_dir.path().join(SAE_FILENAME), &sae_bytes).expect("write sae");
        fs::write(clap_dir.path().join(CLAP_PROJECTOR_FILENAME), &clap_bytes).expect("write clap");

        let sae_asset: InstalledAsset = serde_json::from_value(serde_json::json!({
            "id": ASSET_ID_SEMANTIC_TONE_SAE,
            "version": "1",
            "format_version": 1,
            "format": "file",
            "sha256": sha256_hex(&sae_bytes),
            "size_bytes": sae_bytes.len() as u64,
            "entry_filename": SAE_FILENAME,
            "required_files": [SAE_FILENAME],
            "dir_rel_path": "",
            "external_path": sae_dir.path(),
        }))
        .expect("sae asset");
        let clap_asset: InstalledAsset = serde_json::from_value(serde_json::json!({
            "id": ASSET_ID_SEMANTIC_TONE_CLAP,
            "version": "1",
            "format_version": 1,
            "format": "file",
            "sha256": sha256_hex(&clap_bytes),
            "size_bytes": clap_bytes.len() as u64,
            "entry_filename": CLAP_PROJECTOR_FILENAME,
            "required_files": [CLAP_PROJECTOR_FILENAME],
            "dir_rel_path": "",
            "external_path": clap_dir.path(),
        }))
        .expect("clap asset");

        activate_installed_asset(&sae_asset).expect("activate sae");
        activate_installed_asset(&clap_asset).expect("activate clap without sidecar");
        assert_eq!(external_sae_dir(), Some(sae_dir.path().to_path_buf()));
        assert_eq!(external_clap_dir(), Some(clap_dir.path().to_path_buf()));

        let proj = load_active_clap_projector().expect("clap loads without .meta.json");
        assert_eq!(proj.input_dim(), 4);

        // Removing CLAP must not clear SAE.
        deactivate_asset(ASSET_ID_SEMANTIC_TONE_CLAP);
        assert_eq!(external_clap_dir(), None);
        assert_eq!(external_sae_dir(), Some(sae_dir.path().to_path_buf()));

        // Clean up.
        deactivate_asset(ASSET_ID_SEMANTIC_TONE_SAE);
        assert_eq!(external_sae_dir(), None);
    }

    #[tokio::test]
    async fn end_to_end_download_activate_infer_and_deactivate() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;

        #[derive(Clone)]
        struct ServerState {
            manifest_json: String,
            model_bytes: Vec<u8>,
        }

        let model_bytes = build_synthetic_rnst0001(285);
        let model_sha = sha256_hex(&model_bytes);
        let manifest = AssetManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            generated_at: Some("2027-01-01T00:00:00Z".to_owned()),
            assets: vec![AssetManifestEntry {
                id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                version: "2027.01-test".to_owned(),
                format_version: 1,
                format: AssetFormat::File,
                url: "assets/semantic_tone_285d_fp16.bin".to_owned(),
                sha256: model_sha.clone(),
                size_bytes: model_bytes.len() as u64,
                entry_filename: Some("semantic_tone_285d_fp16.bin".to_owned()),
                required_files: vec!["semantic_tone_285d_fp16.bin".to_owned()],
                policy: DownloadPolicy::OnDemand,
            }],
        };
        let manifest_json = serde_json::to_string(&manifest).expect("manifest json");
        let state = ServerState {
            manifest_json,
            model_bytes,
        };

        let router = Router::new()
            .route(
                "/manifest.json",
                get(|State(s): State<ServerState>| async move {
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        s.manifest_json,
                    )
                }),
            )
            .route(
                "/assets/semantic_tone_285d_fp16.bin",
                get(|State(s): State<ServerState>| async move { s.model_bytes }),
            )
            .with_state(state);

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let dir = TempDir::new().expect("tempdir");
        let manifest_url = Url::parse(&format!("http://{addr}/manifest.json")).expect("url");
        let store = AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf()).with_manifest_url(Some(manifest_url)),
        )
        .expect("store");

        deactivate_asset(ASSET_ID_SEMANTIC_TONE_285D);
        if !is_default_model_available() {
            assert!(active_default_model().is_err());
        }

        let installed = store
            .ensure_asset_with_validator(ASSET_ID_SEMANTIC_TONE_285D, Some(asset_validator()))
            .await
            .expect("download asset");
        activate_installed_asset(&installed).expect("activate asset");

        assert_eq!(
            active_model_source(),
            Some(ModelSource::External(installed.dir_path()))
        );
        let model = active_default_model().expect("active model available after hot-load");
        assert_eq!(model.sha256, model_sha);
        let pred = model
            .predict(&vec![0.0_f32; 285])
            .expect("inference on downloaded model");
        assert_eq!(pred.tones.len(), 6);
        assert_eq!(pred.channel_probs.len(), 13);

        // Wrong format_version must be rejected by validator without replacing the active model.
        assert!(
            validate_staged_asset(
                &installed.dir_path(),
                &AssetManifestEntry {
                    id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                    version: "2".to_owned(),
                    format_version: 99,
                    format: AssetFormat::File,
                    url: "https://example.com/m.bin".to_owned(),
                    sha256: model_sha,
                    size_bytes: installed.size_bytes,
                    entry_filename: Some("semantic_tone_285d_fp16.bin".to_owned()),
                    required_files: vec![],
                    policy: DownloadPolicy::OnDemand,
                }
            )
            .is_err()
        );

        assert!(
            store
                .remove_asset_async(ASSET_ID_SEMANTIC_TONE_285D)
                .await
                .expect("remove")
        );
        deactivate_asset(ASSET_ID_SEMANTIC_TONE_285D);
        assert_ne!(
            active_model_source(),
            Some(ModelSource::External(installed.dir_path()))
        );
        if !is_default_model_available() {
            assert!(active_default_model().is_err());
        }

        server.abort();
    }

    #[tokio::test]
    async fn completed_event_is_emitted_strictly_after_activation_and_probe_avoids_loading() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;
        set_external_dictionary_dir(None);
        assert_eq!(name_reading::loaded_dictionary_source(), None);

        let dir = TempDir::new().expect("tempdir");
        let store =
            AssetStore::new(AssetStoreConfig::new(dir.path().to_path_buf())).expect("store");
        let tracker = AssetProgressTracker::default();
        let snap = build_asset_status_snapshot(&store, &tracker);
        let ipadic = snap
            .assets
            .iter()
            .find(|a| a.id == ASSET_ID_IPADIC)
            .expect("ipadic entry");
        // Cold-start probe must report Embedded without loading the dictionary into memory.
        assert_eq!(ipadic.active_source, AssetActiveSource::Embedded);
        assert_eq!(name_reading::loaded_dictionary_source(), None);

        // Verify Completed arrives strictly AFTER transactional activator finishes.
        let model_bytes = build_synthetic_rnst0001(285);
        let model_sha = sha256_hex(&model_bytes);
        let manifest = AssetManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            generated_at: None,
            assets: vec![AssetManifestEntry {
                id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                version: "2027.02".to_owned(),
                format_version: 1,
                format: AssetFormat::File,
                url: "assets/semantic_tone_285d_fp16.bin".to_owned(),
                sha256: model_sha.clone(),
                size_bytes: model_bytes.len() as u64,
                entry_filename: Some("semantic_tone_285d_fp16.bin".to_owned()),
                required_files: vec!["semantic_tone_285d_fp16.bin".to_owned()],
                policy: DownloadPolicy::OnDemand,
            }],
        };
        let manifest_json = serde_json::to_string(&manifest).expect("manifest json");
        let m_bytes = model_bytes.clone();
        let router = Router::new()
            .route(
                "/manifest.json",
                get(move || async move {
                    ([(header::CONTENT_TYPE, "application/json")], manifest_json)
                }),
            )
            .route(
                "/assets/semantic_tone_285d_fp16.bin",
                get(move || async move { m_bytes }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let store = AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf()).with_manifest_url(Some(
                Url::parse(&format!("http://{addr}/manifest.json")).expect("u"),
            )),
        )
        .expect("store");
        let mut rx = store.subscribe_progress();
        let token = Arc::new(CancellationToken::new());
        let hooks = asset_install_hooks(ASSET_ID_SEMANTIC_TONE_285D, token);
        let installed = store
            .ensure_asset_with_hooks(ASSET_ID_SEMANTIC_TONE_285D, hooks)
            .await
            .expect("install");

        let mut saw_completed_after_activation = false;
        while let Ok(ev) = rx.try_recv() {
            if ev.phase == DownloadPhase::Completed {
                saw_completed_after_activation = semantic_tone::loaded_model_source()
                    == Some(ModelSource::External(installed.dir_path()));
            }
        }
        assert!(
            saw_completed_after_activation,
            "Completed must be emitted only after external model is active"
        );

        // Same-SHA manifest bump with new version must set update_available == true.
        let mut bumped = manifest.clone();
        bumped.assets[0].version = "2027.03".to_owned();
        let status =
            build_asset_status_entry(ASSET_ID_SEMANTIC_TONE_285D, &store, Some(&bumped), &tracker);
        assert!(status.update_available);

        deactivate_asset(ASSET_ID_SEMANTIC_TONE_285D);
        server.abort();
    }

    #[tokio::test]
    async fn sync_clears_stale_slots_and_tracker_ignores_older_task_events() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;

        // 1. sync_installed_assets must detach stale external dirs for missing well-known assets.
        let stale_dir = TempDir::new().expect("stale");
        set_external_sae_dir(Some(stale_dir.path().to_path_buf()));
        set_external_clap_dir(Some(stale_dir.path().to_path_buf()));
        let empty_store_dir = TempDir::new().expect("empty store");
        let empty_store =
            AssetStore::new(AssetStoreConfig::new(empty_store_dir.path().to_path_buf()))
                .expect("store");
        sync_installed_assets(&empty_store);
        assert_eq!(external_sae_dir(), None);
        assert_eq!(external_clap_dir(), None);

        // 2. Stale older task_id Failed/Cancelled must never overwrite newer task_id progress.
        let tracker = AssetProgressTracker::default();
        tracker.record_progress(&DownloadProgress {
            task_id: 2,
            asset_id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
            bytes_downloaded: 100,
            total_bytes: Some(200),
            phase: DownloadPhase::Downloading,
            error: None,
        });
        tracker.record_progress(&DownloadProgress {
            task_id: 1,
            asset_id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
            bytes_downloaded: 0,
            total_bytes: Some(200),
            phase: DownloadPhase::Failed,
            error: Some("stale error".to_owned()),
        });
        let st = tracker.get(ASSET_ID_SEMANTIC_TONE_285D);
        assert_eq!(st.last_task_id, 2);
        assert_eq!(st.state, AssetDownloadState::Downloading);
        assert_eq!(st.last_error, None);

        // 3. Embedded semantic-tone-285d matching DEFAULT_MODEL_SHA256 suppresses redundant Download.
        if semantic_tone::is_default_model_available() {
            let mut matching_manifest = AssetManifest {
                schema_version: MANIFEST_SCHEMA_VERSION,
                generated_at: None,
                assets: vec![AssetManifestEntry {
                    id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                    version: "285d-fp16-v1".to_owned(),
                    format_version: 1,
                    format: AssetFormat::File,
                    url: "https://example.com/semantic_tone_285d_fp16.bin".to_owned(),
                    sha256: semantic_tone::DEFAULT_MODEL_SHA256.to_owned(),
                    size_bytes: 700_000,
                    entry_filename: Some("semantic_tone_285d_fp16.bin".to_owned()),
                    required_files: vec!["semantic_tone_285d_fp16.bin".to_owned()],
                    policy: DownloadPolicy::OnDemand,
                }],
            };
            deactivate_asset(ASSET_ID_SEMANTIC_TONE_285D);
            let idle_tracker = AssetProgressTracker::default();
            let same_entry = build_asset_status_entry_for_mode(
                ASSET_ID_SEMANTIC_TONE_285D,
                &empty_store,
                Some(&matching_manifest),
                &idle_tracker,
                AssetManifestSourceMode::DefaultSource,
            );
            assert!(!same_entry.can_download);

            matching_manifest.assets[0].sha256 = "f".repeat(64);
            let diff_entry = build_asset_status_entry_for_mode(
                ASSET_ID_SEMANTIC_TONE_285D,
                &empty_store,
                Some(&matching_manifest),
                &idle_tracker,
                AssetManifestSourceMode::DefaultSource,
            );
            assert!(diff_entry.can_download);
        }

        // An installed-but-inactive asset offers reactivation only when downloads are enabled,
        // never when source_mode is Disabled (where ensure_asset_with_hooks cannot run).
        let inactive_dir = TempDir::new().expect("inactive dir");
        let fake_blob_dir = inactive_dir.path().join("blobs/ipadic/test-v1");
        fs::create_dir_all(&fake_blob_dir).expect("mkdir blob");
        fs::write(fake_blob_dir.join("metadata.json"), b"{}").expect("write meta");
        fs::write(
            inactive_dir.path().join("index.json"),
            serde_json::json!({
                "schema_version": 1,
                "assets": {
                    "ipadic": {
                        "id": "ipadic",
                        "version": "1",
                        "format_version": 1,
                        "format": "tar_gz",
                        "sha256": "a".repeat(64),
                        "size_bytes": 100,
                        "disk_size_bytes": 100,
                        "required_files": ["metadata.json"],
                        "dir_rel_path": "blobs/ipadic/test-v1"
                    }
                }
            })
            .to_string(),
        )
        .expect("write index");
        let inactive_store =
            AssetStore::new(AssetStoreConfig::new(inactive_dir.path().to_path_buf()))
                .expect("reopen inactive store");
        assert!(inactive_store.installed_asset(ASSET_ID_IPADIC).is_some());
        deactivate_asset(ASSET_ID_IPADIC);
        let fresh_tracker = AssetProgressTracker::default();
        let enabled_inactive = build_asset_status_entry_for_mode(
            ASSET_ID_IPADIC,
            &inactive_store,
            None,
            &fresh_tracker,
            AssetManifestSourceMode::DefaultSource,
        );
        assert!(enabled_inactive.can_download);
        let disabled_inactive = build_asset_status_entry_for_mode(
            ASSET_ID_IPADIC,
            &inactive_store,
            None,
            &fresh_tracker,
            AssetManifestSourceMode::Disabled,
        );
        assert!(!disabled_inactive.can_download);

        // Partial deletion (required file deleted while directory remains) still stays indexed
        // for disk accounting and Remove UI retry, while active_source is never External.
        fs::remove_file(fake_blob_dir.join("metadata.json")).expect("remove required file");
        assert!(inactive_store.installed_asset(ASSET_ID_IPADIC).is_none());
        assert!(inactive_store.indexed_asset(ASSET_ID_IPADIC).is_some());
        assert_eq!(total_external_bytes(&inactive_store), 100);
        let partial_entry = build_asset_status_entry_for_mode(
            ASSET_ID_IPADIC,
            &inactive_store,
            None,
            &fresh_tracker,
            AssetManifestSourceMode::DefaultSource,
        );
        assert!(partial_entry.installed_externally);
        assert_ne!(partial_entry.active_source, AssetActiveSource::External);
        assert_eq!(partial_entry.installed_disk_size_bytes, Some(100));
    }

    #[tokio::test]
    async fn real_ipadic_asset_pack_cold_start_download_and_hot_load() {
        let Ok(raw_dir) = env::var("RUNE_TEST_ASSET_PACK_DIR") else {
            eprintln!("Skipping real asset-pack E2E test: set RUNE_TEST_ASSET_PACK_DIR");
            return;
        };
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;
        let pack_dir = PathBuf::from(raw_dir);
        let manifest_bytes = fs::read(pack_dir.join("manifest.json")).expect("manifest.json");
        let archive_bytes = fs::read(pack_dir.join("ipadic-7.4.3.tar.gz")).expect("ipadic tar.gz");
        let m_c = manifest_bytes.clone();
        let a_c = archive_bytes.clone();
        let router = Router::new()
            .route(
                "/manifest.json",
                get(move || async move { ([(header::CONTENT_TYPE, "application/json")], m_c) }),
            )
            .route(
                "/ipadic-7.4.3.tar.gz",
                get(move || async move { ([(header::CONTENT_TYPE, "application/gzip")], a_c) }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let dir = TempDir::new().expect("tempdir");
        let store = AssetStore::new(
            AssetStoreConfig::new(dir.path().to_path_buf()).with_manifest_url(Some(
                Url::parse(&format!("http://{addr}/manifest.json")).expect("url"),
            )),
        )
        .expect("store");
        assert!(store.cached_manifest().is_none());

        let token = Arc::new(CancellationToken::new());
        let hooks = asset_install_hooks(ASSET_ID_IPADIC, token);
        let installed = store
            .ensure_asset_with_hooks(ASSET_ID_IPADIC, hooks)
            .await
            .expect("cold-start download and activate real IPADIC");
        assert_eq!(installed.size_bytes, archive_bytes.len() as u64);
        let disk_bytes = installed.effective_disk_size_bytes();
        assert!(
            disk_bytes > installed.size_bytes * 4,
            "expected uncompressed disk bytes ({disk_bytes}) >> compressed ({})",
            installed.size_bytes
        );
        assert_eq!(total_external_bytes(&store), disk_bytes);
        assert_eq!(
            active_dictionary_source(),
            Some(DictionarySource::External(installed.dir_path()))
        );
        assert_eq!(
            name_reading::read_name("宇多田ヒカル", &name_reading::Evidence::default()).sort_key,
            "utada hikaru"
        );

        deactivate_asset(ASSET_ID_IPADIC);
        server.abort();
    }
}
