//! Content-addressed atomic asset storage with layout-isolated blobs, pre-commit validation,
//! per-asset staging, full-stage cancellation, manifest generation guards, and target-aware
//! single-flight coalescing.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::archive::{ArchiveLimits, DEFAULT_MAX_ARCHIVE_FILES, extract_tar_gz_safely_with_cancel};
use crate::error::AssetStoreError;
use crate::manifest::{
    AssetFormat, AssetManifest, AssetManifestEntry, DEFAULT_MAX_ASSET_BYTES,
    resolve_and_validate_url, validate_asset_id, validate_relative_path, validate_url,
};
use crate::transport::{
    AssetTransport, DEFAULT_MAX_MANIFEST_BYTES, DownloadPhase, DownloadProgress,
    HttpAssetTransport, HttpTransportConfig, ProgressSink, TransportDestination, TransportOutcome,
};

const INDEX_FILENAME: &str = "index.json";
const STORE_LOCK_FILENAME: &str = ".store.lock";
const INDEX_LOCK_FILENAME: &str = ".index.lock";
const CACHE_DIRNAME: &str = "cache";
const MANIFEST_CACHE_FILENAME: &str = "manifest.json";
const BLOBS_DIRNAME: &str = "blobs";
const STAGING_DIRNAME: &str = "staging";
const PROGRESS_CHANNEL_CAPACITY: usize = 256;
const HASH_BUF_SIZE: usize = 64 * 1024;

static EXTRACT_NONCE: AtomicU64 = AtomicU64::new(1);

fn next_task_id() -> u64 {
    EXTRACT_NONCE.fetch_add(1, Ordering::Relaxed)
}

const STATE_RUNNING: u8 = 0;
const STATE_COMMITTING: u8 = 1;
const STATE_CANCELLED: u8 = 2;

/// Pre-commit validator invoked on the staged candidate directory before publishing, activating,
/// committing `index.json`, or recycling any previous version.
pub type AssetValidator =
    Arc<dyn Fn(&Path, &AssetManifestEntry) -> Result<(), String> + Send + Sync>;

/// In-transaction activation callback invoked after publishing the unique candidate directory
/// and before persisting `index.json`, recycling old directories, or emitting `Completed`.
pub type AssetActivator = Arc<dyn Fn(&InstalledAsset) -> Result<(), String> + Send + Sync>;

/// Rollback callback invoked if `activator` or `save_index` fails during commit. Receives the
/// previously installed asset (if any) so callers restore it rather than clearing to `None`.
pub type AssetRollback = Arc<dyn Fn(Option<&InstalledAsset>) + Send + Sync>;

/// Deactivation callback invoked while holding the per-asset lock during removal so runtime
/// deactivation is serialized with concurrent installs and releases file handles before cleanup.
pub type AssetDeactivator = Arc<dyn Fn() + Send + Sync>;

/// Optional transactional hooks passed to [`AssetStore::ensure_asset_with_hooks`] and
/// [`AssetStore::ensure_entry_with_hooks`].
#[derive(Clone, Default)]
pub struct InstallHooks {
    pub validator: Option<AssetValidator>,
    pub activator: Option<AssetActivator>,
    pub rollback: Option<AssetRollback>,
}

/// Configuration for [`AssetStore`].
#[derive(Debug, Clone)]
pub struct AssetStoreConfig {
    /// Root directory containing `index.json`, `cache/`, `blobs/`, and `staging/`.
    pub root_dir: PathBuf,
    /// Optional remote manifest URL; when `None`, the store stays completely offline.
    pub manifest_url: Option<Url>,
    /// Allow plain `http://` URLs for non-loopback hosts. Defaults to `false`.
    pub allow_insecure_http: bool,
    /// Maximum allowed byte size for any single downloaded asset.
    pub max_asset_bytes: u64,
    /// Maximum allowed byte size for a fetched manifest JSON document.
    pub max_manifest_bytes: usize,
    /// Maximum entry count (files and directories) accepted inside a `tar.gz` archive.
    pub max_archive_files: usize,
    /// Optional explicit override for maximum uncompressed bytes extracted from a `tar.gz`.
    pub max_extracted_bytes_override: Option<u64>,
}

impl AssetStoreConfig {
    /// Build a default offline configuration rooted at `root_dir`.
    pub fn new(root_dir: PathBuf) -> Self {
        Self {
            root_dir,
            manifest_url: None,
            allow_insecure_http: false,
            max_asset_bytes: DEFAULT_MAX_ASSET_BYTES,
            max_manifest_bytes: DEFAULT_MAX_MANIFEST_BYTES,
            max_archive_files: DEFAULT_MAX_ARCHIVE_FILES,
            max_extracted_bytes_override: None,
        }
    }

    /// Set the remote manifest URL.
    pub fn with_manifest_url(mut self, manifest_url: Option<Url>) -> Self {
        self.manifest_url = manifest_url;
        self
    }

    /// Toggle whether non-loopback plain `http://` URLs are permitted.
    pub fn with_allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }

    /// Override the maximum uncompressed bytes accepted during `tar.gz` extraction.
    pub fn with_max_extracted_bytes(mut self, max_bytes: u64) -> Self {
        self.max_extracted_bytes_override = Some(max_bytes);
        self
    }

    /// Override the maximum entry count accepted during `tar.gz` extraction.
    pub fn with_max_archive_files(mut self, max_files: usize) -> Self {
        self.max_archive_files = max_files;
        self
    }
}

/// Metadata describing an asset currently installed on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledAsset {
    pub id: String,
    pub version: String,
    pub format_version: u32,
    pub format: AssetFormat,
    pub sha256: String,
    pub size_bytes: u64,
    /// Total uncompressed bytes occupied by the installed asset files on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_filename: Option<String>,
    #[serde(default)]
    pub required_files: Vec<String>,
    /// Relative directory under the store root (`blobs/<id>/<sha256>-<layout_hash>`), empty for
    /// external paths.
    pub dir_rel_path: String,
    /// Absolute path managed by an external transport backend (for example Apple Background Assets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_path: Option<PathBuf>,
    #[serde(skip)]
    store_root: PathBuf,
}

impl InstalledAsset {
    /// Total on-disk byte size for this installed asset, falling back to `size_bytes` for legacy
    /// `index.json` entries written before `disk_size_bytes` was recorded.
    pub fn effective_disk_size_bytes(&self) -> u64 {
        self.disk_size_bytes.unwrap_or(self.size_bytes)
    }

    /// Absolute path to the materialized asset directory.
    pub fn dir_path(&self) -> PathBuf {
        if let Some(ext) = &self.external_path {
            ext.clone()
        } else {
            self.store_root.join(&self.dir_rel_path)
        }
    }

    /// Absolute path to the primary entry file, if declared.
    pub fn entry_path(&self) -> Option<PathBuf> {
        self.entry_filename
            .as_deref()
            .map(|rel| self.dir_path().join(rel))
    }

    fn with_root(mut self, root: &Path) -> Self {
        self.store_root = root.to_path_buf();
        self
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreIndex {
    assets: HashMap<String, InstalledAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedManifest {
    source_url: String,
    manifest: AssetManifest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PartMeta {
    sha256: String,
    size_bytes: u64,
    url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TargetKey {
    version: String,
    sha256: String,
    size_bytes: u64,
    format: AssetFormat,
    format_version: u32,
    entry_filename: Option<String>,
    required_files: Vec<String>,
}

impl TargetKey {
    fn from_entry(entry: &AssetManifestEntry) -> Self {
        let mut required_files = entry.required_files.clone();
        required_files.sort();
        Self {
            version: entry.version.clone(),
            sha256: entry.sha256.clone(),
            size_bytes: entry.size_bytes,
            format: entry.format,
            format_version: entry.format_version,
            entry_filename: entry.entry_filename.clone(),
            required_files,
        }
    }
}

struct ManifestState {
    url: Option<Url>,
    generation: u64,
}

type InFlightResult = Result<InstalledAsset, AssetStoreError>;

struct InFlightTask {
    task_id: u64,
    target: TargetKey,
    previous_target: Option<TargetKey>,
    manifest_gen: Option<u64>,
    may_refresh_target: bool,
    cancel: CancellationToken,
    state: Arc<AtomicU8>,
    done_rx: watch::Receiver<Option<InFlightResult>>,
}

struct InFlightCleanupGuard {
    in_flight: Arc<Mutex<HashMap<String, InFlightTask>>>,
    asset_id: String,
    task_id: u64,
    progress_tx: broadcast::Sender<DownloadProgress>,
    terminal_emitted: Arc<AtomicBool>,
    done_tx: watch::Sender<Option<InFlightResult>>,
    finished: bool,
}

impl InFlightCleanupGuard {
    fn complete(mut self, result: InFlightResult) {
        self.finished = true;
        {
            let mut map = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if map
                .get(&self.asset_id)
                .is_some_and(|t| t.task_id == self.task_id)
            {
                map.remove(&self.asset_id);
            }
        }
        let _ = self.done_tx.send(Some(result));
    }
}

impl Drop for InFlightCleanupGuard {
    fn drop(&mut self) {
        if !self.finished {
            if !self.terminal_emitted.swap(true, Ordering::AcqRel) {
                let _ = self.progress_tx.send(DownloadProgress {
                    task_id: self.task_id,
                    asset_id: self.asset_id.clone(),
                    bytes_downloaded: 0,
                    total_bytes: None,
                    phase: DownloadPhase::Cancelled,
                    error: None,
                });
            }
            {
                let mut map = self
                    .in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if map
                    .get(&self.asset_id)
                    .is_some_and(|t| t.task_id == self.task_id)
                {
                    map.remove(&self.asset_id);
                }
            }
            let _ = self.done_tx.send(Some(Err(AssetStoreError::Cancelled {
                id: self.asset_id.clone(),
            })));
        }
    }
}

#[derive(Clone)]
enum PendingRefreshOutcome {
    /// Already installed and up-to-date when the lead handed off.
    Installed(Box<InstalledAsset>),
    /// Lead registered or joined this exact in-flight task; concurrent waiters share its outcome
    /// directly and never respawn a second transfer if the lead's task is cancelled.
    Joined(watch::Receiver<Option<InFlightResult>>),
}

type PendingRefreshResult = Result<PendingRefreshOutcome, AssetStoreError>;

struct PendingRefresh {
    task_id: u64,
    cancel: CancellationToken,
    done_rx: watch::Receiver<Option<PendingRefreshResult>>,
}

struct PendingRefreshGuard {
    pending_refreshes: Arc<Mutex<HashMap<String, Arc<PendingRefresh>>>>,
    asset_id: String,
    task_id: u64,
    done_tx: watch::Sender<Option<PendingRefreshResult>>,
    finished: bool,
}

impl PendingRefreshGuard {
    fn complete(mut self, result: PendingRefreshResult) {
        self.finished = true;
        {
            let mut map = self
                .pending_refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if map
                .get(&self.asset_id)
                .is_some_and(|p| p.task_id == self.task_id)
            {
                map.remove(&self.asset_id);
            }
        }
        let _ = self.done_tx.send(Some(result));
    }
}

impl Drop for PendingRefreshGuard {
    fn drop(&mut self) {
        if !self.finished {
            {
                let mut map = self
                    .pending_refreshes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if map
                    .get(&self.asset_id)
                    .is_some_and(|p| p.task_id == self.task_id)
                {
                    map.remove(&self.asset_id);
                }
            }
            let _ = self.done_tx.send(Some(Err(AssetStoreError::Cancelled {
                id: self.asset_id.clone(),
            })));
        }
    }
}

enum RefreshAction {
    Join(watch::Receiver<Option<PendingRefreshResult>>),
    Lead(PendingRefreshGuard, CancellationToken),
}

struct RefreshHandoff {
    cancel: CancellationToken,
    pending_guard: PendingRefreshGuard,
}

struct StaleCacheRetry {
    manifest_state: Arc<RwLock<ManifestState>>,
    in_flight: Arc<Mutex<HashMap<String, InFlightTask>>>,
    manifest_cache_path: PathBuf,
    expected_gen: u64,
    base_url: Url,
    shutdown_token: CancellationToken,
}

/// Content-addressed lazy asset store with target-aware single-flight deduplication and progress
/// broadcasting.
pub struct AssetStore {
    config: AssetStoreConfig,
    manifest_state: Arc<RwLock<ManifestState>>,
    transport: Arc<dyn AssetTransport>,
    index: Arc<Mutex<StoreIndex>>,
    in_flight: Arc<Mutex<HashMap<String, InFlightTask>>>,
    pending_refreshes: Arc<Mutex<HashMap<String, Arc<PendingRefresh>>>>,
    asset_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    progress_tx: broadcast::Sender<DownloadProgress>,
    shutdown: AtomicBool,
    shutdown_token: CancellationToken,
    lifecycle_gate: tokio::sync::RwLock<bool>,
}

impl AssetStore {
    /// Create an [`AssetStore`] backed by [`HttpAssetTransport`].
    pub fn new(config: AssetStoreConfig) -> Result<Self, AssetStoreError> {
        let transport = HttpAssetTransport::new(HttpTransportConfig {
            allow_insecure_http: config.allow_insecure_http,
            max_manifest_bytes: config.max_manifest_bytes,
            max_asset_bytes: config.max_asset_bytes,
            ..HttpTransportConfig::default()
        })?;
        Self::with_transport(config, Arc::new(transport))
    }

    /// Create an [`AssetStore`] using a custom [`AssetTransport`] implementation.
    pub fn with_transport(
        config: AssetStoreConfig,
        transport: Arc<dyn AssetTransport>,
    ) -> Result<Self, AssetStoreError> {
        fs::create_dir_all(&config.root_dir)?;
        let exclusive_lock = try_acquire_store_exclusive_lock(&config.root_dir);
        let loaded = load_index(&config.root_dir)?;
        if exclusive_lock.is_some() && loaded.can_sweep_orphans {
            sweep_orphaned_blob_dirs(&config.root_dir, &loaded.index);
        }
        drop(exclusive_lock);
        let (progress_tx, _) = broadcast::channel(PROGRESS_CHANNEL_CAPACITY);
        let manifest_state = Arc::new(RwLock::new(ManifestState {
            url: config.manifest_url.clone(),
            generation: 0,
        }));
        Ok(Self {
            config,
            manifest_state,
            transport,
            index: Arc::new(Mutex::new(loaded.index)),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            pending_refreshes: Arc::new(Mutex::new(HashMap::new())),
            asset_locks: Arc::new(Mutex::new(HashMap::new())),
            progress_tx,
            shutdown: AtomicBool::new(false),
            shutdown_token: CancellationToken::new(),
            lifecycle_gate: tokio::sync::RwLock::new(true),
        })
    }

    /// Return the root directory used by this store.
    pub fn root_dir(&self) -> &Path {
        &self.config.root_dir
    }

    /// Return the currently configured manifest URL, if any.
    pub fn manifest_url(&self) -> Option<Url> {
        self.manifest_state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .url
            .clone()
    }

    /// Update the active remote manifest URL at runtime after validating it against the security
    /// policy. Increments the manifest generation and clears any stale cache when changed.
    pub fn set_manifest_url(&self, url: Option<Url>) -> Result<(), AssetStoreError> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(AssetStoreError::Cancelled {
                id: "manifest".to_owned(),
            });
        }
        if let Some(ref parsed) = url {
            validate_url(parsed, self.config.allow_insecure_http)?;
        }
        let mut guard = self
            .manifest_state
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.url != url {
            guard.url = url;
            guard.generation = guard.generation.wrapping_add(1);
            let cache_path = self.manifest_cache_path();
            if cache_path.exists() {
                let _ = fs::remove_file(&cache_path);
            }
        }
        Ok(())
    }

    /// Subscribe to progress events emitted for all asset operations on this store.
    pub fn subscribe_progress(&self) -> broadcast::Receiver<DownloadProgress> {
        self.progress_tx.subscribe()
    }

    /// Fetch the configured remote manifest, validate it, and atomically cache it only if the
    /// manifest URL has not changed while the request was in flight.
    pub async fn refresh_manifest(&self) -> Result<AssetManifest, AssetStoreError> {
        self.refresh_manifest_with_url()
            .await
            .map(|(manifest, _)| manifest)
    }

    /// Fetch the configured remote manifest and return both the validated manifest and the exact
    /// source [`Url`] it was fetched from so callers resolve relative asset URLs consistently.
    pub async fn refresh_manifest_with_url(&self) -> Result<(AssetManifest, Url), AssetStoreError> {
        self.refresh_manifest_with_url_and_gen(None, None)
            .await
            .map(|(manifest, url, _)| (manifest, url))
    }

    fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Acquire) || self.shutdown_token.is_cancelled()
    }

    async fn refresh_manifest_with_url_and_gen(
        &self,
        cancel: Option<&CancellationToken>,
        expected_gen: Option<u64>,
    ) -> Result<(AssetManifest, Url, u64), AssetStoreError> {
        let life = self.lifecycle_gate.read().await;
        if !*life || self.is_shutting_down() {
            return Err(AssetStoreError::Cancelled {
                id: "manifest".to_owned(),
            });
        }
        fetch_and_cache_manifest(
            &self.config,
            self.transport.as_ref(),
            &self.manifest_state,
            &self.manifest_cache_path(),
            &self.shutdown_token,
            cancel,
            expected_gen,
            None,
        )
        .await
    }

    /// Return the most recently cached manifest together with its matching source URL and
    /// manifest generation under a single read lock. Returns `None` in offline mode.
    pub fn cached_manifest_with_url(&self) -> Option<(AssetManifest, Url, u64)> {
        let guard = self
            .manifest_state
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let current_url = guard.url.clone()?;
        let gen_id = guard.generation;
        let bytes = fs::read(self.manifest_cache_path()).ok()?;
        let mut cached: CachedManifest = serde_json::from_slice(&bytes).ok()?;
        if cached.source_url != current_url.as_str() {
            return None;
        }
        cached
            .manifest
            .validate(
                Some(&current_url),
                self.config.max_asset_bytes,
                self.config.allow_insecure_http,
            )
            .ok()?;
        Some((cached.manifest, current_url, gen_id))
    }

    /// Return the most recently cached manifest from disk only if it matches the currently
    /// configured manifest URL. Returns `None` in offline mode.
    pub fn cached_manifest(&self) -> Option<AssetManifest> {
        self.cached_manifest_with_url().map(|(m, _, _)| m)
    }

    /// Return the installed asset for `id` if it is indexed and its files remain valid on disk.
    pub fn installed_asset(&self, id: &str) -> Option<InstalledAsset> {
        if validate_asset_id(id).is_err() {
            return None;
        }
        let candidate = {
            let index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
            index
                .assets
                .get(id)
                .cloned()?
                .with_root(&self.config.root_dir)
        };
        if verify_materialized_asset(&candidate).is_ok() {
            Some(candidate)
        } else {
            None
        }
    }

    /// Return the indexed asset record for `id` as long as its directory still exists on disk,
    /// even if a partial deletion left some required files missing.
    pub fn indexed_asset(&self, id: &str) -> Option<InstalledAsset> {
        if validate_asset_id(id).is_err() {
            return None;
        }
        let candidate = {
            let index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
            index
                .assets
                .get(id)
                .cloned()?
                .with_root(&self.config.root_dir)
        };
        if candidate.dir_path().exists() {
            Some(candidate)
        } else {
            None
        }
    }

    /// List all indexed assets whose directories still exist on disk, including partially deleted
    /// copies retained for retryable cleanup and disk accounting.
    pub fn list_indexed(&self) -> Vec<InstalledAsset> {
        let mut out = Vec::new();
        let snapshot: Vec<InstalledAsset> = {
            let index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
            index
                .assets
                .values()
                .cloned()
                .map(|a| a.with_root(&self.config.root_dir))
                .collect()
        };
        for asset in snapshot {
            if asset.dir_path().exists() {
                out.push(asset);
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// List all currently installed assets whose files remain valid on disk.
    pub fn list_installed(&self) -> Vec<InstalledAsset> {
        let mut out = Vec::new();
        let snapshot: Vec<InstalledAsset> = {
            let index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
            index
                .assets
                .values()
                .cloned()
                .map(|a| a.with_root(&self.config.root_dir))
                .collect()
        };
        for asset in snapshot {
            if verify_materialized_asset(&asset).is_ok() {
                out.push(asset);
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Return `true` when `installed` matches every semantic and layout field of `entry`.
    ///
    /// Shared single source of truth used by both install cache hits and UI `update_available`.
    pub fn matches_manifest_entry(installed: &InstalledAsset, entry: &AssetManifestEntry) -> bool {
        let mut inst_req = installed.required_files.clone();
        inst_req.sort();
        let mut ent_req = entry.required_files.clone();
        ent_req.sort();
        installed.id == entry.id
            && installed.version == entry.version
            && installed.format_version == entry.format_version
            && installed.format == entry.format
            && installed.sha256 == entry.sha256
            && installed.size_bytes == entry.size_bytes
            && installed.entry_filename == entry.entry_filename
            && inst_req == ent_req
    }

    /// Ensure asset `id` is installed and matches the active manifest.
    pub async fn ensure_asset(&self, id: &str) -> Result<InstalledAsset, AssetStoreError> {
        self.ensure_asset_with_hooks(id, InstallHooks::default())
            .await
    }

    /// Ensure asset `id` is installed, validating the staged candidate directory with `validator`
    /// before committing `index.json` or recycling any previous version.
    pub async fn ensure_asset_with_validator(
        &self,
        id: &str,
        validator: Option<AssetValidator>,
    ) -> Result<InstalledAsset, AssetStoreError> {
        self.ensure_asset_with_hooks(
            id,
            InstallHooks {
                validator,
                ..InstallHooks::default()
            },
        )
        .await
    }

    /// Ensure asset `id` is installed using transactional `validator`, `activator`, and `rollback`
    /// hooks.
    pub async fn ensure_asset_with_hooks(
        &self,
        id: &str,
        hooks: InstallHooks,
    ) -> Result<InstalledAsset, AssetStoreError> {
        validate_asset_id(id)?;
        let life = self.lifecycle_gate.read().await;
        if !*life || self.is_shutting_down() {
            return Err(AssetStoreError::Cancelled { id: id.to_owned() });
        }
        drop(life);

        if let Some((manifest, base_url, cached_gen)) = self.cached_manifest_with_url()
            && let Some(entry) = manifest.find(id).cloned()
        {
            let stale_retry = StaleCacheRetry {
                manifest_state: Arc::clone(&self.manifest_state),
                in_flight: Arc::clone(&self.in_flight),
                manifest_cache_path: self.manifest_cache_path(),
                expected_gen: cached_gen,
                base_url: base_url.clone(),
                shutdown_token: self.shutdown_token.clone(),
            };
            return self
                .ensure_entry_with_hooks_internal(
                    &entry,
                    Some(&base_url),
                    hooks,
                    Some(cached_gen),
                    Some(stale_retry),
                    None,
                )
                .await;
        }

        if self.manifest_url().is_none() {
            return Err(AssetStoreError::ManifestNotConfigured);
        }

        // Single-flight cold-start manifest refresh per asset_id with zero-gap handoff into
        // `in_flight`.
        if self.is_shutting_down() {
            return Err(AssetStoreError::Cancelled { id: id.to_owned() });
        }
        let action = {
            let mut pending = self
                .pending_refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self.is_shutting_down() {
                return Err(AssetStoreError::Cancelled { id: id.to_owned() });
            }
            if let Some(existing) = pending.get(id) {
                RefreshAction::Join(existing.done_rx.clone())
            } else {
                let task_id = next_task_id();
                let cancel = CancellationToken::new();
                let (done_tx, done_rx) = watch::channel(None);
                let entry = Arc::new(PendingRefresh {
                    task_id,
                    cancel: cancel.clone(),
                    done_rx,
                });
                pending.insert(id.to_owned(), entry);
                RefreshAction::Lead(
                    PendingRefreshGuard {
                        pending_refreshes: Arc::clone(&self.pending_refreshes),
                        asset_id: id.to_owned(),
                        task_id,
                        done_tx,
                        finished: false,
                    },
                    cancel,
                )
            }
        };

        match action {
            RefreshAction::Join(mut done_rx) => {
                let outcome = loop {
                    if let Some(val) = done_rx.borrow().as_ref() {
                        break match val {
                            Ok(outcome) => Ok(outcome.clone()),
                            Err(err) => Err(err.clone_error()),
                        };
                    }
                    if done_rx.changed().await.is_err() {
                        break Err(AssetStoreError::Cancelled { id: id.to_owned() });
                    }
                };
                match outcome {
                    Ok(PendingRefreshOutcome::Installed(asset)) => Ok(*asset),
                    Ok(PendingRefreshOutcome::Joined(mut task_rx)) => {
                        wait_for_task(id, &mut task_rx).await
                    }
                    Err(err) => Err(err),
                }
            }
            RefreshAction::Lead(refresh_guard, cancel_token) => {
                let refresh_task_id = refresh_guard.task_id;
                let has_active_task = self
                    .in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains_key(id);
                if !has_active_task {
                    let _ = self.progress_tx.send(DownloadProgress {
                        task_id: refresh_task_id,
                        asset_id: id.to_owned(),
                        bytes_downloaded: 0,
                        total_bytes: None,
                        phase: DownloadPhase::Connecting,
                        error: None,
                    });
                }
                let refresh_res = self
                    .refresh_manifest_with_url_and_gen(Some(&cancel_token), None)
                    .await;
                let (manifest, fetched_url, fetched_gen) = match refresh_res {
                    Ok(triple) => triple,
                    Err(err) => {
                        let still_active = self
                            .in_flight
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .contains_key(id);
                        if !still_active {
                            let phase = if matches!(err, AssetStoreError::Cancelled { .. }) {
                                DownloadPhase::Cancelled
                            } else {
                                DownloadPhase::Failed
                            };
                            let error = if phase == DownloadPhase::Failed {
                                Some(err.to_string())
                            } else {
                                None
                            };
                            let _ = self.progress_tx.send(DownloadProgress {
                                task_id: refresh_task_id,
                                asset_id: id.to_owned(),
                                bytes_downloaded: 0,
                                total_bytes: None,
                                phase,
                                error,
                            });
                        }
                        let cloned = err.clone_error();
                        refresh_guard.complete(Err(err));
                        return Err(cloned);
                    }
                };
                let Some(entry) = manifest.find(id).cloned() else {
                    let err = AssetStoreError::AssetNotFound { id: id.to_owned() };
                    let still_active = self
                        .in_flight
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .contains_key(id);
                    if !still_active {
                        let _ = self.progress_tx.send(DownloadProgress {
                            task_id: refresh_task_id,
                            asset_id: id.to_owned(),
                            bytes_downloaded: 0,
                            total_bytes: None,
                            phase: DownloadPhase::Failed,
                            error: Some(err.to_string()),
                        });
                    }
                    let cloned = err.clone_error();
                    refresh_guard.complete(Err(err));
                    return Err(cloned);
                };
                let handoff = RefreshHandoff {
                    cancel: cancel_token,
                    pending_guard: refresh_guard,
                };
                self.ensure_entry_with_hooks_internal(
                    &entry,
                    Some(&fetched_url),
                    hooks,
                    Some(fetched_gen),
                    None,
                    Some(handoff),
                )
                .await
            }
        }
    }

    /// Ensure the given manifest entry is downloaded, verified, and atomically committed.
    pub async fn ensure_entry(
        &self,
        entry: &AssetManifestEntry,
        base_url: Option<&Url>,
    ) -> Result<InstalledAsset, AssetStoreError> {
        self.ensure_entry_with_hooks(entry, base_url, InstallHooks::default())
            .await
    }

    /// Ensure the given manifest entry is downloaded, verified, validated on its staging
    /// directory via `validator`, and atomically committed.
    pub async fn ensure_entry_with_validator(
        &self,
        entry: &AssetManifestEntry,
        base_url: Option<&Url>,
        validator: Option<AssetValidator>,
    ) -> Result<InstalledAsset, AssetStoreError> {
        self.ensure_entry_with_hooks(
            entry,
            base_url,
            InstallHooks {
                validator,
                ..InstallHooks::default()
            },
        )
        .await
    }

    /// Ensure the given manifest entry is downloaded, verified, validated, transactionally
    /// activated, and atomically committed.
    ///
    /// Concurrent callers targeting the exact same `(version, sha256, format, format_version,
    /// layout)` coalesce onto a single running transfer. When an existing task for `asset_id` is
    /// cancelled or targets a different key, the caller waits until the old task finishes cleanup
    /// and removes itself from `in_flight` before re-checking installation state and spawning a
    /// fresh task.
    pub async fn ensure_entry_with_hooks(
        &self,
        entry: &AssetManifestEntry,
        base_url: Option<&Url>,
        hooks: InstallHooks,
    ) -> Result<InstalledAsset, AssetStoreError> {
        self.ensure_entry_with_hooks_internal(entry, base_url, hooks, None, None, None)
            .await
    }

    async fn ensure_entry_with_hooks_internal(
        &self,
        entry: &AssetManifestEntry,
        base_url: Option<&Url>,
        hooks: InstallHooks,
        expected_manifest_gen: Option<u64>,
        mut stale_retry: Option<StaleCacheRetry>,
        mut handoff: Option<RefreshHandoff>,
    ) -> Result<InstalledAsset, AssetStoreError> {
        let mut entry = entry.clone();
        let resolved_url = match entry.validate(
            base_url,
            self.config.max_asset_bytes,
            self.config.allow_insecure_http,
        ) {
            Ok(url) => url,
            Err(err) => {
                if let Some(h) = handoff.take() {
                    let _ = self.progress_tx.send(DownloadProgress {
                        task_id: h.pending_guard.task_id,
                        asset_id: entry.id.clone(),
                        bytes_downloaded: 0,
                        total_bytes: None,
                        phase: DownloadPhase::Failed,
                        error: Some(err.to_string()),
                    });
                    let cloned = err.clone_error();
                    h.pending_guard.complete(Err(err));
                    return Err(cloned);
                }
                return Err(err);
            }
        };
        let target_key = TargetKey::from_entry(&entry);
        let asset_id = entry.id.clone();

        let life = self.lifecycle_gate.read().await;
        if !*life || self.is_shutting_down() {
            let err = AssetStoreError::Cancelled {
                id: asset_id.clone(),
            };
            if let Some(h) = handoff.take() {
                let _ = self.progress_tx.send(DownloadProgress {
                    task_id: h.pending_guard.task_id,
                    asset_id,
                    bytes_downloaded: 0,
                    total_bytes: None,
                    phase: DownloadPhase::Cancelled,
                    error: None,
                });
                h.pending_guard.complete(Err(err.clone_error()));
            }
            return Err(err);
        }

        loop {
            let gen_stale = expected_manifest_gen.is_some_and(|expected| {
                self.manifest_state
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .generation
                    != expected
            });
            if self.is_shutting_down()
                || gen_stale
                || handoff.as_ref().is_some_and(|h| h.cancel.is_cancelled())
            {
                let err = AssetStoreError::Cancelled {
                    id: asset_id.clone(),
                };
                if let Some(h) = handoff.take() {
                    let _ = self.progress_tx.send(DownloadProgress {
                        task_id: h.pending_guard.task_id,
                        asset_id,
                        bytes_downloaded: 0,
                        total_bytes: None,
                        phase: DownloadPhase::Cancelled,
                        error: None,
                    });
                    h.pending_guard.complete(Err(err.clone_error()));
                }
                return Err(err);
            }

            if self.installed_matching_entry(&entry).is_some() {
                let asset_lock = self.asset_lock(&asset_id);
                match verify_and_activate_installed_match(
                    &self.config.root_dir,
                    &self.index,
                    &asset_lock,
                    &entry,
                    &hooks,
                )
                .await
                {
                    Ok(Some(installed)) => {
                        if let Some(h) = handoff.take() {
                            let _ = self.progress_tx.send(DownloadProgress {
                                task_id: h.pending_guard.task_id,
                                asset_id: asset_id.clone(),
                                bytes_downloaded: installed.size_bytes,
                                total_bytes: Some(installed.size_bytes),
                                phase: DownloadPhase::Completed,
                                error: None,
                            });
                            h.pending_guard
                                .complete(Ok(PendingRefreshOutcome::Installed(Box::new(
                                    installed.clone(),
                                ))));
                        }
                        return Ok(installed);
                    }
                    Ok(None) => {
                        // Damaged or removed on disk; fall through to download a fresh copy.
                    }
                    Err(err) => {
                        if let Some(h) = handoff.take() {
                            let _ = self.progress_tx.send(DownloadProgress {
                                task_id: h.pending_guard.task_id,
                                asset_id,
                                bytes_downloaded: 0,
                                total_bytes: None,
                                phase: DownloadPhase::Failed,
                                error: Some(err.to_string()),
                            });
                            let cloned = err.clone_error();
                            h.pending_guard.complete(Err(err));
                            return Err(cloned);
                        }
                        return Err(err);
                    }
                }
            }

            let action = {
                // Lock order across the store is strictly `in_flight` -> `manifest_state` so
                // checking manifest generation and registering the task are atomic with respect
                // to concurrent `set_manifest_url` calls.
                let mut in_flight = self
                    .in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let manifest_guard = self
                    .manifest_state
                    .read()
                    .unwrap_or_else(PoisonError::into_inner);
                let gen_stale = expected_manifest_gen
                    .is_some_and(|expected| manifest_guard.generation != expected);
                if self.is_shutting_down()
                    || gen_stale
                    || handoff.as_ref().is_some_and(|h| h.cancel.is_cancelled())
                {
                    drop(manifest_guard);
                    drop(in_flight);
                    let err = AssetStoreError::Cancelled {
                        id: asset_id.clone(),
                    };
                    if let Some(h) = handoff.take() {
                        let _ = self.progress_tx.send(DownloadProgress {
                            task_id: h.pending_guard.task_id,
                            asset_id,
                            bytes_downloaded: 0,
                            total_bytes: None,
                            phase: DownloadPhase::Cancelled,
                            error: None,
                        });
                        h.pending_guard.complete(Err(err.clone_error()));
                    }
                    return Err(err);
                }

                if let Some(existing) = in_flight.get(&asset_id) {
                    let matches_active_target = existing.target == target_key
                        && (!existing.may_refresh_target || stale_retry.is_some());
                    let matches_superseded_stale_target = stale_retry.is_some()
                        && expected_manifest_gen.is_some()
                        && existing.manifest_gen == expected_manifest_gen
                        && existing.previous_target.as_ref() == Some(&target_key);
                    let can_coalesce = existing.state.load(Ordering::Acquire) != STATE_CANCELLED
                        && (matches_active_target || matches_superseded_stale_target);
                    if !can_coalesce {
                        TaskAction::WaitDifferent(existing.done_rx.clone())
                    } else {
                        let join_rx = existing.done_rx.clone();
                        if let Some(h) = handoff.take() {
                            h.pending_guard
                                .complete(Ok(PendingRefreshOutcome::Joined(join_rx.clone())));
                        }
                        TaskAction::Join(join_rx)
                    }
                } else if let Some(installed) = self.installed_matching_entry(&entry) {
                    if hooks.validator.is_none() && hooks.activator.is_none() {
                        if let Some(h) = handoff.take() {
                            let _ = self.progress_tx.send(DownloadProgress {
                                task_id: h.pending_guard.task_id,
                                asset_id: asset_id.clone(),
                                bytes_downloaded: installed.size_bytes,
                                total_bytes: Some(installed.size_bytes),
                                phase: DownloadPhase::Completed,
                                error: None,
                            });
                            h.pending_guard
                                .complete(Ok(PendingRefreshOutcome::Installed(Box::new(
                                    installed.clone(),
                                ))));
                        }
                        return Ok(installed);
                    }
                    TaskAction::VerifyInstalled
                } else {
                    let taken_handoff = handoff.take();
                    let taken_retry = stale_retry.take();
                    let (task_id, cancel) = if let Some(ref h) = taken_handoff {
                        (h.pending_guard.task_id, h.cancel.clone())
                    } else {
                        (next_task_id(), CancellationToken::new())
                    };
                    let state = Arc::new(AtomicU8::new(STATE_RUNNING));
                    let (done_tx, done_rx) = watch::channel(None);
                    let task = InFlightTask {
                        task_id,
                        target: target_key.clone(),
                        previous_target: None,
                        manifest_gen: expected_manifest_gen,
                        may_refresh_target: taken_retry.is_some(),
                        cancel: cancel.clone(),
                        state: Arc::clone(&state),
                        done_rx: done_rx.clone(),
                    };
                    in_flight.insert(asset_id.clone(), task);
                    if let Some(h) = taken_handoff {
                        // Release `pending_refreshes` strictly AFTER `in_flight` owns the slot,
                        // handing waiters the exact task receiver so cancellation never respawns.
                        h.pending_guard
                            .complete(Ok(PendingRefreshOutcome::Joined(done_rx.clone())));
                    }
                    TaskAction::Spawn {
                        task_id,
                        cancel,
                        state,
                        stale_retry: taken_retry,
                        done_tx,
                        done_rx,
                    }
                }
            };

            match action {
                TaskAction::VerifyInstalled => {
                    let asset_lock = self.asset_lock(&asset_id);
                    match verify_and_activate_installed_match(
                        &self.config.root_dir,
                        &self.index,
                        &asset_lock,
                        &entry,
                        &hooks,
                    )
                    .await
                    {
                        Ok(Some(installed)) => {
                            if let Some(h) = handoff.take() {
                                let _ = self.progress_tx.send(DownloadProgress {
                                    task_id: h.pending_guard.task_id,
                                    asset_id: asset_id.clone(),
                                    bytes_downloaded: installed.size_bytes,
                                    total_bytes: Some(installed.size_bytes),
                                    phase: DownloadPhase::Completed,
                                    error: None,
                                });
                                h.pending_guard
                                    .complete(Ok(PendingRefreshOutcome::Installed(Box::new(
                                        installed.clone(),
                                    ))));
                            }
                            return Ok(installed);
                        }
                        Ok(None) => continue,
                        Err(err) => {
                            if let Some(h) = handoff.take() {
                                let _ = self.progress_tx.send(DownloadProgress {
                                    task_id: h.pending_guard.task_id,
                                    asset_id,
                                    bytes_downloaded: 0,
                                    total_bytes: None,
                                    phase: DownloadPhase::Failed,
                                    error: Some(err.to_string()),
                                });
                                let cloned = err.clone_error();
                                h.pending_guard.complete(Err(err));
                                return Err(cloned);
                            }
                            return Err(err);
                        }
                    }
                }
                TaskAction::WaitDifferent(mut other_rx) => {
                    while other_rx.borrow().is_none() {
                        if other_rx.changed().await.is_err() {
                            break;
                        }
                    }
                    continue;
                }
                TaskAction::Join(mut done_rx) => {
                    return wait_for_task(&asset_id, &mut done_rx).await;
                }
                TaskAction::Spawn {
                    task_id,
                    cancel,
                    state,
                    stale_retry,
                    done_tx,
                    done_rx,
                } => {
                    return self
                        .spawn_and_await_install(
                            task_id,
                            cancel,
                            state,
                            stale_retry,
                            done_tx,
                            done_rx,
                            asset_id,
                            entry,
                            resolved_url,
                            hooks,
                        )
                        .await;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_and_await_install(
        &self,
        task_id: u64,
        cancel: CancellationToken,
        state: Arc<AtomicU8>,
        stale_retry: Option<StaleCacheRetry>,
        done_tx: watch::Sender<Option<InFlightResult>>,
        mut done_rx: watch::Receiver<Option<InFlightResult>>,
        asset_id: String,
        entry: AssetManifestEntry,
        resolved_url: Url,
        hooks: InstallHooks,
    ) -> Result<InstalledAsset, AssetStoreError> {
        let config = self.config.clone();
        let transport = Arc::clone(&self.transport);
        let index = Arc::clone(&self.index);
        let in_flight = Arc::clone(&self.in_flight);
        let asset_lock = self.asset_lock(&asset_id);
        let progress_tx = self.progress_tx.clone();
        let shutdown_token = self.shutdown_token.clone();
        let task_asset_id = asset_id.clone();

        tokio::spawn(async move {
            let terminal_emitted = Arc::new(AtomicBool::new(false));
            let guard = InFlightCleanupGuard {
                in_flight,
                asset_id: task_asset_id.clone(),
                task_id,
                progress_tx: progress_tx.clone(),
                terminal_emitted: Arc::clone(&terminal_emitted),
                done_tx,
                finished: false,
            };
            let result = run_install_task(
                task_id,
                config,
                transport,
                index,
                asset_lock,
                progress_tx.clone(),
                Arc::clone(&terminal_emitted),
                entry,
                resolved_url,
                cancel,
                shutdown_token,
                state,
                stale_retry,
                hooks,
            )
            .await;
            // Safety net: guarantee every exiting transfer emits a terminal phase before its slot
            // leaves `in_flight`, including unexpected `spawn_blocking` panic paths.
            if !terminal_emitted.swap(true, Ordering::AcqRel) {
                match &result {
                    Ok(asset) => {
                        let _ = progress_tx.send(DownloadProgress {
                            task_id,
                            asset_id: task_asset_id,
                            bytes_downloaded: asset.size_bytes,
                            total_bytes: Some(asset.size_bytes),
                            phase: DownloadPhase::Completed,
                            error: None,
                        });
                    }
                    Err(err) => {
                        let phase = if matches!(err, AssetStoreError::Cancelled { .. }) {
                            DownloadPhase::Cancelled
                        } else {
                            DownloadPhase::Failed
                        };
                        let error = if phase == DownloadPhase::Failed {
                            Some(err.to_string())
                        } else {
                            None
                        };
                        let _ = progress_tx.send(DownloadProgress {
                            task_id,
                            asset_id: task_asset_id,
                            bytes_downloaded: 0,
                            total_bytes: None,
                            phase,
                            error,
                        });
                    }
                }
            }
            guard.complete(result);
        });

        wait_for_task(&asset_id, &mut done_rx).await
    }

    /// Cancel an in-flight download or cold-start manifest refresh for `id` if it has not yet
    /// entered the irreversible commit critical section.
    ///
    /// Keeps the cancelled slot in `in_flight` until the worker finishes cleanup and emits its
    /// terminal event so immediate retries wait for exit rather than racing on `.part` files.
    pub fn cancel_download(&self, id: &str) -> bool {
        let mut cancelled_pending = false;
        {
            let pending = self
                .pending_refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = pending.get(id)
                && !entry.cancel.is_cancelled()
            {
                entry.cancel.cancel();
                cancelled_pending = true;
            }
        }
        let in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let cancelled_task = in_flight.get(id).is_some_and(|task| {
            if task
                .state
                .compare_exchange(
                    STATE_RUNNING,
                    STATE_CANCELLED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                task.cancel.cancel();
                true
            } else {
                false
            }
        });
        cancelled_pending || cancelled_task
    }

    /// Cancel all active non-committing downloads and cold-start manifest refreshes (for example
    /// on node shutdown).
    pub fn cancel_all_downloads(&self) {
        {
            let pending = self
                .pending_refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for entry in pending.values() {
                entry.cancel.cancel();
            }
        }
        let in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for task in in_flight.values() {
            if task
                .state
                .compare_exchange(
                    STATE_RUNNING,
                    STATE_CANCELLED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                task.cancel.cancel();
            }
        }
    }

    /// Interrupt all in-flight network transfers and manifest refreshes and reject new downloads
    /// immediately, while still allowing already-admitted synchronous settings writes to finish
    /// before [`shutdown_and_drain`](Self::shutdown_and_drain) closes the store.
    pub fn begin_shutdown(&self) {
        self.shutdown_token.cancel();
        self.cancel_all_downloads();
    }

    /// Reject any new downloads, cancel all running non-committing downloads and pending manifest
    /// refreshes, and wait until every in-flight task has exited and finished cleanup.
    pub async fn shutdown_and_drain(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.shutdown_token.cancel();
        let pending_rxs: Vec<watch::Receiver<Option<PendingRefreshResult>>> = {
            let pending = self
                .pending_refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            pending
                .values()
                .map(|entry| {
                    entry.cancel.cancel();
                    entry.done_rx.clone()
                })
                .collect()
        };
        let receivers: Vec<watch::Receiver<Option<InFlightResult>>> = {
            let in_flight = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut rxs = Vec::with_capacity(in_flight.len());
            for task in in_flight.values() {
                if task
                    .state
                    .compare_exchange(
                        STATE_RUNNING,
                        STATE_CANCELLED,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    task.cancel.cancel();
                }
                rxs.push(task.done_rx.clone());
            }
            rxs
        };
        for mut rx in pending_rxs {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        }
        for mut rx in receivers {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        }
        // Wait for every admitted async mutating op (remove/refresh/download) to exit.
        let mut gate = self.lifecycle_gate.write().await;
        *gate = false;
    }

    /// Cancel any active transfer for `id`, remove it from `index.json` atomically before
    /// updating memory (rolling back cleanly on write error), and delete store-managed files.
    pub fn remove_asset(&self, id: &str) -> Result<bool, AssetStoreError> {
        validate_asset_id(id)?;
        if self.shutdown.load(Ordering::Acquire) {
            return Err(AssetStoreError::Cancelled { id: id.to_owned() });
        }
        let _ = self.cancel_download(id);
        let asset_lock = self.asset_lock(id);
        let _guard = asset_lock.lock().unwrap_or_else(PoisonError::into_inner);
        remove_asset_locked(&self.config.root_dir, &self.index, id, None)
    }

    /// Async variant of [`remove_asset`](Self::remove_asset) that waits for any cancelled
    /// in-flight task of `id` to exit before removing files and updating the index.
    pub async fn remove_asset_async(&self, id: &str) -> Result<bool, AssetStoreError> {
        self.remove_asset_async_with_hook(id, None).await
    }

    /// Async removal variant that runs `deactivator` while holding the per-asset lock so runtime
    /// deactivation is serialized with concurrent installs and releases handles before cleanup.
    pub async fn remove_asset_async_with_hook(
        &self,
        id: &str,
        deactivator: Option<AssetDeactivator>,
    ) -> Result<bool, AssetStoreError> {
        validate_asset_id(id)?;
        let life = self.lifecycle_gate.read().await;
        if !*life || self.shutdown.load(Ordering::Acquire) {
            return Err(AssetStoreError::Cancelled { id: id.to_owned() });
        }
        let maybe_pending_rx = {
            let pending = self
                .pending_refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            pending.get(id).map(|entry| {
                entry.cancel.cancel();
                entry.done_rx.clone()
            })
        };
        if let Some(mut rx) = maybe_pending_rx {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        }
        let maybe_rx = {
            let in_flight = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(task) = in_flight.get(id) {
                if task
                    .state
                    .compare_exchange(
                        STATE_RUNNING,
                        STATE_CANCELLED,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    task.cancel.cancel();
                }
                Some(task.done_rx.clone())
            } else {
                None
            }
        };
        if let Some(mut rx) = maybe_rx {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        }
        let asset_lock = self.asset_lock(id);
        let root_dir = self.config.root_dir.clone();
        let index = Arc::clone(&self.index);
        let id_owned = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let _guard = asset_lock.lock().unwrap_or_else(PoisonError::into_inner);
            remove_asset_locked(&root_dir, &index, &id_owned, deactivator.as_ref())
        })
        .await
        .map_err(|err| AssetStoreError::Transport {
            message: format!("asset removal task panicked: {err}"),
        })?
    }

    fn asset_lock(&self, id: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .asset_locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            locks
                .entry(id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    fn manifest_cache_path(&self) -> PathBuf {
        self.config
            .root_dir
            .join(CACHE_DIRNAME)
            .join(MANIFEST_CACHE_FILENAME)
    }

    fn installed_matching_entry(&self, entry: &AssetManifestEntry) -> Option<InstalledAsset> {
        let installed = self.installed_asset(&entry.id)?;
        Self::matches_manifest_entry(&installed, entry).then_some(installed)
    }
}

enum TaskAction {
    VerifyInstalled,
    Join(watch::Receiver<Option<InFlightResult>>),
    WaitDifferent(watch::Receiver<Option<InFlightResult>>),
    Spawn {
        task_id: u64,
        cancel: CancellationToken,
        state: Arc<AtomicU8>,
        stale_retry: Option<StaleCacheRetry>,
        done_tx: watch::Sender<Option<InFlightResult>>,
        done_rx: watch::Receiver<Option<InFlightResult>>,
    },
}

struct StaleSlotUpdate<'a> {
    in_flight: &'a Mutex<HashMap<String, InFlightTask>>,
    asset_id: &'a str,
    task_id: u64,
    previous_target: TargetKey,
    previous_entry_url: &'a str,
    previous_base_url: &'a Url,
}

#[allow(clippy::too_many_arguments)]
async fn fetch_and_cache_manifest(
    config: &AssetStoreConfig,
    transport: &dyn AssetTransport,
    manifest_state: &RwLock<ManifestState>,
    manifest_cache_path: &Path,
    shutdown_token: &CancellationToken,
    cancel: Option<&CancellationToken>,
    expected_gen: Option<u64>,
    slot_update: Option<StaleSlotUpdate<'_>>,
) -> Result<(AssetManifest, Url, u64), AssetStoreError> {
    if shutdown_token.is_cancelled() || cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(AssetStoreError::Cancelled {
            id: "manifest".to_owned(),
        });
    }
    let (url, gen_id) = {
        let guard = manifest_state
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if expected_gen.is_some_and(|expected| guard.generation != expected) {
            return Err(AssetStoreError::Cancelled {
                id: "manifest".to_owned(),
            });
        }
        let url = guard
            .url
            .clone()
            .ok_or(AssetStoreError::ManifestNotConfigured)?;
        (url, guard.generation)
    };

    let mut manifest = tokio::select! {
        biased;
        () = shutdown_token.cancelled() => {
            return Err(AssetStoreError::Cancelled {
                id: "manifest".to_owned(),
            });
        }
        () = async {
            match cancel {
                Some(tok) => tok.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        } => {
            return Err(AssetStoreError::Cancelled {
                id: "manifest".to_owned(),
            });
        }
        res = transport.fetch_manifest(&url) => res?,
    };
    manifest.validate(
        Some(&url),
        config.max_asset_bytes,
        config.allow_insecure_http,
    )?;

    let cached = CachedManifest {
        source_url: url.to_string(),
        manifest: manifest.clone(),
    };
    let json =
        serde_json::to_vec_pretty(&cached).map_err(|err| AssetStoreError::InvalidManifest {
            reason: format!("failed to serialize manifest cache: {err}"),
        })?;

    // Preserve global lock order strictly: `in_flight` -> `manifest_state`.
    // Updating the active slot's target atomically alongside writing the refreshed manifest cache
    // ensures concurrent callers reading the new target join this tracked task instead of taking
    // `WaitDifferent` and respawning after cancellation or removal.
    let mut in_flight_guard = slot_update
        .as_ref()
        .map(|u| u.in_flight.lock().unwrap_or_else(PoisonError::into_inner));
    let guard = manifest_state
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if shutdown_token.is_cancelled()
        || cancel.is_some_and(CancellationToken::is_cancelled)
        || guard.generation != gen_id
        || guard.url.as_ref() != Some(&url)
    {
        return Err(AssetStoreError::Cancelled {
            id: "manifest".to_owned(),
        });
    }
    atomic_write_file(manifest_cache_path, &json)?;
    if let (Some(map), Some(update)) = (in_flight_guard.as_mut(), slot_update)
        && let Some(slot) = map.get_mut(update.asset_id)
        && slot.task_id == update.task_id
    {
        slot.may_refresh_target = false;
        if let Some(mut fresh_entry) = manifest.find(update.asset_id).cloned() {
            let fresh_target = TargetKey::from_entry(&fresh_entry);
            let changed = fresh_target != update.previous_target
                || fresh_entry.url != update.previous_entry_url
                || &url != update.previous_base_url;
            if changed
                && fresh_entry
                    .validate(
                        Some(&url),
                        config.max_asset_bytes,
                        config.allow_insecure_http,
                    )
                    .is_ok()
                && fresh_target != update.previous_target
            {
                slot.previous_target = Some(update.previous_target);
                slot.target = fresh_target;
            }
        }
    }
    Ok((manifest, url, gen_id))
}

fn installed_matching_entry_from(
    index: &Mutex<StoreIndex>,
    root_dir: &Path,
    entry: &AssetManifestEntry,
) -> Option<InstalledAsset> {
    let candidate = {
        let guard = index.lock().unwrap_or_else(PoisonError::into_inner);
        guard.assets.get(&entry.id).cloned()?.with_root(root_dir)
    };
    if verify_materialized_asset(&candidate).is_ok()
        && AssetStore::matches_manifest_entry(&candidate, entry)
    {
        Some(candidate)
    } else {
        None
    }
}

async fn try_refresh_stale_entry(
    task_id: u64,
    config: &AssetStoreConfig,
    transport: &dyn AssetTransport,
    ctx: &StaleCacheRetry,
    current_entry: &AssetManifestEntry,
    cancel: &CancellationToken,
) -> Result<Option<(AssetManifestEntry, Url)>, AssetStoreError> {
    let slot_update = StaleSlotUpdate {
        in_flight: &ctx.in_flight,
        asset_id: &current_entry.id,
        task_id,
        previous_target: TargetKey::from_entry(current_entry),
        previous_entry_url: &current_entry.url,
        previous_base_url: &ctx.base_url,
    };
    let fetched = fetch_and_cache_manifest(
        config,
        transport,
        &ctx.manifest_state,
        &ctx.manifest_cache_path,
        &ctx.shutdown_token,
        Some(cancel),
        Some(ctx.expected_gen),
        Some(slot_update),
    )
    .await;
    match fetched {
        Ok((fresh_manifest, fresh_url, _fresh_gen)) => {
            let Some(mut fresh_entry) = fresh_manifest.find(&current_entry.id).cloned() else {
                return Ok(None);
            };
            if TargetKey::from_entry(&fresh_entry) == TargetKey::from_entry(current_entry)
                && fresh_entry.url == current_entry.url
                && fresh_url == ctx.base_url
            {
                return Ok(None);
            }
            let Ok(resolved_url) = fresh_entry.validate(
                Some(&fresh_url),
                config.max_asset_bytes,
                config.allow_insecure_http,
            ) else {
                return Ok(None);
            };
            Ok(Some((fresh_entry, resolved_url)))
        }
        Err(AssetStoreError::Cancelled { .. }) => Err(AssetStoreError::Cancelled {
            id: current_entry.id.clone(),
        }),
        Err(_) => {
            if cancel.is_cancelled() || ctx.shutdown_token.is_cancelled() {
                Err(AssetStoreError::Cancelled {
                    id: current_entry.id.clone(),
                })
            } else {
                Ok(None)
            }
        }
    }
}

async fn wait_for_task(
    asset_id: &str,
    done_rx: &mut watch::Receiver<Option<InFlightResult>>,
) -> Result<InstalledAsset, AssetStoreError> {
    loop {
        if let Some(result) = done_rx.borrow().as_ref() {
            return match result {
                Ok(asset) => Ok(asset.clone()),
                Err(err) => Err(err.clone_error()),
            };
        }
        if done_rx.changed().await.is_err() {
            return Err(AssetStoreError::Cancelled {
                id: asset_id.to_owned(),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_install_task(
    task_id: u64,
    config: AssetStoreConfig,
    transport: Arc<dyn AssetTransport>,
    index: Arc<Mutex<StoreIndex>>,
    asset_lock: Arc<Mutex<()>>,
    progress_tx: broadcast::Sender<DownloadProgress>,
    terminal_emitted: Arc<AtomicBool>,
    entry: AssetManifestEntry,
    resolved_url: Url,
    cancel: CancellationToken,
    shutdown_token: CancellationToken,
    state: Arc<AtomicU8>,
    mut stale_retry: Option<StaleCacheRetry>,
    hooks: InstallHooks,
) -> Result<InstalledAsset, AssetStoreError> {
    let emit = {
        let tx = progress_tx.clone();
        let emitted = Arc::clone(&terminal_emitted);
        move |mut event: DownloadProgress| {
            event.task_id = task_id;
            if matches!(
                event.phase,
                DownloadPhase::Completed | DownloadPhase::Failed | DownloadPhase::Cancelled
            ) {
                emitted.store(true, Ordering::Release);
            }
            let _ = tx.send(event);
        }
    };
    let progress_sink: ProgressSink = Arc::new({
        let tx = progress_tx.clone();
        move |mut event: DownloadProgress| {
            event.task_id = task_id;
            let _ = tx.send(event);
        }
    });

    let mut current_entry = entry;
    let mut current_url = resolved_url;

    loop {
        let staging_dir = asset_staging_dir(&config.root_dir, &current_entry.id);
        let part_path = staging_dir.join(format!("{}.part", current_entry.sha256));
        let meta_path = staging_dir.join(format!("{}.part.meta", current_entry.sha256));

        match execute_install_attempt(
            task_id,
            &config,
            transport.as_ref(),
            &index,
            &asset_lock,
            &emit,
            &progress_sink,
            &staging_dir,
            &part_path,
            &meta_path,
            &current_entry,
            &current_url,
            &cancel,
            &state,
            hooks.clone(),
        )
        .await
        {
            Ok(installed) => {
                emit(DownloadProgress {
                    task_id,
                    asset_id: current_entry.id,
                    bytes_downloaded: installed.size_bytes,
                    total_bytes: Some(installed.size_bytes),
                    phase: DownloadPhase::Completed,
                    error: None,
                });
                return Ok(installed);
            }
            Err(err) => {
                cleanup_part_if_corrupt(&part_path, &meta_path, &err);
                if !cancel.is_cancelled()
                    && !shutdown_token.is_cancelled()
                    && is_retryable_stale_cache_error(&err)
                    && let Some(ctx) = stale_retry.take()
                {
                    match try_refresh_stale_entry(
                        task_id,
                        &config,
                        transport.as_ref(),
                        &ctx,
                        &current_entry,
                        &cancel,
                    )
                    .await
                    {
                        Ok(Some((fresh_entry, fresh_url))) => {
                            if installed_matching_entry_from(&index, &config.root_dir, &fresh_entry)
                                .is_some()
                            {
                                match verify_and_activate_installed_match(
                                    &config.root_dir,
                                    &index,
                                    &asset_lock,
                                    &fresh_entry,
                                    &hooks,
                                )
                                .await
                                {
                                    Ok(Some(installed)) => {
                                        emit(DownloadProgress {
                                            task_id,
                                            asset_id: fresh_entry.id,
                                            bytes_downloaded: installed.size_bytes,
                                            total_bytes: Some(installed.size_bytes),
                                            phase: DownloadPhase::Completed,
                                            error: None,
                                        });
                                        return Ok(installed);
                                    }
                                    Ok(None) => {}
                                    Err(act_err) => {
                                        emit_failure_or_cancel(
                                            &emit,
                                            &fresh_entry,
                                            &part_path,
                                            &meta_path,
                                            &act_err,
                                        );
                                        return Err(act_err);
                                    }
                                }
                            }
                            current_entry = fresh_entry;
                            current_url = fresh_url;
                            continue;
                        }
                        Ok(None) => {}
                        Err(cancel_err) => {
                            emit_failure_or_cancel(
                                &emit,
                                &current_entry,
                                &part_path,
                                &meta_path,
                                &cancel_err,
                            );
                            return Err(cancel_err);
                        }
                    }
                }
                emit_failure_or_cancel(&emit, &current_entry, &part_path, &meta_path, &err);
                return Err(err);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_install_attempt(
    task_id: u64,
    config: &AssetStoreConfig,
    transport: &dyn AssetTransport,
    index: &Arc<Mutex<StoreIndex>>,
    asset_lock: &Arc<Mutex<()>>,
    emit: &impl Fn(DownloadProgress),
    progress_sink: &ProgressSink,
    staging_dir: &Path,
    part_path: &Path,
    meta_path: &Path,
    entry: &AssetManifestEntry,
    resolved_url: &Url,
    cancel: &CancellationToken,
    state: &Arc<AtomicU8>,
    hooks: InstallHooks,
) -> Result<InstalledAsset, AssetStoreError> {
    if cancel.is_cancelled() {
        return Err(AssetStoreError::Cancelled {
            id: entry.id.clone(),
        });
    }
    fs::create_dir_all(staging_dir)?;

    let expected_meta = PartMeta {
        sha256: entry.sha256.clone(),
        size_bytes: entry.size_bytes,
        url: resolved_url.to_string(),
    };

    let resume_from = prepare_resume_state(part_path, meta_path, &expected_meta)?;
    let dest = TransportDestination {
        part_path: part_path.to_path_buf(),
        resume_from,
        max_bytes: entry.size_bytes,
    };

    let outcome = transport
        .fetch_asset(
            entry,
            resolved_url,
            &dest,
            Arc::clone(progress_sink),
            cancel.clone(),
        )
        .await?;

    let installed = match outcome {
        TransportOutcome::DownloadedFile { path } => {
            if cancel.is_cancelled() {
                return Err(AssetStoreError::Cancelled {
                    id: entry.id.clone(),
                });
            }

            emit(DownloadProgress {
                task_id,
                asset_id: entry.id.clone(),
                bytes_downloaded: entry.size_bytes,
                total_bytes: Some(entry.size_bytes),
                phase: DownloadPhase::Verifying,
                error: None,
            });

            let verify_path = path.clone();
            let expected_sha = entry.sha256.clone();
            let expected_size = entry.size_bytes;
            let verify_cancel = cancel.clone();
            let verify_id = entry.id.clone();
            let verify_res = tokio::task::spawn_blocking(move || {
                verify_file_sha256_and_size(
                    &verify_path,
                    expected_size,
                    &expected_sha,
                    &verify_cancel,
                    &verify_id,
                )
            })
            .await
            .map_err(|err| AssetStoreError::Transport {
                message: format!("verification task panicked: {err}"),
            })?;

            if let Err(err) = verify_res {
                let _ = fs::remove_file(&path);
                return Err(err);
            }

            if entry.format == AssetFormat::TarGz {
                emit(DownloadProgress {
                    task_id,
                    asset_id: entry.id.clone(),
                    bytes_downloaded: entry.size_bytes,
                    total_bytes: Some(entry.size_bytes),
                    phase: DownloadPhase::Extracting,
                    error: None,
                });
            }

            let config_for_stage = config.clone();
            let entry_for_stage = entry.clone();
            let source_path = path.clone();
            let stage_cancel = cancel.clone();
            let extract_dir = tokio::task::spawn_blocking(move || {
                stage_downloaded_artifact(
                    &config_for_stage,
                    &entry_for_stage,
                    &source_path,
                    &stage_cancel,
                )
            })
            .await
            .map_err(|err| AssetStoreError::Transport {
                message: format!("staging task panicked: {err}"),
            })??;

            if cancel.is_cancelled() {
                let _ = fs::remove_dir_all(&extract_dir);
                return Err(AssetStoreError::Cancelled {
                    id: entry.id.clone(),
                });
            }

            if let Some(validate_fn) = hooks.validator {
                let v_dir = extract_dir.clone();
                let v_entry = entry.clone();
                let v_res = match tokio::task::spawn_blocking(move || validate_fn(&v_dir, &v_entry))
                    .await
                {
                    Ok(res) => res,
                    Err(err) => {
                        let _ = fs::remove_dir_all(&extract_dir);
                        return Err(AssetStoreError::ValidationFailed {
                            id: entry.id.clone(),
                            detail: format!("validation task panicked: {err}"),
                        });
                    }
                };
                if cancel.is_cancelled() {
                    let _ = fs::remove_dir_all(&extract_dir);
                    return Err(AssetStoreError::Cancelled {
                        id: entry.id.clone(),
                    });
                }
                if let Err(detail) = v_res {
                    let _ = fs::remove_dir_all(&extract_dir);
                    return Err(AssetStoreError::ValidationFailed {
                        id: entry.id.clone(),
                        detail,
                    });
                }
            }

            let unique_dir = unique_blob_dir_name(entry);
            let rel_dir = format!("{BLOBS_DIRNAME}/{}/{}", entry.id, unique_dir);
            let asset_parent = config.root_dir.join(BLOBS_DIRNAME).join(&entry.id);
            let final_dir = asset_parent.join(&unique_dir);

            // Serialize commit vs remove for this asset_id inside spawn_blocking so std::sync::Mutex
            // is never held across an await point and disk I/O never blocks Tokio workers.
            let commit_config = config.clone();
            let commit_index = Arc::clone(index);
            let commit_lock = Arc::clone(asset_lock);
            let commit_entry = entry.clone();
            let commit_cancel = cancel.clone();
            let commit_state = Arc::clone(state);
            let commit_part = part_path.to_path_buf();
            let commit_meta = meta_path.to_path_buf();
            let commit_extract = extract_dir.clone();
            let activator = hooks.activator;
            let rollback = hooks.rollback;
            tokio::task::spawn_blocking(move || -> Result<InstalledAsset, AssetStoreError> {
                let _commit_guard = commit_lock.lock().unwrap_or_else(PoisonError::into_inner);
                if commit_cancel.is_cancelled()
                    || commit_state
                        .compare_exchange(
                            STATE_RUNNING,
                            STATE_COMMITTING,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_err()
                {
                    let _ = fs::remove_dir_all(&commit_extract);
                    return Err(AssetStoreError::Cancelled {
                        id: commit_entry.id.clone(),
                    });
                }

                let old_installed = commit_index
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .assets
                    .get(&commit_entry.id)
                    .cloned()
                    .map(|a| a.with_root(&commit_config.root_dir));

                let _store_lock = match acquire_store_shared_lock(&commit_config.root_dir) {
                    Ok(lock) => lock,
                    Err(err) => {
                        let _ = fs::remove_dir_all(&commit_extract);
                        return Err(err);
                    }
                };

                if let Err(err) = fs::create_dir_all(&asset_parent) {
                    let _ = fs::remove_dir_all(&commit_extract);
                    return Err(AssetStoreError::Io(err));
                }
                if let Err(err) = publish_staged_dir(&commit_extract, &final_dir) {
                    let _ = fs::remove_dir_all(&commit_extract);
                    return Err(err);
                }

                let candidate = InstalledAsset {
                    id: commit_entry.id.clone(),
                    version: commit_entry.version.clone(),
                    format_version: commit_entry.format_version,
                    format: commit_entry.format,
                    sha256: commit_entry.sha256.clone(),
                    size_bytes: commit_entry.size_bytes,
                    disk_size_bytes: Some(directory_size_bytes(&final_dir)),
                    entry_filename: commit_entry.entry_filename.clone(),
                    required_files: commit_entry.required_files.clone(),
                    dir_rel_path: rel_dir,
                    external_path: None,
                    store_root: commit_config.root_dir.clone(),
                };

                if let Some(activate_fn) = activator
                    && let Err(detail) = activate_fn(&candidate)
                {
                    let _ = fs::remove_dir_all(&final_dir);
                    if let Some(rollback_fn) = rollback {
                        rollback_fn(old_installed.as_ref());
                    }
                    return Err(AssetStoreError::ValidationFailed {
                        id: commit_entry.id.clone(),
                        detail,
                    });
                }

                let previous =
                    match commit_index_locked(&commit_config.root_dir, &commit_index, &candidate) {
                        Ok(prev) => prev,
                        Err(err) => {
                            let _ = fs::remove_dir_all(&final_dir);
                            if let Some(rollback_fn) = rollback {
                                rollback_fn(old_installed.as_ref());
                            }
                            return Err(err);
                        }
                    };

                let _ = fs::remove_file(&commit_part);
                let _ = fs::remove_file(&commit_meta);

                // Recycle superseded directory ONLY after activator AND index.json succeeded.
                if let Some(prev) = previous
                    && prev.external_path.is_none()
                    && prev.dir_rel_path != candidate.dir_rel_path
                {
                    let old_dir = commit_config.root_dir.join(&prev.dir_rel_path);
                    if old_dir.exists()
                        && let Err(err) = fs::remove_dir_all(&old_dir)
                    {
                        eprintln!(
                            "asset-store: failed to remove superseded blob directory {} (will retry on next open): {err}",
                            old_dir.display()
                        );
                    }
                }

                Ok(candidate)
            })
            .await
            .map_err(|err| AssetStoreError::ValidationFailed {
                id: entry.id.clone(),
                detail: format!("commit task panicked: {err}"),
            })??
        }
        TransportOutcome::MaterializedDir { path } => {
            if cancel.is_cancelled() {
                return Err(AssetStoreError::Cancelled {
                    id: entry.id.clone(),
                });
            }

            let candidate = InstalledAsset {
                id: entry.id.clone(),
                version: entry.version.clone(),
                format_version: entry.format_version,
                format: entry.format,
                sha256: entry.sha256.clone(),
                size_bytes: entry.size_bytes,
                disk_size_bytes: Some(directory_size_bytes(&path)),
                entry_filename: entry.entry_filename.clone(),
                required_files: entry.required_files.clone(),
                dir_rel_path: String::new(),
                external_path: Some(path.clone()),
                store_root: config.root_dir.clone(),
            };
            verify_materialized_asset(&candidate)?;
            ensure_materialized_outside_managed_dirs(&config.root_dir, &entry.id, &path)?;
            if let Some(validate_fn) = hooks.validator {
                let v_entry = entry.clone();
                let v_res = tokio::task::spawn_blocking(move || validate_fn(&path, &v_entry))
                    .await
                    .map_err(|err| AssetStoreError::ValidationFailed {
                        id: entry.id.clone(),
                        detail: format!("validation task panicked: {err}"),
                    })?;
                if cancel.is_cancelled() {
                    return Err(AssetStoreError::Cancelled {
                        id: entry.id.clone(),
                    });
                }
                if let Err(detail) = v_res {
                    return Err(AssetStoreError::ValidationFailed {
                        id: entry.id.clone(),
                        detail,
                    });
                }
            }

            let commit_config = config.clone();
            let commit_index = Arc::clone(index);
            let commit_lock = Arc::clone(asset_lock);
            let commit_entry = entry.clone();
            let commit_cancel = cancel.clone();
            let commit_state = Arc::clone(state);
            let activator = hooks.activator;
            let rollback = hooks.rollback;
            tokio::task::spawn_blocking(move || -> Result<InstalledAsset, AssetStoreError> {
                let _commit_guard = commit_lock.lock().unwrap_or_else(PoisonError::into_inner);
                if commit_cancel.is_cancelled()
                    || commit_state
                        .compare_exchange(
                            STATE_RUNNING,
                            STATE_COMMITTING,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_err()
                {
                    return Err(AssetStoreError::Cancelled {
                        id: commit_entry.id.clone(),
                    });
                }

                let old_installed = commit_index
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .assets
                    .get(&commit_entry.id)
                    .cloned()
                    .map(|a| a.with_root(&commit_config.root_dir));

                let _store_lock = acquire_store_shared_lock(&commit_config.root_dir)?;

                if let Some(activate_fn) = activator
                    && let Err(detail) = activate_fn(&candidate)
                {
                    if let Some(rollback_fn) = rollback {
                        rollback_fn(old_installed.as_ref());
                    }
                    return Err(AssetStoreError::ValidationFailed {
                        id: commit_entry.id.clone(),
                        detail,
                    });
                }

                if let Err(err) =
                    commit_index_locked(&commit_config.root_dir, &commit_index, &candidate)
                {
                    if let Some(rollback_fn) = rollback {
                        rollback_fn(old_installed.as_ref());
                    }
                    return Err(err);
                }
                Ok(candidate)
            })
            .await
            .map_err(|err| AssetStoreError::ValidationFailed {
                id: entry.id.clone(),
                detail: format!("commit task panicked: {err}"),
            })??
        }
    };

    Ok(installed)
}

fn cleanup_part_if_corrupt(part_path: &Path, meta_path: &Path, err: &AssetStoreError) {
    if matches!(
        err,
        AssetStoreError::PayloadTooLarge { .. }
            | AssetStoreError::SizeMismatch { .. }
            | AssetStoreError::ChecksumMismatch { .. }
            | AssetStoreError::ValidationFailed { .. }
            | AssetStoreError::UnsafeArchive { .. }
            | AssetStoreError::ArchiveTooLarge { .. }
            | AssetStoreError::MissingRequiredFile { .. }
    ) {
        let _ = fs::remove_file(part_path);
        let _ = fs::remove_file(meta_path);
    }
}

fn emit_failure_or_cancel(
    emit: &impl Fn(DownloadProgress),
    entry: &AssetManifestEntry,
    part_path: &Path,
    meta_path: &Path,
    err: &AssetStoreError,
) {
    cleanup_part_if_corrupt(part_path, meta_path, err);
    match err {
        AssetStoreError::Cancelled { .. } => {
            emit(DownloadProgress {
                task_id: 0,
                asset_id: entry.id.clone(),
                bytes_downloaded: file_len_or_zero(part_path),
                total_bytes: Some(entry.size_bytes),
                phase: DownloadPhase::Cancelled,
                error: None,
            });
        }
        AssetStoreError::PayloadTooLarge { .. }
        | AssetStoreError::SizeMismatch { .. }
        | AssetStoreError::ChecksumMismatch { .. }
        | AssetStoreError::ValidationFailed { .. }
        | AssetStoreError::UnsafeArchive { .. }
        | AssetStoreError::ArchiveTooLarge { .. }
        | AssetStoreError::MissingRequiredFile { .. } => {
            emit(DownloadProgress {
                task_id: 0,
                asset_id: entry.id.clone(),
                bytes_downloaded: 0,
                total_bytes: Some(entry.size_bytes),
                phase: DownloadPhase::Failed,
                error: Some(err.to_string()),
            });
        }
        _ => {
            emit(DownloadProgress {
                task_id: 0,
                asset_id: entry.id.clone(),
                bytes_downloaded: file_len_or_zero(part_path),
                total_bytes: Some(entry.size_bytes),
                phase: DownloadPhase::Failed,
                error: Some(err.to_string()),
            });
        }
    }
}

fn commit_index_locked(
    root_dir: &Path,
    index: &Mutex<StoreIndex>,
    installed: &InstalledAsset,
) -> Result<Option<InstalledAsset>, AssetStoreError> {
    let _index_lock = acquire_index_exclusive_lock(root_dir)?;
    let mut guard = index.lock().unwrap_or_else(PoisonError::into_inner);
    let mut candidate = reload_index_for_write(root_dir)?;
    let prev = candidate
        .assets
        .insert(installed.id.clone(), installed.clone());
    save_index(root_dir, &candidate)?;
    *guard = candidate;
    Ok(prev)
}

fn asset_staging_dir(root_dir: &Path, asset_id: &str) -> PathBuf {
    root_dir.join(STAGING_DIRNAME).join(asset_id)
}

fn unique_blob_dir_name(entry: &AssetManifestEntry) -> String {
    let nonce = EXTRACT_NONCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{}-{}-{nanos:x}-{nonce}",
        &entry.sha256[..16],
        &layout_hash_hex(entry)[..12],
        process::id()
    )
}

fn layout_hash_hex(entry: &AssetManifestEntry) -> String {
    let mut hasher = Sha256::new();
    let format_label = match entry.format {
        AssetFormat::File => "file",
        AssetFormat::TarGz => "tar_gz",
    };
    hasher.update(format_label.as_bytes());
    hasher.update(b"\0");
    hasher.update(entry.format_version.to_le_bytes());
    hasher.update(b"\0");
    if let Some(name) = entry.entry_filename.as_deref() {
        hasher.update(name.as_bytes());
    }
    hasher.update(b"\0");
    let mut reqs = entry.required_files.clone();
    reqs.sort();
    for req in reqs {
        hasher.update(req.as_bytes());
        hasher.update(b"\0");
    }
    hex::encode(hasher.finalize())
}

fn prepare_resume_state(
    part_path: &Path,
    meta_path: &Path,
    expected: &PartMeta,
) -> Result<u64, AssetStoreError> {
    let existing_meta = fs::read(meta_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<PartMeta>(&bytes).ok());

    if existing_meta.as_ref() == Some(expected)
        && let Ok(metadata) = fs::metadata(part_path)
    {
        let len = metadata.len();
        if len > 0 && len < expected.size_bytes {
            return Ok(len);
        }
    }

    let _ = fs::remove_file(part_path);
    let _ = fs::remove_file(meta_path);
    let meta_bytes =
        serde_json::to_vec(expected).map_err(|err| AssetStoreError::InvalidManifest {
            reason: format!("failed to serialize part metadata: {err}"),
        })?;
    atomic_write_file(meta_path, &meta_bytes)?;
    Ok(0)
}

fn verify_file_sha256_and_size(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
    cancel: &CancellationToken,
    asset_id: &str,
) -> Result<(), AssetStoreError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_BUF_SIZE];
    let mut total: u64 = 0;

    loop {
        if cancel.is_cancelled() {
            return Err(AssetStoreError::Cancelled {
                id: asset_id.to_owned(),
            });
        }
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > expected_size {
            return Err(AssetStoreError::PayloadTooLarge {
                max_bytes: expected_size,
                actual_bytes: total,
            });
        }
        hasher.update(&buf[..read]);
    }

    if total != expected_size {
        return Err(AssetStoreError::SizeMismatch {
            expected: expected_size,
            actual: total,
        });
    }

    let actual_sha = hex::encode(hasher.finalize());
    if actual_sha != expected_sha256 {
        return Err(AssetStoreError::ChecksumMismatch {
            expected: expected_sha256.to_owned(),
            actual: actual_sha,
        });
    }
    Ok(())
}

fn stage_downloaded_artifact(
    config: &AssetStoreConfig,
    entry: &AssetManifestEntry,
    source_file: &Path,
    cancel: &CancellationToken,
) -> Result<PathBuf, AssetStoreError> {
    let nonce = EXTRACT_NONCE.fetch_add(1, Ordering::Relaxed);
    let extract_dir = asset_staging_dir(&config.root_dir, &entry.id)
        .join(format!("extract-{}-{nonce}", &layout_hash_hex(entry)[..12]));
    if extract_dir.exists() {
        let _ = fs::remove_dir_all(&extract_dir);
    }
    fs::create_dir_all(&extract_dir)?;

    let stage_result = (|| -> Result<(), AssetStoreError> {
        match entry.format {
            AssetFormat::File => {
                let rel_file = entry.entry_filename.as_deref().ok_or_else(|| {
                    AssetStoreError::InvalidManifest {
                        reason: format!("file asset '{}' missing entry_filename", entry.id),
                    }
                })?;
                let rel_path = validate_relative_path(rel_file)?;
                let target_path = extract_dir.join(&rel_path);
                if !target_path.starts_with(&extract_dir) {
                    return Err(AssetStoreError::UnsafeArchive {
                        reason: format!("entry_filename '{}' escapes staging root", rel_file),
                    });
                }
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut src = File::open(source_file)?;
                let mut dst =
                    NamedTempFile::new_in(target_path.parent().unwrap_or(extract_dir.as_path()))?;
                io::copy(&mut src, &mut dst)?;
                dst.as_file().sync_all()?;
                dst.persist(&target_path).map_err(|err| err.error)?;
            }
            AssetFormat::TarGz => {
                let mut limits = ArchiveLimits::for_compressed_size(entry.size_bytes);
                limits.max_files = config.max_archive_files;
                if let Some(override_bytes) = config.max_extracted_bytes_override {
                    limits.max_extracted_bytes = override_bytes;
                }
                extract_tar_gz_safely_with_cancel(
                    source_file,
                    &extract_dir,
                    limits,
                    Some(cancel),
                    &entry.id,
                )?;
            }
        }
        verify_required_files_in_dir(&extract_dir, entry)?;
        Ok(())
    })();

    if let Err(err) = stage_result {
        let _ = fs::remove_dir_all(&extract_dir);
        return Err(err);
    }
    Ok(extract_dir)
}

/// Publish `extract_dir` into a globally unique immutable directory via atomic rename.
///
/// Never reuses or deletes any pre-existing directory.
fn publish_staged_dir(extract_dir: &Path, final_dir: &Path) -> Result<(), AssetStoreError> {
    fs::rename(extract_dir, final_dir).map_err(AssetStoreError::Io)
}

fn verify_materialized_asset(asset: &InstalledAsset) -> Result<(), AssetStoreError> {
    let dir = asset.dir_path();
    if !dir.is_dir() {
        return Err(AssetStoreError::MissingRequiredFile {
            path: dir.display().to_string(),
        });
    }
    if let Some(rel) = asset.entry_filename.as_deref() {
        let clean = validate_relative_path(rel)?;
        let full = dir.join(clean);
        let meta = fs::metadata(&full).map_err(|_| AssetStoreError::MissingRequiredFile {
            path: rel.to_owned(),
        })?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(AssetStoreError::MissingRequiredFile {
                path: rel.to_owned(),
            });
        }
    }
    for rel in &asset.required_files {
        let clean = validate_relative_path(rel)?;
        let full = dir.join(clean);
        let meta = fs::metadata(&full).map_err(|_| AssetStoreError::MissingRequiredFile {
            path: rel.to_owned(),
        })?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(AssetStoreError::MissingRequiredFile {
                path: rel.to_owned(),
            });
        }
    }
    Ok(())
}

fn verify_required_files_in_dir(
    dir: &Path,
    entry: &AssetManifestEntry,
) -> Result<(), AssetStoreError> {
    if let Some(rel) = entry.entry_filename.as_deref() {
        let clean = validate_relative_path(rel)?;
        let full = dir.join(clean);
        let meta = fs::metadata(&full).map_err(|_| AssetStoreError::MissingRequiredFile {
            path: rel.to_owned(),
        })?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(AssetStoreError::MissingRequiredFile {
                path: rel.to_owned(),
            });
        }
        if entry.format == AssetFormat::File && meta.len() != entry.size_bytes {
            return Err(AssetStoreError::SizeMismatch {
                expected: entry.size_bytes,
                actual: meta.len(),
            });
        }
    }
    for rel in &entry.required_files {
        let clean = validate_relative_path(rel)?;
        let full = dir.join(clean);
        let meta = fs::metadata(&full).map_err(|_| AssetStoreError::MissingRequiredFile {
            path: rel.to_owned(),
        })?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(AssetStoreError::MissingRequiredFile {
                path: rel.to_owned(),
            });
        }
    }
    Ok(())
}

fn remove_asset_locked(
    root_dir: &Path,
    index: &Mutex<StoreIndex>,
    id: &str,
    deactivator: Option<&AssetDeactivator>,
) -> Result<bool, AssetStoreError> {
    let existing = {
        let _index_lock = acquire_index_exclusive_lock(root_dir)?;
        let mut guard = index.lock().unwrap_or_else(PoisonError::into_inner);
        let persisted = reload_index_for_write(root_dir)?;
        let entry = persisted.assets.get(id).cloned();
        if entry.is_some() {
            // Confirm `index.json` is atomically replaceable before mutating runtime state or
            // deleting files, saving the freshly reloaded index without removing `id` yet so a
            // failed or partial directory deletion keeps ownership and never overwrites concurrent
            // cross-store records.
            save_index(root_dir, &persisted)?;
        }
        *guard = persisted;
        entry
    };

    let mut deactivated = false;
    let removed = if let Some(asset) = existing {
        if asset.external_path.is_none() && !asset.dir_rel_path.is_empty() {
            let target_dir = root_dir.join(&asset.dir_rel_path);
            if target_dir.exists() {
                // Deactivate before removing files so OS/mmap handles are released first.
                if let Some(deactivate) = deactivator {
                    deactivate();
                    deactivated = true;
                }
                // Delete ONLY this asset's immutable directory, never the whole blobs/<id> tree.
                // On error, both persisted and in-memory index still retain ownership metadata.
                fs::remove_dir_all(&target_dir)?;
            }
            let asset_blob_dir = root_dir.join(BLOBS_DIRNAME).join(id);
            let _ = fs::remove_dir(&asset_blob_dir);
        }

        // Reload persisted `index.json` under the exclusive index lock and remove ONLY this
        // asset's entry (if still pointing to the deleted path) so concurrent installs of other
        // asset IDs or newer versions across store instances are never overwritten.
        let _index_lock = acquire_index_exclusive_lock(root_dir)?;
        let mut guard = index.lock().unwrap_or_else(PoisonError::into_inner);
        let mut candidate = reload_index_for_write(root_dir)?;
        let matches_removed = candidate.assets.get(id).is_some_and(|current| {
            current.dir_rel_path == asset.dir_rel_path
                && current.external_path == asset.external_path
        });
        let removed_entry = if matches_removed {
            let entry = candidate.assets.remove(id);
            save_index(root_dir, &candidate)?;
            entry
        } else {
            None
        };
        *guard = candidate;
        removed_entry
    } else {
        None
    };

    if !deactivated && let Some(deactivate) = deactivator {
        deactivate();
    }

    let staging_dir = asset_staging_dir(root_dir, id);
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    Ok(removed.is_some())
}

async fn verify_and_activate_installed_match(
    root_dir: &Path,
    index: &Arc<Mutex<StoreIndex>>,
    asset_lock: &Arc<Mutex<()>>,
    entry: &AssetManifestEntry,
    hooks: &InstallHooks,
) -> Result<Option<InstalledAsset>, AssetStoreError> {
    if hooks.validator.is_none() && hooks.activator.is_none() {
        return Ok(installed_matching_entry_from(index, root_dir, entry));
    }
    let root_dir = root_dir.to_path_buf();
    let index = Arc::clone(index);
    let asset_lock = Arc::clone(asset_lock);
    let entry_id = entry.id.clone();
    let entry = entry.clone();
    let validator = hooks.validator.clone();
    let activator = hooks.activator.clone();
    let rollback = hooks.rollback.clone();

    tokio::task::spawn_blocking(move || -> Result<Option<InstalledAsset>, AssetStoreError> {
        let _guard = asset_lock.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(installed) = installed_matching_entry_from(&index, &root_dir, &entry) else {
            return Ok(None);
        };
        if let Some(validate_fn) = validator
            && validate_fn(&installed.dir_path(), &entry).is_err()
        {
            // Installed copy on disk is damaged: evict it so the caller downloads a clean copy.
            // Propagate eviction errors rather than looping forever against a non-deletable path.
            remove_asset_locked(&root_dir, &index, &entry.id, None)?;
            return Ok(None);
        }
        if let Some(activate_fn) = activator
            && let Err(detail) = activate_fn(&installed)
        {
            if let Some(rollback_fn) = rollback {
                rollback_fn(None);
            }
            return Err(AssetStoreError::ValidationFailed {
                id: entry.id.clone(),
                detail,
            });
        }
        Ok(Some(installed))
    })
    .await
    .map_err(|err| AssetStoreError::ValidationFailed {
        id: entry_id,
        detail: format!("installed asset activation task panicked: {err}"),
    })?
}

struct StoreFileLock(File);

impl Drop for StoreFileLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn open_lock_file(root_dir: &Path, filename: &str) -> io::Result<File> {
    fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(root_dir.join(filename))
}

fn try_acquire_store_exclusive_lock(root_dir: &Path) -> Option<StoreFileLock> {
    let file = match open_lock_file(root_dir, STORE_LOCK_FILENAME) {
        Ok(file) => file,
        Err(err) => {
            eprintln!(
                "asset-store: failed to open store lock at {} (skipping orphan sweep): {err}",
                root_dir.join(STORE_LOCK_FILENAME).display()
            );
            return None;
        }
    };
    match file.try_lock() {
        Ok(()) => Some(StoreFileLock(file)),
        Err(fs::TryLockError::WouldBlock) => None,
        Err(fs::TryLockError::Error(err)) => {
            eprintln!(
                "asset-store: failed to lock {} (skipping orphan sweep): {err}",
                root_dir.join(STORE_LOCK_FILENAME).display()
            );
            None
        }
    }
}

fn acquire_store_shared_lock(root_dir: &Path) -> Result<StoreFileLock, AssetStoreError> {
    let file = open_lock_file(root_dir, STORE_LOCK_FILENAME)?;
    file.lock_shared()?;
    Ok(StoreFileLock(file))
}

fn acquire_index_exclusive_lock(root_dir: &Path) -> Result<StoreFileLock, AssetStoreError> {
    let file = open_lock_file(root_dir, INDEX_LOCK_FILENAME)?;
    file.lock()?;
    Ok(StoreFileLock(file))
}

fn reload_index_for_write(root_dir: &Path) -> Result<StoreIndex, AssetStoreError> {
    let path = root_dir.join(INDEX_FILENAME);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(StoreIndex::default());
        }
        Err(err) => return Err(AssetStoreError::Io(err)),
    };
    serde_json::from_slice::<StoreIndex>(&bytes).map_err(|err| AssetStoreError::InvalidManifest {
        reason: format!("corrupt store index at {}: {err}", path.display()),
    })
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let mut cur = path;
    let mut suffix = Vec::new();
    while let Some(name) = cur.file_name() {
        suffix.push(name.to_os_string());
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                if let Ok(mut canon) = fs::canonicalize(parent) {
                    for part in suffix.into_iter().rev() {
                        canon.push(part);
                    }
                    return canon;
                }
                cur = parent;
            }
            _ => break,
        }
    }
    path.to_path_buf()
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let a = canonicalize_best_effort(a);
    let b = canonicalize_best_effort(b);
    a.starts_with(&b) || b.starts_with(&a)
}

fn ensure_materialized_outside_managed_dirs(
    root_dir: &Path,
    asset_id: &str,
    materialized_dir: &Path,
) -> Result<(), AssetStoreError> {
    let blobs_root = root_dir.join(BLOBS_DIRNAME);
    let staging_root = root_dir.join(STAGING_DIRNAME);
    if paths_overlap(materialized_dir, &blobs_root)
        || paths_overlap(materialized_dir, &staging_root)
    {
        return Err(AssetStoreError::ValidationFailed {
            id: asset_id.to_owned(),
            detail: format!(
                "materialized asset directory '{}' must not overlap store-managed blobs or staging directories",
                materialized_dir.display()
            ),
        });
    }
    Ok(())
}

struct LoadedIndex {
    index: StoreIndex,
    can_sweep_orphans: bool,
}

fn has_corrupt_index_backup(root_dir: &Path) -> bool {
    let prefix = format!("{INDEX_FILENAME}.corrupt-");
    let Ok(entries) = fs::read_dir(root_dir) else {
        // Conservatively skip orphan sweeping if the store root cannot be listed.
        return true;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            // Conservatively skip orphan sweeping if any directory entry cannot be enumerated.
            return true;
        };
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            return true;
        }
    }
    false
}

fn sweep_orphaned_blob_dirs(root_dir: &Path, index: &StoreIndex) {
    let blobs_root = root_dir.join(BLOBS_DIRNAME);
    let Ok(meta) = fs::symlink_metadata(&blobs_root) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }

    let referenced: HashSet<String> = index
        .assets
        .values()
        .filter(|asset| asset.external_path.is_none() && !asset.dir_rel_path.is_empty())
        .map(|asset| asset.dir_rel_path.replace('\\', "/"))
        .collect();
    let protected_external_paths: Vec<PathBuf> = index
        .assets
        .values()
        .filter_map(|asset| asset.external_path.as_deref().map(canonicalize_best_effort))
        .collect();

    let Ok(id_dirs) = fs::read_dir(&blobs_root) else {
        return;
    };
    for id_entry in id_dirs {
        let id_entry = match id_entry {
            Ok(entry) => entry,
            Err(err) => {
                eprintln!(
                    "asset-store: failed to enumerate blobs root {} during orphan sweep: {err}",
                    blobs_root.display()
                );
                continue;
            }
        };
        let Ok(id_ft) = id_entry.file_type() else {
            continue;
        };
        if !id_ft.is_dir() {
            continue;
        }
        let Some(id_name) = id_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(blob_dirs) = fs::read_dir(id_entry.path()) else {
            continue;
        };
        for blob_entry in blob_dirs {
            let blob_entry = match blob_entry {
                Ok(entry) => entry,
                Err(err) => {
                    eprintln!(
                        "asset-store: failed to enumerate {} during orphan sweep: {err}",
                        id_entry.path().display()
                    );
                    continue;
                }
            };
            let Ok(blob_ft) = blob_entry.file_type() else {
                continue;
            };
            if !blob_ft.is_dir() {
                continue;
            }
            let Some(blob_name) = blob_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let rel = format!("{BLOBS_DIRNAME}/{id_name}/{blob_name}");
            let blob_path = blob_entry.path();
            let overlaps_external = protected_external_paths
                .iter()
                .any(|ext| paths_overlap(&blob_path, ext));
            if !referenced.contains(&rel)
                && !overlaps_external
                && let Err(err) = fs::remove_dir_all(&blob_path)
            {
                eprintln!(
                    "asset-store: failed to sweep orphaned blob directory {} (will retry on next open): {err}",
                    blob_path.display()
                );
            }
        }
        let _ = fs::remove_dir(id_entry.path());
    }
}

fn load_index(root_dir: &Path) -> Result<LoadedIndex, AssetStoreError> {
    let path = root_dir.join(INDEX_FILENAME);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(LoadedIndex {
                index: StoreIndex::default(),
                can_sweep_orphans: false,
            });
        }
        Err(err) => return Err(AssetStoreError::Io(err)),
    };
    match serde_json::from_slice::<StoreIndex>(&bytes) {
        Ok(index) => Ok(LoadedIndex {
            index,
            can_sweep_orphans: !has_corrupt_index_backup(root_dir),
        }),
        Err(parse_err) => {
            // Preserve the corrupt index file rather than silently overwriting it on the next
            // install. If backup fails, propagate the error instead of discarding metadata.
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let backup_path = root_dir.join(format!("{INDEX_FILENAME}.corrupt-{nanos}"));
            fs::rename(&path, &backup_path).map_err(|rename_err| {
                AssetStoreError::InvalidManifest {
                    reason: format!(
                        "corrupt store index ({parse_err}) could not be backed up: {rename_err}"
                    ),
                }
            })?;
            eprintln!(
                "asset-store: corrupt store index at {} ({parse_err}); backed up to {}",
                path.display(),
                backup_path.display()
            );
            Ok(LoadedIndex {
                index: StoreIndex::default(),
                can_sweep_orphans: false,
            })
        }
    }
}

fn save_index(root_dir: &Path, index: &StoreIndex) -> Result<(), AssetStoreError> {
    let json =
        serde_json::to_vec_pretty(index).map_err(|err| AssetStoreError::InvalidManifest {
            reason: format!("failed to serialize store index: {err}"),
        })?;
    atomic_write_file(&root_dir.join(INDEX_FILENAME), &json)
}

/// Atomically write `contents` to `path` via a sibling temporary file, `sync_all()`, and replace.
pub fn atomic_write_file(path: &Path, contents: &[u8]) -> Result<(), AssetStoreError> {
    let parent = path
        .parent()
        .ok_or_else(|| AssetStoreError::Io(io::Error::other("path has no parent directory")))?;
    fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(contents)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

fn is_retryable_stale_cache_error(err: &AssetStoreError) -> bool {
    matches!(
        err,
        AssetStoreError::HttpStatus { status: 404, .. }
            | AssetStoreError::SizeMismatch { .. }
            | AssetStoreError::ChecksumMismatch { .. }
            | AssetStoreError::PayloadTooLarge { .. }
    )
}

fn file_len_or_zero(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn directory_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            total = total.saturating_add(directory_size_bytes(&path));
        } else if file_type.is_file() {
            total = total.saturating_add(file_len_or_zero(&path));
        }
    }
    total
}

/// Utility helper used by callers checking URL validity before constructing a store config.
pub fn resolve_manifest_entry_url(
    entry: &AssetManifestEntry,
    base_url: Option<&Url>,
    allow_insecure_http: bool,
) -> Result<Url, AssetStoreError> {
    resolve_and_validate_url(&entry.url, base_url, allow_insecure_http)
}
