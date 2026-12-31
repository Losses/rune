use std::{
    collections::HashMap,
    fs,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, OnceLock, Weak},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, ensure};
use database::{
    actions::{
        history::{CosmosNearbyIndex, CosmosPreviewCache},
        mixes::ensure_builtin_semantic_stations,
    },
    connection::{MainDbConnection, RecommendationDbConnection, StorageMode, check_storage_mode},
    credentials::{CredentialRef, CredentialStore},
    error::ExpectedError,
    library_registry::{
        CatalogPlacement, DbPlacement, FsAdapter, LibraryAccess, LibraryRecord, LibraryRegistry,
    },
    sync::LibrarySyncStore,
};
use fsio::{FsIo, OpenDalConfig};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use sync_orm::causal_store::CommitPermit;
use tokio::{
    runtime::Handle,
    sync::{Mutex, Notify, RwLock, watch},
    task,
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    request_error::ExpectedRequestError,
    server::sync::downloads::DownloadRuleState,
    utils::{
        initialize_databases, initialize_library_replica, initialize_opendal_databases,
        readings::ReadingRefresh,
    },
};
use anyhow::Error;
use tokio::time as tokio_time;

const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
static POOLS: OnceLock<StdMutex<HashMap<PathBuf, Weak<LibraryPool>>>> = OnceLock::new();

/// The folder the user chose for a library on this device is not there: unplugged, moved or
/// deleted. The library is not opened, since opening would create an empty one in its place.
#[derive(Debug, thiserror::Error)]
#[error("Media folder is missing: {0}")]
pub struct MediaFolderMissing(pub String);

impl MediaFolderMissing {
    /// The folder of `record`'s library, when it is one the user chose and it is not a
    /// directory. A replica keeps its files in the app's own folder, which is made on first
    /// use, and an Android document tree is not a path to look up.
    ///
    /// Returns `Err` when the folder metadata cannot be read due to `PermissionDenied`,
    /// preserving the underlying OS error instead of misclassifying it as a missing folder.
    pub fn of(record: &LibraryRecord) -> Result<Option<Self>> {
        let folder = match record.catalog {
            CatalogPlacement::InMediaRoot | CatalogPlacement::Redirected(_) => {
                let Some(folder) = record.local_folder_path() else {
                    return Ok(None);
                };
                folder
            }
            CatalogPlacement::None
            | CatalogPlacement::InShare(_)
            | CatalogPlacement::ConfigReplica => return Ok(None),
        };
        if folder.starts_with("content://") {
            return Ok(None);
        }
        match fs::metadata(folder) {
            Ok(metadata) if metadata.is_dir() => Ok(None),
            Ok(_) => Ok(Some(Self(folder.to_owned()))),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                Err(Error::new(error).context(format!(
                    "Permission denied accessing media folder: {folder}"
                )))
            }
            Err(_) => Ok(Some(Self(folder.to_owned()))),
        }
    }

    pub async fn of_async(record: &LibraryRecord) -> Result<Option<Self>> {
        let record = record.clone();
        tokio::task::spawn_blocking(move || Self::of(&record))
            .await
            .context("media folder check task failed")?
    }
}

/// Connections and storage belonging to one library. Keep a handle alive while using them.
#[derive(Clone)]
pub struct LibraryResources {
    pub library_id: Uuid,
    pub display_name: String,
    pub main_db: Arc<MainDbConnection>,
    pub library_sync: LibrarySyncStore,
    pub recommend_db: Arc<RecommendationDbConnection>,
    pub fsio: Arc<FsIo>,
    pub media_root: String,
    pub descriptor: LibraryRecord,
}

impl LibraryResources {
    /// Task requests carry the local folder selected by the user.
    pub fn fs_path(&self, name: &str) -> String {
        name.to_owned()
    }
}

// A reopened library gets a new snapshot even when its ID has not changed.
// The cache owns neither a database connection nor a lease on the library.
#[derive(Default)]
pub(crate) struct CosmosSnapshot {
    pub(crate) nearby: Mutex<Option<Arc<CosmosNearbyIndex>>>,
    pub(crate) preview: CosmosPreviewCache,
}

struct Entry {
    resources: Arc<LibraryResources>,
    download_rules: Arc<Mutex<DownloadRuleState>>,
    cosmos: Arc<CosmosSnapshot>,
    readings: Arc<ReadingRefresh>,
    ui_users: usize,
    last_released: Arc<StdMutex<Instant>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvictReason {
    Moved,
    Released,
}

#[derive(Clone)]
enum SharedOpenOutcome {
    Opened(LibraryHandle),
    MovedEvicted,
    Failed(Arc<Error>),
}

#[derive(Debug)]
struct SharedInitError(Arc<Error>);

impl std::fmt::Display for SharedInitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Library initialization failed")
    }
}

impl std::error::Error for SharedInitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some((*self.0).as_ref())
    }
}

enum InFlightOp {
    Opening {
        epoch: u64,
        media_root: PathBuf,
        rx: watch::Receiver<Option<SharedOpenOutcome>>,
    },
    Closing {
        epoch: u64,
        media_root: PathBuf,
        rx: watch::Receiver<bool>,
    },
}

#[derive(Default)]
struct InFlightState {
    ops: HashMap<Uuid, InFlightOp>,
    evicted_epoch: HashMap<Uuid, (u64, EvictReason)>,
    next_epoch: u64,
}

impl InFlightState {
    fn next_epoch(&mut self) -> u64 {
        self.next_epoch = self.next_epoch.wrapping_add(1);
        if self.next_epoch == 0 {
            self.next_epoch = 1;
        }
        self.next_epoch
    }

    fn bump_evicted(&mut self, library_id: Uuid, reason: EvictReason) {
        let epoch = self.next_epoch();
        let merged_reason = match self.evicted_epoch.get(&library_id) {
            Some((_, EvictReason::Released)) => EvictReason::Released,
            _ => reason,
        };
        self.evicted_epoch
            .insert(library_id, (epoch, merged_reason));
    }

    fn evicted_reason(&self, library_id: Uuid, epoch: u64) -> Option<EvictReason> {
        self.evicted_epoch
            .get(&library_id)
            .and_then(|(evicted, reason)| (*evicted > epoch).then_some(*reason))
    }

    fn is_evicted(&self, library_id: Uuid, epoch: u64) -> bool {
        self.evicted_reason(library_id, epoch).is_some()
    }
}

struct OpenOpGuard {
    in_flight: Arc<StdMutex<InFlightState>>,
    library_id: Uuid,
    epoch: u64,
    tx: Option<watch::Sender<Option<SharedOpenOutcome>>>,
}

impl OpenOpGuard {
    fn finish_locked(&mut self, state: &mut InFlightState, result: SharedOpenOutcome) {
        if let Some(tx) = self.tx.take() {
            if matches!(
                state.ops.get(&self.library_id),
                Some(InFlightOp::Opening { epoch, .. }) if *epoch == self.epoch
            ) {
                state.ops.remove(&self.library_id);
            }
            if !state.ops.contains_key(&self.library_id) {
                state.evicted_epoch.remove(&self.library_id);
            }
            let _ = tx.send(Some(result));
        }
    }

    fn finish(&mut self, result: SharedOpenOutcome) {
        if self.tx.is_some() {
            let in_flight = Arc::clone(&self.in_flight);
            let mut state = in_flight.lock().unwrap_or_else(|e| e.into_inner());
            self.finish_locked(&mut state, result);
        }
    }
}

impl Drop for OpenOpGuard {
    fn drop(&mut self) {
        if self.tx.is_some() {
            let in_flight = Arc::clone(&self.in_flight);
            let mut state = in_flight.lock().unwrap_or_else(|e| e.into_inner());
            self.finish_locked(
                &mut state,
                SharedOpenOutcome::Failed(Arc::new(anyhow::anyhow!(
                    "Library initialization task exited unexpectedly"
                ))),
            );
        }
    }
}

struct CloseOpGuard {
    in_flight: Arc<StdMutex<InFlightState>>,
    library_id: Uuid,
    epoch: u64,
    tx: Option<watch::Sender<bool>>,
}

impl CloseOpGuard {
    fn finish_locked(&mut self, state: &mut InFlightState) {
        if let Some(tx) = self.tx.take() {
            if matches!(
                state.ops.get(&self.library_id),
                Some(InFlightOp::Closing { epoch, .. }) if *epoch == self.epoch
            ) {
                state.ops.remove(&self.library_id);
            }
            if !state.ops.contains_key(&self.library_id) {
                state.evicted_epoch.remove(&self.library_id);
            }
            let _ = tx.send(true);
        }
    }

    fn finish(&mut self) {
        if self.tx.is_some() {
            let in_flight = Arc::clone(&self.in_flight);
            let mut state = in_flight.lock().unwrap_or_else(|e| e.into_inner());
            self.finish_locked(&mut state);
        }
    }
}

impl Drop for CloseOpGuard {
    fn drop(&mut self) {
        self.finish();
    }
}

#[derive(Clone, Copy)]
enum LibraryUse {
    Request,
    Background,
}

#[derive(Clone)]
struct PoolHandle(Arc<LibraryPool>);

impl Drop for PoolHandle {
    fn drop(&mut self) {
        self.0.idle_notify.notify_one();
    }
}

/// A lease which prevents idle closure until all its clones have been dropped.
#[derive(Clone)]
pub struct LibraryHandle {
    resources: Arc<LibraryResources>,
    /// The pool's own resources when `resources` is one request's copy of them, which keeps
    /// the library counted as in use.
    pooled: Option<Arc<LibraryResources>>,
    pub(crate) download_rules: Arc<Mutex<DownloadRuleState>>,
    pub(crate) cosmos: Arc<CosmosSnapshot>,
    pub(crate) readings: Arc<ReadingRefresh>,
    last_released: Arc<StdMutex<Instant>>,
    library_use: LibraryUse,
    /// Dropped last so `resources` and `pooled` release their strong counts before waking the
    /// idle reaper.
    pool: PoolHandle,
}

impl LibraryHandle {
    /// The node-level pool owning this connection.
    pub fn pool(&self) -> Arc<LibraryPool> {
        self.pool.0.clone()
    }

    fn with_use(mut self, library_use: LibraryUse) -> Self {
        self.library_use = library_use;
        self
    }

    /// The same library for one request whose writes need `permit`: each write through its
    /// sync store confirms the permit once it holds the library's write lock. The library
    /// stays in use while the handle lives, as with the handle it is made from.
    pub(crate) fn with_commit_permit(&self, permit: Arc<dyn CommitPermit>) -> Self {
        Self {
            resources: Arc::new(LibraryResources {
                library_sync: self.resources.library_sync.with_commit_permit(permit),
                ..LibraryResources::clone(&self.resources)
            }),
            pooled: Some(
                self.pooled
                    .clone()
                    .unwrap_or_else(|| self.resources.clone()),
            ),
            download_rules: self.download_rules.clone(),
            cosmos: self.cosmos.clone(),
            readings: self.readings.clone(),
            last_released: self.last_released.clone(),
            library_use: self.library_use,
            pool: self.pool.clone(),
        }
    }
}

impl Deref for LibraryHandle {
    type Target = LibraryResources;

    fn deref(&self) -> &Self::Target {
        &self.resources
    }
}

impl Drop for LibraryHandle {
    fn drop(&mut self) {
        match self.library_use {
            LibraryUse::Request => {
                *self.last_released.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            }
            LibraryUse::Background => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RegistryFileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl RegistryFileStamp {
    fn of(config_dir: &Path) -> Option<Self> {
        let meta = fs::metadata(config_dir.join("libraries.json")).ok()?;
        Some(Self {
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }
}

struct CachedRegistry {
    stamp: Option<RegistryFileStamp>,
    generation: u64,
    registry: Arc<LibraryRegistry>,
}

/// RAII guard tracking an active scan for a library. Dropping the final guard
/// wakes any share sync worker waiting on [`LibraryPool::scan_finished_notify`].
pub struct ScanGuard {
    pool: Arc<LibraryPool>,
    library_id: Uuid,
}

impl Drop for ScanGuard {
    fn drop(&mut self) {
        let finished = {
            let mut scans = self
                .pool
                .active_scans
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match scans.get_mut(&self.library_id) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                Some(_) => {
                    scans.remove(&self.library_id);
                    true
                }
                None => false,
            }
        };
        if finished {
            self.pool.scan_finished.notify_one();
        }
    }
}

/// Called with a library that was just opened, which it may keep open for a while.
pub(crate) type OpenedHook = Arc<dyn Fn(LibraryHandle) + Send + Sync>;

/// One connection manager per node configuration, shared across library switches.
pub struct LibraryPool {
    config_dir: PathBuf,
    db_path: PathBuf,
    node_id: String,
    credentials: Option<Arc<CredentialStore>>,
    idle_timeout: Duration,
    entries: Arc<Mutex<HashMap<Uuid, Entry>>>,
    in_flight: Arc<StdMutex<InFlightState>>,
    idle_notify: Arc<Notify>,
    library_opened: Arc<Notify>,
    active_scans: StdMutex<HashMap<Uuid, usize>>,
    scan_finished: Arc<Notify>,
    opened_hook: StdMutex<Option<OpenedHook>>,
    registry_cache: Arc<RwLock<Option<CachedRegistry>>>,
    registry_changes_tx: watch::Sender<u64>,
    shutdown: CancellationToken,
}

impl Drop for LibraryPool {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

impl LibraryPool {
    pub(crate) fn db_root(&self) -> &Path {
        &self.db_path
    }

    async fn opendal_secret(
        &self,
        credential: CredentialRef,
        expected_username: &str,
    ) -> Result<String> {
        let unavailable = || ExpectedRequestError::Unavailable {
            what: "OpenDAL credentials",
        };
        let credentials = self.credentials.as_ref().ok_or_else(unavailable)?;
        let credential = credentials
            .get(credential)
            .await
            .map_err(|error| Error::new(unavailable()).context(format!("{error:#}")))?;
        if credential.username != expected_username {
            return Err(Error::new(unavailable())
                .context("Stored credential username does not match expected OpenDAL account"));
        }
        String::from_utf8(credential.secret.as_bytes().to_vec())
            .map_err(|error| Error::new(unavailable()).context(format!("{error:#}")))
    }

    /// Get this node's process-wide pool, with a five-minute idle timeout.
    pub fn new(config_dir: &Path, db_path: &Path, node_id: &str) -> Result<Arc<Self>> {
        Self::with_idle_timeout(config_dir, db_path, node_id, DEFAULT_IDLE_TIMEOUT)
    }

    pub fn new_with_credentials(
        config_dir: &Path,
        db_path: &Path,
        node_id: &str,
        credentials: Arc<CredentialStore>,
    ) -> Result<Arc<Self>> {
        Self::with_idle_timeout_inner(
            config_dir,
            db_path,
            node_id,
            DEFAULT_IDLE_TIMEOUT,
            Some(credentials),
        )
    }

    /// Configure the idle timeout when first creating a node's pool.
    pub fn with_idle_timeout(
        config_dir: &Path,
        db_path: &Path,
        node_id: &str,
        idle_timeout: Duration,
    ) -> Result<Arc<Self>> {
        Self::with_idle_timeout_inner(config_dir, db_path, node_id, idle_timeout, None)
    }

    pub fn with_idle_timeout_and_credentials(
        config_dir: &Path,
        db_path: &Path,
        node_id: &str,
        idle_timeout: Duration,
        credentials: Arc<CredentialStore>,
    ) -> Result<Arc<Self>> {
        Self::with_idle_timeout_inner(
            config_dir,
            db_path,
            node_id,
            idle_timeout,
            Some(credentials),
        )
    }

    fn with_idle_timeout_inner(
        config_dir: &Path,
        db_path: &Path,
        node_id: &str,
        idle_timeout: Duration,
        credentials: Option<Arc<CredentialStore>>,
    ) -> Result<Arc<Self>> {
        fs::create_dir_all(config_dir).context("Failed to create node configuration directory")?;
        let config_dir = dunce::canonicalize(config_dir)?;
        fs::create_dir_all(db_path).context("Failed to create database directory")?;
        let db_path = dunce::canonicalize(db_path)?;
        let mut pools = POOLS
            .get_or_init(StdMutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(pool) = pools.get(&config_dir).and_then(Weak::upgrade) {
            ensure!(
                pool.node_id == node_id && pool.db_path == db_path,
                "Node pool configuration changed"
            );
            return Ok(pool);
        }
        let (registry_changes_tx, _) = watch::channel(0u64);
        let pool = Arc::new(Self {
            config_dir: config_dir.clone(),
            db_path,
            node_id: node_id.to_owned(),
            credentials,
            idle_timeout,
            entries: Arc::new(Mutex::new(HashMap::new())),
            in_flight: Arc::new(StdMutex::new(InFlightState::default())),
            idle_notify: Arc::new(Notify::new()),
            library_opened: Arc::new(Notify::new()),
            active_scans: StdMutex::new(HashMap::new()),
            scan_finished: Arc::new(Notify::new()),
            opened_hook: StdMutex::default(),
            registry_cache: Arc::new(RwLock::new(None)),
            registry_changes_tx,
            shutdown: CancellationToken::new(),
        });
        pools.insert(config_dir, Arc::downgrade(&pool));
        let weak = Arc::downgrade(&pool);
        let notify = Arc::clone(&pool.idle_notify);
        let shutdown = pool.shutdown.clone();
        tokio::spawn(async move {
            loop {
                let notified = notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();

                let next_deadline = {
                    let Some(pool) = weak.upgrade() else { return };
                    pool.next_idle_deadline().await
                };

                match next_deadline {
                    Some(deadline) => {
                        let min_delay = idle_timeout.min(Duration::from_millis(50));
                        let wake_at = deadline.max(Instant::now() + min_delay);
                        tokio::select! {
                            _ = tokio_time::sleep_until(wake_at) => {
                                let Some(pool) = weak.upgrade() else { return };
                                if let Err(error) = pool.close_idle().await {
                                    log::warn!("Could not close an idle library: {error:#}");
                                    tokio::select! {
                                        _ = tokio_time::sleep(Duration::from_secs(1)) => {}
                                        _ = shutdown.cancelled() => return,
                                    }
                                }
                            }
                            _ = shutdown.cancelled() => return,
                        }
                    }
                    None => {
                        tokio::select! {
                            _ = notified => {}
                            _ = shutdown.cancelled() => return,
                        }
                    }
                }
            }
        });
        Ok(pool)
    }

    fn handle(self: &Arc<Self>, entry: &Entry) -> LibraryHandle {
        self.handle_with_use(entry, LibraryUse::Request)
    }

    fn handle_with_use(self: &Arc<Self>, entry: &Entry, library_use: LibraryUse) -> LibraryHandle {
        LibraryHandle {
            resources: entry.resources.clone(),
            pooled: None,
            download_rules: entry.download_rules.clone(),
            cosmos: entry.cosmos.clone(),
            readings: entry.readings.clone(),
            last_released: entry.last_released.clone(),
            library_use,
            pool: PoolHandle(self.clone()),
        }
    }

    /// Returns a cached snapshot of this node's `LibraryRegistry`, reloading it on a
    /// blocking worker thread only when `libraries.json` changes or `invalidate_registry()`
    /// has been called.
    pub async fn registry(&self) -> Result<Arc<LibraryRegistry>> {
        let generation = *self.registry_changes_tx.borrow();
        let stamp = RegistryFileStamp::of(&self.config_dir);
        if let Some(cached) = self.registry_cache.read().await.as_ref()
            && cached.generation == generation
            && cached.stamp == stamp
        {
            return Ok(Arc::clone(&cached.registry));
        }
        let config_dir = self.config_dir.clone();
        let loaded = task::spawn_blocking(move || LibraryRegistry::load(&config_dir))
            .await
            .context("Library registry loader task failed")??;
        let registry = Arc::new(loaded);
        *self.registry_cache.write().await = Some(CachedRegistry {
            stamp,
            generation,
            registry: Arc::clone(&registry),
        });
        Ok(registry)
    }

    /// Marks the cached `LibraryRegistry` stale and notifies background watchers.
    pub fn invalidate_registry(&self) {
        self.registry_changes_tx.send_modify(|generation| {
            *generation = generation.wrapping_add(1);
        });
    }

    /// Subscribes to registry invalidation notifications.
    pub fn subscribe_registry_changes(&self) -> watch::Receiver<u64> {
        self.registry_changes_tx.subscribe()
    }

    /// Notifier woken whenever a library connection is opened in this pool.
    pub fn library_opened_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.library_opened)
    }

    /// Marks `library_id` as actively scanning until the returned guard is dropped.
    /// Nested calls increment a reference count; dropping the final guard wakes any
    /// listeners returned by [`Self::scan_finished_notify`].
    pub fn begin_scan(self: &Arc<Self>, library_id: Uuid) -> ScanGuard {
        let mut scans = self.active_scans.lock().unwrap_or_else(|e| e.into_inner());
        *scans.entry(library_id).or_insert(0) += 1;
        ScanGuard {
            pool: Arc::clone(self),
            library_id,
        }
    }

    /// Returns whether at least one scan is currently active for `library_id`.
    pub fn is_scanning(&self, library_id: Uuid) -> bool {
        self.active_scans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&library_id)
            .copied()
            .unwrap_or(0)
            > 0
    }

    /// Notifier woken whenever the final active scan guard for a library is dropped.
    pub fn scan_finished_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.scan_finished)
    }

    /// Have `hook` called with every library opened from now on. The handle it gets does not
    /// count as user activity.
    pub(crate) fn set_opened_hook(&self, hook: OpenedHook) {
        *self.opened_hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    /// The libraries this node serves: every catalog in the registry, and any library
    /// registered by the UI.
    pub async fn served_library_ids(&self) -> Result<Vec<Uuid>> {
        let mut ids: Vec<_> = self
            .registry()
            .await?
            .catalogs()
            .filter_map(LibraryRecord::catalog_library_id)
            .collect();
        for (id, entry) in self.entries.lock().await.iter() {
            if entry.ui_users > 0 && !ids.contains(id) {
                ids.push(*id);
            }
        }
        Ok(ids)
    }

    /// The libraries open in the UI.
    pub async fn ui_library_ids(&self) -> Vec<Uuid> {
        self.entries
            .lock()
            .await
            .iter()
            .filter(|(_, entry)| entry.ui_users > 0)
            .map(|(id, _)| *id)
            .collect()
    }

    /// A handle for background work on a library that is already open, which does not count
    /// as user activity. Never opens a library.
    pub async fn acquire_open_background(
        self: &Arc<Self>,
        library_id: Uuid,
    ) -> Option<LibraryHandle> {
        self.entries
            .lock()
            .await
            .get(&library_id)
            .map(|entry| self.handle_with_use(entry, LibraryUse::Background))
    }

    /// Resolve the current serving policy before acquiring a connection.
    pub async fn acquire_served(
        self: &Arc<Self>,
        library_id: Uuid,
    ) -> Result<Option<LibraryHandle>> {
        self.acquire_served_with_use(library_id, LibraryUse::Request)
            .await
    }

    /// Acquire a served library for background work without counting the pass as user activity.
    pub async fn acquire_served_background(
        self: &Arc<Self>,
        library_id: Uuid,
    ) -> Result<Option<LibraryHandle>> {
        self.acquire_served_with_use(library_id, LibraryUse::Background)
            .await
    }

    /// A served library is every catalog in the registry plus any library the UI holds
    /// open. The record is fetched once and passed down, so acquiring does not read the
    /// registry a second time in the same call path.
    async fn acquire_served_with_use(
        self: &Arc<Self>,
        library_id: Uuid,
        library_use: LibraryUse,
    ) -> Result<Option<LibraryHandle>> {
        // A library the UI holds open is served without reading the registry at all.
        if self
            .entries
            .lock()
            .await
            .get(&library_id)
            .is_some_and(|entry| entry.ui_users > 0)
        {
            return self
                .acquire_with_use(library_id, library_use)
                .await
                .map(Some);
        }
        let descriptor = self.registry().await?.catalog(library_id).ok().cloned();
        let Some(descriptor) = descriptor else {
            return Ok(None);
        };
        self.acquire_with_descriptor(library_id, library_use, Some(descriptor))
            .await
            .map(Some)
    }

    /// Acquire an existing connection or open the registered library once.
    pub async fn acquire(self: &Arc<Self>, library_id: Uuid) -> Result<LibraryHandle> {
        self.acquire_with_use(library_id, LibraryUse::Request).await
    }

    /// Acquire a library for one background pass without refreshing the UI idle clock.
    pub async fn acquire_background(self: &Arc<Self>, library_id: Uuid) -> Result<LibraryHandle> {
        self.acquire_with_use(library_id, LibraryUse::Background)
            .await
    }

    async fn acquire_with_use(
        self: &Arc<Self>,
        library_id: Uuid,
        library_use: LibraryUse,
    ) -> Result<LibraryHandle> {
        self.acquire_with_descriptor(library_id, library_use, None)
            .await
    }

    /// `descriptor` is a record this call path already fetched; `None` loads it on demand.
    async fn acquire_with_descriptor(
        self: &Arc<Self>,
        library_id: Uuid,
        library_use: LibraryUse,
        mut descriptor: Option<LibraryRecord>,
    ) -> Result<LibraryHandle> {
        enum AcquireAction {
            Ready(LibraryHandle),
            WaitOpen(watch::Receiver<Option<SharedOpenOutcome>>),
            WaitEvictedOpen(watch::Receiver<Option<SharedOpenOutcome>>),
            WaitClose(watch::Receiver<bool>),
            ResolveDescriptor,
            Spawn(u64, watch::Sender<Option<SharedOpenOutcome>>, LibraryRecord),
        }

        loop {
            let action = {
                // Lock ordering: always acquire `entries` before `in_flight`.
                // Neither lock is ever held across `.await`.
                let entries = self.entries.lock().await;
                if let Some(entry) = entries.get(&library_id) {
                    let descriptor = descriptor.as_ref().unwrap_or(&entry.resources.descriptor);
                    ensure!(
                        descriptor.access_level() != Some(LibraryAccess::NotShared),
                        "Library access revoked"
                    );
                    AcquireAction::Ready(self.handle_with_use(entry, library_use))
                } else {
                    let mut state = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                    match state.ops.get(&library_id) {
                        Some(InFlightOp::Opening { epoch, rx, .. }) => {
                            if state.is_evicted(library_id, *epoch) {
                                AcquireAction::WaitEvictedOpen(rx.clone())
                            } else {
                                AcquireAction::WaitOpen(rx.clone())
                            }
                        }
                        Some(InFlightOp::Closing { rx, .. }) => {
                            AcquireAction::WaitClose(rx.clone())
                        }
                        None => match descriptor.clone() {
                            None => AcquireAction::ResolveDescriptor,
                            Some(record) => {
                                let media_root = record
                                    .root(&self.config_dir)
                                    .context("Catalog has no storage root")?;
                                let epoch = state.next_epoch();
                                let (tx, rx) = watch::channel(None);
                                state.ops.insert(
                                    library_id,
                                    InFlightOp::Opening {
                                        epoch,
                                        media_root,
                                        rx,
                                    },
                                );
                                AcquireAction::Spawn(epoch, tx, record)
                            }
                        },
                    }
                }
            };

            match action {
                AcquireAction::Ready(handle) => return Ok(handle),
                AcquireAction::ResolveDescriptor => {
                    descriptor = Some(self.registry().await?.catalog(library_id)?.clone());
                }
                AcquireAction::WaitEvictedOpen(mut rx) => {
                    while rx.borrow_and_update().is_none() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                    descriptor = None;
                }
                AcquireAction::WaitClose(mut rx) => {
                    while !*rx.borrow_and_update() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                    descriptor = None;
                }
                AcquireAction::WaitOpen(mut rx) => {
                    let outcome = loop {
                        if let Some(outcome) = rx.borrow_and_update().clone() {
                            break outcome;
                        }
                        if rx.changed().await.is_err() {
                            break SharedOpenOutcome::Failed(Arc::new(anyhow::anyhow!(
                                "Library initialization task ended before reporting a result"
                            )));
                        }
                    };
                    match outcome {
                        SharedOpenOutcome::Opened(handle) => {
                            let descriptor = descriptor.as_ref().unwrap_or(&handle.descriptor);
                            ensure!(
                                descriptor.access_level() != Some(LibraryAccess::NotShared),
                                "Library access revoked"
                            );
                            return Ok(handle.with_use(library_use));
                        }
                        SharedOpenOutcome::MovedEvicted => {
                            descriptor = None;
                            continue;
                        }
                        SharedOpenOutcome::Failed(error) => {
                            return Err(Error::new(SharedInitError(error)));
                        }
                    }
                }
                AcquireAction::Spawn(epoch, tx, record) => {
                    // Keep initialization alive if this caller is cancelled while waiting for it.
                    // Dropping the future while migrations are in flight could leave SQLite
                    // executing statements without serialization for this library.
                    let pool = self.clone();
                    let in_flight = Arc::clone(&self.in_flight);
                    let outcome = tokio::spawn(async move {
                        let mut guard = OpenOpGuard {
                            in_flight,
                            library_id,
                            epoch,
                            tx: Some(tx),
                        };
                        match pool
                            .open_library_entry(
                                library_id,
                                library_use,
                                Some(record),
                                epoch,
                                &mut guard,
                            )
                            .await
                        {
                            Ok(outcome) => Ok(outcome),
                            Err(error) => {
                                let shared = Arc::new(error);
                                guard.finish(SharedOpenOutcome::Failed(Arc::clone(&shared)));
                                Err(Arc::try_unwrap(shared)
                                    .unwrap_or_else(|shared| Error::new(SharedInitError(shared))))
                            }
                        }
                    })
                    .await
                    .context("Library acquisition task failed")??;
                    match outcome {
                        SharedOpenOutcome::Opened(handle) => return Ok(handle),
                        SharedOpenOutcome::MovedEvicted => {
                            descriptor = None;
                            continue;
                        }
                        SharedOpenOutcome::Failed(error) => {
                            return Err(Arc::try_unwrap(error)
                                .unwrap_or_else(|shared| Error::new(SharedInitError(shared))));
                        }
                    }
                }
            }
        }
    }

    /// Acquire a library for a WebSocket request with request-boundary errors.
    pub async fn acquire_for_request(self: &Arc<Self>, library_id: Uuid) -> Result<LibraryHandle> {
        let descriptor = self
            .registry()
            .await
            .context("Could not read the library registry")?
            .catalog(library_id)
            .ok()
            .cloned();
        let Some(descriptor) = descriptor else {
            return Err(ExpectedError::NotFound { what: "library" }.into());
        };
        self.acquire_with_descriptor(library_id, LibraryUse::Request, Some(descriptor))
            .await
            .map_err(|error| {
                Error::new(ExpectedRequestError::Unavailable {
                    what: "addressed library",
                })
                .context(error)
            })
    }

    async fn open_library_entry(
        self: &Arc<Self>,
        library_id: Uuid,
        library_use: LibraryUse,
        descriptor: Option<LibraryRecord>,
        epoch: u64,
        guard: &mut OpenOpGuard,
    ) -> Result<SharedOpenOutcome> {
        let descriptor = match descriptor {
            Some(descriptor) => descriptor,
            None => self.registry().await?.catalog(library_id)?.clone(),
        };
        ensure!(
            descriptor.access_level() != Some(LibraryAccess::NotShared),
            "Library access revoked"
        );
        let root = descriptor
            .root(&self.config_dir)
            .context("Catalog has no storage root")?;
        let path = &root
            .to_str()
            .context("Library path is not UTF-8")?
            .to_owned();
        // Opening creates the database and the folders above it, so a folder that is unplugged
        // or was moved would come back as an empty library.
        if let Some(missing) = MediaFolderMissing::of_async(&descriptor).await? {
            return Err(missing.into());
        }
        let fsio = Arc::new(match descriptor.fs.first() {
            Some(FsAdapter::WebDav {
                endpoint,
                root,
                username,
                credential,
            }) => {
                let password = self.opendal_secret(*credential, username).await?;
                FsIo::new_opendal(
                    OpenDalConfig::WebDav {
                        endpoint: endpoint.clone(),
                        root: root.clone(),
                        username: username.clone(),
                        password,
                    },
                    Handle::current(),
                )?
            }
            Some(FsAdapter::S3 {
                endpoint,
                bucket,
                region,
                root,
                access_key_id,
                credential,
            }) => {
                let secret_access_key = self.opendal_secret(*credential, access_key_id).await?;
                FsIo::new_opendal(
                    OpenDalConfig::S3 {
                        endpoint: endpoint.clone(),
                        bucket: bucket.clone(),
                        region: region.clone(),
                        root: root.clone(),
                        access_key_id: access_key_id.clone(),
                        secret_access_key,
                    },
                    Handle::current(),
                )?
            }
            _ => {
                #[cfg(not(target_os = "android"))]
                {
                    FsIo::new()
                }
                #[cfg(target_os = "android")]
                {
                    FsIo::new(Path::new(".rune/.android-fs.db"), path)?
                }
            }
        });
        let mode = match descriptor
            .db_placement()
            .context("Catalog has no database placement")?
        {
            DbPlacement::Portable => StorageMode::Portable,
            DbPlacement::Redirected { storage_key } => StorageMode::Redirected(storage_key),
        };
        if !matches!(
            descriptor.fs.first(),
            Some(FsAdapter::WebDav { .. } | FsAdapter::S3 { .. })
        ) {
            let fsio_check = Arc::clone(&fsio);
            let path_check = path.clone();
            let actual_mode =
                task::spawn_blocking(move || check_storage_mode(&fsio_check, &path_check))
                    .await
                    .context("storage mode check task failed")??;
            ensure!(
                actual_mode == mode,
                "Library database placement disagrees with its descriptor"
            );
        }
        let databases = if matches!(
            descriptor.fs.first(),
            Some(FsAdapter::WebDav { .. } | FsAdapter::S3 { .. })
        ) {
            let DbPlacement::Redirected { storage_key } = descriptor
                .db_placement()
                .context("Catalog has no database placement")?
            else {
                anyhow::bail!("OpenDAL library has no redirected storage key");
            };
            initialize_opendal_databases(&self.db_path, storage_key, &self.node_id).await?
        } else {
            let db_path = self
                .db_path
                .to_str()
                .context("Database path is not UTF-8")?;
            initialize_databases(
                &fsio,
                path,
                Some(db_path),
                &self.node_id,
                descriptor.catalog == CatalogPlacement::ConfigReplica,
            )
            .await?
        };
        let library_sync = initialize_library_replica(
            &databases.main_db,
            &self.node_id,
            library_id,
            &self.config_dir,
        )
        .await?;
        if let Err(err) =
            ensure_builtin_semantic_stations(&databases.main_db, &library_sync.record_store()).await
        {
            log::warn!(
                "Failed to ensure built-in semantic stations for library {library_id}: {err:?}"
            );
        }
        let entry = Entry {
            resources: Arc::new(LibraryResources {
                library_id,
                display_name: descriptor
                    .display_name()
                    .context("Catalog has no app name")?,
                main_db: databases.main_db,
                recommend_db: databases.recommend_db,
                library_sync,
                fsio,
                media_root: path.clone(),
                descriptor,
            }),
            download_rules: Arc::default(),
            cosmos: Arc::default(),
            readings: Arc::default(),
            ui_users: 0,
            last_released: Arc::new(StdMutex::new(Instant::now())),
        };

        let (handle, hook, evicted_entry) = {
            let mut entries = self.entries.lock().await;
            let mut state = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(evict_reason) = state.evicted_reason(library_id, epoch) {
                let outcome = match evict_reason {
                    EvictReason::Moved => SharedOpenOutcome::MovedEvicted,
                    EvictReason::Released => SharedOpenOutcome::Failed(Arc::new(anyhow::anyhow!(
                        "Library was invalidated while opening"
                    ))),
                };
                guard.finish_locked(&mut state, outcome);
                let close_epoch = state.next_epoch();
                let (close_tx, close_rx) = watch::channel(false);
                state.ops.insert(
                    library_id,
                    InFlightOp::Closing {
                        epoch: close_epoch,
                        media_root: PathBuf::from(&entry.resources.media_root),
                        rx: close_rx,
                    },
                );
                let close_guard = CloseOpGuard {
                    in_flight: Arc::clone(&self.in_flight),
                    library_id,
                    epoch: close_epoch,
                    tx: Some(close_tx),
                };
                (None, None, Some((entry, close_guard, evict_reason)))
            } else {
                let handle = self.handle_with_use(&entry, library_use);
                let hook = self
                    .opened_hook
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .map(|hook| (hook, self.handle_with_use(&entry, LibraryUse::Background)));
                entries.insert(library_id, entry);
                self.library_opened.notify_waiters();
                guard.finish_locked(
                    &mut state,
                    SharedOpenOutcome::Opened(handle.clone().with_use(LibraryUse::Background)),
                );
                (Some(handle), hook, None)
            }
        };

        if let Some((evicted_entry, mut close_guard, evict_reason)) = evicted_entry {
            if let Err(error) = evicted_entry.resources.library_sync.clean_close().await {
                log::warn!(
                    "Could not cleanly close evicted library {library_id} sync store: {error:#}"
                );
            }
            if let Err(error) = checkpoint_wal(&evicted_entry.resources.main_db).await {
                log::warn!(
                    "Could not checkpoint evicted library {library_id} before closing: {error:#}"
                );
            }
            if let Err(error) = evicted_entry.resources.main_db.close_by_ref().await {
                log::warn!("Could not close evicted library {library_id} database: {error:#}");
            }
            drop(evicted_entry);
            close_guard.finish();
            return match evict_reason {
                EvictReason::Moved => Ok(SharedOpenOutcome::MovedEvicted),
                EvictReason::Released => anyhow::bail!("Library was invalidated while opening"),
            };
        }
        if let Some((hook, opened)) = hook {
            hook(opened);
        }
        handle
            .map(SharedOpenOutcome::Opened)
            .context("Library handle missing after open")
    }

    /// Open for the UI, reusing any connection already acquired in the background.
    pub async fn acquire_ui(self: &Arc<Self>, library_id: Uuid) -> Result<LibraryHandle> {
        self.forget_moved(library_id).await?;
        let handle = self.acquire(library_id).await?;
        let mut entries = self.entries.lock().await;
        let entry = entries
            .get_mut(&library_id)
            .context("Library connection disappeared")?;
        entry.ui_users += 1;
        Ok(handle)
    }

    /// Forget a cached connection whose library was reopened at another path, so
    /// the UI gets storage under the path it opened (a portable library on a
    /// drive mounted elsewhere). Holders of the old handle keep it until dropped.
    async fn forget_moved(&self, library_id: Uuid) -> Result<()> {
        let registered = self
            .registry()
            .await
            .ok()
            .and_then(|registry| registry.catalog(library_id).ok().cloned());
        let Some(descriptor) = registered else {
            return Ok(());
        };
        let Some(root) = descriptor.root(&self.config_dir) else {
            return Ok(());
        };
        let mut entries = self.entries.lock().await;
        if entries
            .get(&library_id)
            .is_some_and(|entry| Path::new(&entry.resources.media_root) != root)
        {
            entries.remove(&library_id);
        }
        let mut state = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let stale_op = match state.ops.get(&library_id) {
            Some(InFlightOp::Opening { media_root, .. })
            | Some(InFlightOp::Closing { media_root, .. }) => media_root != &root,
            None => false,
        };
        if stale_op {
            state.bump_evicted(library_id, EvictReason::Moved);
        }
        Ok(())
    }

    /// Test seam for registering an already-open UI connection. Production opens through `acquire`.
    pub async fn register_ui(
        self: &Arc<Self>,
        resources: LibraryResources,
    ) -> Result<LibraryHandle> {
        let mut entries = self.entries.lock().await;
        let id = resources.library_id;
        if let Some(entry) = entries.get_mut(&id) {
            ensure!(
                Arc::ptr_eq(&entry.resources.main_db, &resources.main_db),
                "Library already has a different open connection"
            );
            entry.ui_users += 1;
            return Ok(self.handle(entry));
        }
        let entry = Entry {
            resources: Arc::new(resources),
            download_rules: Arc::default(),
            cosmos: Arc::default(),
            readings: Arc::default(),
            ui_users: 1,
            last_released: Arc::new(StdMutex::new(Instant::now())),
        };
        let handle = self.handle(&entry);
        entries.insert(id, entry);
        self.library_opened.notify_waiters();
        Ok(handle)
    }

    /// Release the UI's registration after its listeners and workers have stopped.
    pub async fn unregister_ui(&self, library_id: Uuid) {
        let became_idle_eligible = {
            let mut entries = self.entries.lock().await;
            if let Some(entry) = entries.get_mut(&library_id) {
                entry.ui_users = entry.ui_users.saturating_sub(1);
                *entry
                    .last_released
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Instant::now();
                entry.ui_users == 0
            } else {
                false
            }
        };
        if became_idle_eligible {
            self.idle_notify.notify_one();
        }
    }

    /// Drop the pool's background-only connection after a record is removed.
    pub async fn release_background(&self, library_id: Uuid) {
        let mut entries = self.entries.lock().await;
        let mut state = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if entries
            .get(&library_id)
            .is_some_and(|entry| entry.ui_users == 0)
        {
            entries.remove(&library_id);
        }
        if matches!(
            state.ops.get(&library_id),
            Some(InFlightOp::Opening { .. } | InFlightOp::Closing { .. })
        ) {
            state.bump_evicted(library_id, EvictReason::Released);
        }
    }

    async fn next_idle_deadline(&self) -> Option<Instant> {
        let entries = self.entries.lock().await;
        entries
            .values()
            .filter(|entry| entry.ui_users == 0 && Arc::strong_count(&entry.resources) == 1)
            .map(|entry| {
                *entry
                    .last_released
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    + self.idle_timeout
            })
            .min()
    }

    pub(crate) async fn close_idle(&self) -> Result<()> {
        let detached = {
            let mut entries = self.entries.lock().await;
            let idle: Vec<_> = entries
                .iter()
                .filter(|(_, entry)| {
                    entry.ui_users == 0
                        && Arc::strong_count(&entry.resources) == 1
                        && entry
                            .last_released
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .elapsed()
                            >= self.idle_timeout
                })
                .map(|(id, _)| *id)
                .collect();
            self.detach_for_close(&mut entries, idle)
        };
        self.close_detached_entries(detached).await
    }

    /// Close every library no handle still references, ignoring the idle clock.
    /// Used at node shutdown so the open library's WAL is folded and its writer
    /// counter persisted before the process exits; the idle path would skip it
    /// because releasing the UI refreshes `last_released`.
    pub(crate) async fn close_all(&self) -> Result<()> {
        let detached = {
            let mut entries = self.entries.lock().await;
            let (closeable, held): (Vec<_>, Vec<_>) = entries.keys().copied().partition(|id| {
                entries
                    .get(id)
                    .is_some_and(|entry| Arc::strong_count(&entry.resources) == 1)
            });
            for id in held {
                log::warn!("Library {id} is still in use at shutdown; leaving it open");
            }
            self.detach_for_close(&mut entries, closeable)
        };
        self.close_detached_entries(detached).await
    }

    fn detach_for_close(
        &self,
        entries: &mut HashMap<Uuid, Entry>,
        ids: Vec<Uuid>,
    ) -> Vec<(Uuid, Entry, CloseOpGuard)> {
        let mut detached = Vec::with_capacity(ids.len());
        let mut state = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        for id in ids {
            if let Some(entry) = entries.remove(&id) {
                let epoch = state.next_epoch();
                let (tx, rx) = watch::channel(false);
                state.ops.insert(
                    id,
                    InFlightOp::Closing {
                        epoch,
                        media_root: PathBuf::from(&entry.resources.media_root),
                        rx,
                    },
                );
                let guard = CloseOpGuard {
                    in_flight: Arc::clone(&self.in_flight),
                    library_id: id,
                    epoch,
                    tx: Some(tx),
                };
                detached.push((id, entry, guard));
            }
        }
        detached
    }

    async fn close_detached_entries(
        &self,
        detached: Vec<(Uuid, Entry, CloseOpGuard)>,
    ) -> Result<()> {
        if detached.is_empty() {
            return Ok(());
        }
        let entries_map = Arc::clone(&self.entries);
        let in_flight = Arc::clone(&self.in_flight);
        tokio::spawn(async move {
            let mut first_error: Option<Error> = None;
            for (id, entry, mut guard) in detached {
                let close_result = async {
                    entry
                        .resources
                        .library_sync
                        .clean_close()
                        .await
                        .context("Failed to persist writer counter before closing library")?;
                    // Leave nothing only in -wal when the library is closed. A failure here is
                    // logged and must not keep the other idle libraries open.
                    if let Err(error) = checkpoint_wal(&entry.resources.main_db).await {
                        log::warn!("Could not checkpoint library {id} before closing: {error:#}");
                    }
                    entry
                        .resources
                        .main_db
                        .close_by_ref()
                        .await
                        .context("Failed to close library database")?;
                    Ok::<(), Error>(())
                }
                .await;

                if let Err(error) = close_result {
                    let evicted_entry = {
                        let mut entries = entries_map.lock().await;
                        let mut state = in_flight.lock().unwrap_or_else(|e| e.into_inner());
                        if state.is_evicted(id, guard.epoch) {
                            Some(entry)
                        } else {
                            entries.entry(id).or_insert(entry);
                            guard.finish_locked(&mut state);
                            None
                        }
                    };
                    if let Some(entry) = evicted_entry {
                        drop(entry);
                        guard.finish();
                    }
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                } else {
                    drop(entry);
                    guard.finish();
                }
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
        .await
        .context("Library close task failed")?
    }
}

/// Fold a WAL database's log back into the main file. No-op in other journal modes.
async fn checkpoint_wal(db: &sea_orm::DatabaseConnection) -> Result<()> {
    let journal_mode = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA journal_mode".to_string(),
        ))
        .await?
        .context("SQLite did not return its journal mode")?
        .try_get::<String>("", "journal_mode")?;
    if journal_mode.eq_ignore_ascii_case("wal") {
        db.execute_unprepared("PRAGMA wal_checkpoint(TRUNCATE)")
            .await
            .context("Failed to checkpoint library WAL")?;
    }
    Ok(())
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use tokio::time as tokio_time;

    impl LibraryPool {
        pub(crate) async fn ui_user_count(&self, library_id: Uuid) -> usize {
            self.entries
                .lock()
                .await
                .get(&library_id)
                .map_or(0, |entry| entry.ui_users)
        }

        pub(crate) fn is_closing(&self, library_id: Uuid) -> bool {
            let state = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            matches!(state.ops.get(&library_id), Some(InFlightOp::Closing { .. }))
        }
    }
    use crate::messages::OpenLibraryFailureKind;
    use crate::test_wait::{TEST_DEADLINE, wait_until};
    use database::{
        connection::create_redirect,
        error::NewerLibraryDatabase,
        library_registry::{create_replica, resolve_library},
    };
    use sea_orm::{
        TransactionTrait,
        sqlx::{
            ConnectOptions, Connection,
            sqlite::{SqliteConnectOptions, SqliteJournalMode},
        },
    };
    use tempfile::TempDir;
    use tokio::sync::oneshot;

    struct Fixture {
        dir: TempDir,
        pool: Arc<LibraryPool>,
        descriptor: LibraryRecord,
        fsio: Arc<FsIo>,
        root: String,
        node_id: String,
    }

    impl Fixture {
        async fn new(redirected: bool) -> Result<Self> {
            Self::new_with_idle_timeout(redirected, Duration::from_millis(50)).await
        }

        async fn new_with_idle_timeout(redirected: bool, idle_timeout: Duration) -> Result<Self> {
            let dir = TempDir::new()?;
            let root = dir.path().join("media").to_string_lossy().into_owned();
            let fsio = Arc::new(FsIo::new());
            if redirected {
                create_redirect(&fsio, &root).await?;
            }
            let mode = check_storage_mode(&fsio, &root)?;
            let mut registry = LibraryRegistry::load(dir.path())?;
            let descriptor = resolve_library(&fsio, &mut registry, &root, "Test", mode).await?;
            let node_id = Uuid::new_v4().to_string();
            let pool =
                LibraryPool::with_idle_timeout(dir.path(), dir.path(), &node_id, idle_timeout)?;
            Ok(Self {
                dir,
                pool,
                descriptor,
                fsio,
                root,
                node_id,
            })
        }

        async fn open_resources(&self) -> Result<LibraryResources> {
            let databases = initialize_databases(
                &self.fsio,
                &self.root,
                self.dir.path().to_str(),
                &self.node_id,
                self.descriptor.catalog == CatalogPlacement::ConfigReplica,
            )
            .await?;
            let library_sync = initialize_library_replica(
                &databases.main_db,
                &self.node_id,
                self.descriptor.catalog_library_id().unwrap(),
                self.dir.path(),
            )
            .await?;
            Ok(LibraryResources {
                library_id: self
                    .descriptor
                    .catalog_library_id()
                    .context("catalog fixture")?,
                display_name: self
                    .descriptor
                    .display_name()
                    .context("catalog fixture app name")?,
                main_db: databases.main_db,
                recommend_db: databases.recommend_db,
                library_sync,
                fsio: self.fsio.clone(),
                media_root: self.root.clone(),
                descriptor: self.descriptor.clone(),
            })
        }

        async fn wait_closed(&self) -> Result<()> {
            let id = self.descriptor.catalog_library_id().unwrap();
            wait_until("idle library to close", || async {
                Ok(
                    (!self.pool.entries.lock().await.contains_key(&id)
                        && !self.pool.is_closing(id))
                    .then_some(()),
                )
            })
            .await
        }
    }

    #[tokio::test]
    async fn acquire_reuses_connection_and_namespace() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let (a, b) = tokio::join!(f.pool.acquire(id), f.pool.acquire(id));
        let (a, b) = (a?, b?);
        assert!(Arc::ptr_eq(&a.main_db, &b.main_db));
        assert_eq!(a.library_sync.record_store().namespace(), id);
        assert_eq!(a.descriptor, f.descriptor);
        assert_eq!(a.media_root, f.root);
        let same_pool = LibraryPool::new(f.dir.path(), f.dir.path(), &f.node_id)?;
        assert!(Arc::ptr_eq(&same_pool, &f.pool));
        assert!(Arc::ptr_eq(
            &a.main_db,
            &same_pool.acquire(id).await?.main_db
        ));
        assert!(f.pool.acquire(Uuid::new_v4()).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_media_folder_is_reported_and_not_made_again() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        drop(f.pool.acquire(id).await?);
        *f.pool.entries.lock().await[&id]
            .last_released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        f.pool.close_idle().await?;
        let aside = f.dir.path().join("media.offline");
        fs::rename(&f.root, &aside)?;
        let database = fs::read(aside.join(".rune/.0.db"))?;

        for opened in [
            f.pool.acquire_background(id).await,
            f.pool.acquire(id).await,
            f.pool.acquire_ui(id).await,
        ] {
            let error = opened
                .err()
                .context("a library without its folder opened")?;
            assert!(
                error.downcast_ref::<MediaFolderMissing>().is_some(),
                "{error:#}"
            );
        }

        assert!(!Path::new(&f.root).exists());
        assert_eq!(fs::read(aside.join(".rune/.0.db"))?, database);
        fs::rename(&aside, &f.root)?;
        assert_eq!(f.pool.acquire_ui(id).await?.media_root, f.root);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_permission_denied_media_folder_is_not_misclassified_as_missing() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let f = Fixture::new(false).await?;
        let blocked_parent = f.dir.path().join("blocked");
        let child_media = blocked_parent.join("media");
        fs::create_dir_all(&child_media)?;
        let mut record = f.descriptor.clone();
        record.fs = vec![FsAdapter::Local {
            path: child_media.to_string_lossy().into_owned(),
        }];

        fs::set_permissions(&blocked_parent, fs::Permissions::from_mode(0o000))?;
        let check = MediaFolderMissing::of(&record);
        let _ = fs::set_permissions(&blocked_parent, fs::Permissions::from_mode(0o755));

        // Root ignores mode 000 permissions, so only assert when metadata actually failed.
        if let Err(error) = check {
            assert!(
                error.downcast_ref::<MediaFolderMissing>().is_none(),
                "permission denied must not be misclassified as MediaFolderMissing: {error:#}"
            );
            assert!(
                format!("{error:#}").contains("Permission denied accessing media folder"),
                "missing permission-denied context: {error:#}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_database_from_a_newer_rune_is_refused_and_left_alone() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        drop(f.pool.acquire(id).await?);
        *f.pool.entries.lock().await[&id]
            .last_released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        f.pool.close_idle().await?;
        // A newer Rune records a migration this version does not have.
        let database = Path::new(&f.root).join(".rune/.0.db");
        let mut newer = SqliteConnectOptions::new()
            .filename(&database)
            .connect()
            .await?;
        sea_orm::sqlx::query(
            "INSERT INTO seaql_migrations (version, applied_at) VALUES ('m29991231_000999_from_a_later_version', 0)",
        )
        .execute(&mut newer)
        .await?;
        newer.close().await?;
        let before = fs::read(&database)?;

        let error = f
            .pool
            .acquire_ui(id)
            .await
            .err()
            .context("a library from a newer Rune opened")?;
        assert!(
            error.downcast_ref::<NewerLibraryDatabase>().is_some(),
            "{error:#}"
        );
        assert_eq!(
            crate::utils::local_open_failure(&error),
            OpenLibraryFailureKind::NewerVersion
        );
        assert_eq!(fs::read(&database)?, before);
        Ok(())
    }

    #[tokio::test]
    async fn ui_open_follows_a_moved_library() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let background = f.pool.acquire(id).await?;
        drop(background);
        *f.pool.entries.lock().await[&id]
            .last_released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        f.pool.close_idle().await?;
        // A user moving the folder in the file manager cannot do so while Windows holds its database open.
        let moved = f.dir.path().join("moved").to_string_lossy().into_owned();
        fs::rename(&f.root, &moved)?;
        let mode = check_storage_mode(&f.fsio, &moved)?;
        let mut registry = LibraryRegistry::load(f.dir.path())?;
        let reopened = resolve_library(&f.fsio, &mut registry, &moved, "Test", mode).await?;
        assert_eq!(reopened.catalog_library_id().unwrap(), id);
        let ui = f.pool.acquire_ui(id).await?;
        assert_eq!(ui.media_root, moved);
        assert_eq!(f.pool.acquire(id).await?.media_root, moved);
        Ok(())
    }

    #[tokio::test]
    async fn replica_opens_from_a_moved_data_dir() -> Result<()> {
        let old = TempDir::new()?;
        let node_id = Uuid::new_v4().to_string();
        let id = Uuid::new_v4();
        let mut registry = LibraryRegistry::load(old.path())?;
        create_replica(old.path(), &mut registry, id, "Replica", "owner").await?;
        let pool = LibraryPool::with_idle_timeout(
            old.path(),
            old.path(),
            &node_id,
            Duration::from_millis(50),
        )?;
        let first = pool.acquire_ui(id).await?;
        assert_eq!(
            Path::new(&first.media_root),
            old.path().join("replicas").join(id.to_string())
        );
        pool.unregister_ui(id).await;
        drop(first);
        // A reinstall cannot relocate app data while Windows still has the library database open.
        *pool.entries.lock().await[&id]
            .last_released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now() - pool.idle_timeout;
        pool.close_idle().await?;
        // A reinstall gives the app a new data directory holding the same files.
        let new = TempDir::new()?;
        fs::copy(
            old.path().join("libraries.json"),
            new.path().join("libraries.json"),
        )?;
        fs::rename(old.path().join("replicas"), new.path().join("replicas"))?;
        let moved = LibraryPool::new(new.path(), new.path(), &node_id)?;
        let reopened = moved.acquire_ui(id).await?;
        assert_eq!(
            Path::new(&reopened.media_root),
            new.path().join("replicas").join(id.to_string())
        );
        Ok(())
    }

    #[tokio::test]
    async fn ui_registration_preserves_connection_and_prevents_idle_close() -> Result<()> {
        let f = Fixture::new(false).await?;
        let resources = f.open_resources().await?;
        let connection = Arc::downgrade(&resources.main_db);
        let ui = f.pool.register_ui(resources).await?;
        drop(ui);
        *f.pool.entries.lock().await[&f.descriptor.catalog_library_id().unwrap()]
            .last_released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        f.pool.close_idle().await?;
        let acquired = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        assert!(Arc::ptr_eq(
            &connection.upgrade().unwrap(),
            &acquired.main_db
        ));
        f.pool
            .unregister_ui(f.descriptor.catalog_library_id().unwrap())
            .await;
        *f.pool.entries.lock().await[&f.descriptor.catalog_library_id().unwrap()]
            .last_released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        f.pool.close_idle().await?;
        assert!(
            f.pool
                .entries
                .lock()
                .await
                .contains_key(&f.descriptor.catalog_library_id().unwrap())
        );
        drop(acquired);
        f.wait_closed().await?;
        assert!(connection.upgrade().is_none());
        Ok(())
    }

    #[tokio::test]
    async fn idle_close_waits_for_last_handle_then_reopens() -> Result<()> {
        let f = Fixture::new(false).await?;
        let first = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        let last = first.clone();
        let connection = Arc::downgrade(&first.main_db);
        drop(first);
        *f.pool.entries.lock().await[&f.descriptor.catalog_library_id().unwrap()]
            .last_released
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        f.pool.close_idle().await?;
        assert!(connection.upgrade().is_some());
        let held = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        assert!(Arc::ptr_eq(&last.main_db, &held.main_db));
        drop(held);
        drop(last);
        f.wait_closed().await?;
        assert!(connection.upgrade().is_none());
        let reopened = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        assert!(!Weak::ptr_eq(
            &connection,
            &Arc::downgrade(&reopened.main_db)
        ));
        assert_eq!(
            reopened.library_sync.record_store().namespace(),
            f.descriptor.catalog_library_id().unwrap()
        );
        Ok(())
    }

    #[tokio::test]
    async fn background_only_activity_does_not_refresh_idle_timeout() -> Result<()> {
        let f = Fixture::new_with_idle_timeout(false, Duration::from_secs(10)).await?;
        let id = f.descriptor.catalog_library_id().unwrap();

        let first = f
            .pool
            .acquire_served_background(id)
            .await?
            .context("served library")?;
        first
            .main_db
            .execute_unprepared("CREATE TABLE idle_release_probe (value INTEGER NOT NULL)")
            .await?;
        first
            .main_db
            .execute_unprepared("INSERT INTO idle_release_probe (value) VALUES (42)")
            .await?;
        drop(first);
        {
            let entries = f.pool.entries.lock().await;
            let entry = entries.get(&id).context("open library")?;
            *entry
                .last_released
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        }

        for _ in 0..2 {
            let pass = f
                .pool
                .acquire_served_background(id)
                .await?
                .context("served library")?;
            drop(pass);
        }
        // The old timestamp makes the feature check immediate and leaves ten seconds for
        // the negative case: request-use activity would refresh it and keep the entry open.
        f.pool.close_idle().await?;
        assert!(
            !f.pool.entries.lock().await.contains_key(&id),
            "background-only acquisitions kept the library open"
        );

        let reopened = f.pool.acquire(id).await?;
        let result = reopened
            .main_db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT value FROM idle_release_probe".to_owned(),
            ))
            .await?;
        assert_eq!(
            result
                .context("persisted background data")?
                .try_get::<i64>("", "value")?,
            42
        );
        Ok(())
    }

    #[tokio::test]
    async fn open_background_handle_never_opens_a_library_and_ui_ids_follow_registration()
    -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        assert_eq!(f.pool.served_library_ids().await?, [id]);
        assert!(f.pool.acquire_open_background(id).await.is_none());
        assert!(
            !f.pool.entries.lock().await.contains_key(&id),
            "asking for an open library opened it"
        );
        assert!(f.pool.ui_library_ids().await.is_empty());

        let request = f.pool.acquire(id).await?;
        let background = f
            .pool
            .acquire_open_background(id)
            .await
            .context("open library")?;
        assert!(Arc::ptr_eq(&request.main_db, &background.main_db));
        assert!(
            f.pool.ui_library_ids().await.is_empty(),
            "a library open for a request counted as open in the UI"
        );
        drop((request, background));

        let ui = f.pool.acquire_ui(id).await?;
        assert_eq!(f.pool.ui_library_ids().await, [id]);
        f.pool.unregister_ui(id).await;
        assert!(f.pool.ui_library_ids().await.is_empty());
        drop(ui);
        Ok(())
    }

    #[tokio::test]
    async fn background_pass_holds_library_open_when_idle_timeout_fires() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let pass = f
            .pool
            .acquire_served_background(id)
            .await?
            .context("served library")?;
        {
            let entries = f.pool.entries.lock().await;
            let entry = entries.get(&id).context("open library")?;
            *entry
                .last_released
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        }

        f.pool.close_idle().await?;
        assert!(f.pool.entries.lock().await.contains_key(&id));
        drop(pass);
        f.pool.close_idle().await?;
        assert!(!f.pool.entries.lock().await.contains_key(&id));
        Ok(())
    }

    #[tokio::test]
    async fn acquire_respects_redirected_placement() -> Result<()> {
        let f = Fixture::new(true).await?;
        let handle = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        let DbPlacement::Redirected { storage_key } = handle.descriptor.db_placement().unwrap()
        else {
            panic!("redirected fixture");
        };
        assert!(
            f.dir
                .path()
                .join(storage_key.to_string())
                .join(".0.db")
                .exists()
        );
        assert!(!Path::new(&f.root).join(".rune/.0.db").exists());
        drop(handle);
        f.wait_closed().await?;
        let reopened = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        assert_eq!(reopened.descriptor, f.descriptor);
        Ok(())
    }

    #[tokio::test]
    async fn idle_close_truncates_redirected_database_wal() -> Result<()> {
        let f = Fixture::new(true).await?;
        let handle = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        let DbPlacement::Redirected { storage_key } = handle.descriptor.db_placement().unwrap()
        else {
            panic!("redirected fixture");
        };
        handle
            .main_db
            .execute_unprepared("CREATE TABLE wal_close_probe (value INTEGER NOT NULL)")
            .await?;
        handle
            .main_db
            .execute_unprepared("INSERT INTO wal_close_probe (value) VALUES (1)")
            .await?;
        let wal_path = f.dir.path().join(storage_key.to_string()).join(".0.db-wal");
        assert!(wal_path.metadata()?.len() > 0);
        let database_path = f.dir.path().join(storage_key.to_string()).join(".0.db");
        let observer = SqliteConnectOptions::new()
            .filename(database_path)
            .journal_mode(SqliteJournalMode::Wal)
            .connect()
            .await?;
        drop(handle);
        {
            let entries = f.pool.entries.lock().await;
            let entry = entries
                .get(&f.descriptor.catalog_library_id().unwrap())
                .context("open library")?;
            *entry
                .last_released
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Instant::now() - f.pool.idle_timeout;
        }
        f.pool.close_idle().await?;
        assert!(wal_path.exists());
        assert_eq!(wal_path.metadata()?.len(), 0);
        observer.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_close_checkpoints_wal_of_a_freshly_used_ui_library() -> Result<()> {
        let f = Fixture::new(true).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let handle = f.pool.acquire_ui(id).await?;
        let DbPlacement::Redirected { storage_key } = handle.descriptor.db_placement().unwrap()
        else {
            panic!("redirected fixture");
        };
        handle
            .main_db
            .execute_unprepared("CREATE TABLE shutdown_wal_probe (value INTEGER NOT NULL)")
            .await?;
        handle
            .main_db
            .execute_unprepared("INSERT INTO shutdown_wal_probe (value) VALUES (1)")
            .await?;
        let wal_path = f.dir.path().join(storage_key.to_string()).join(".0.db-wal");
        assert!(wal_path.metadata()?.len() > 0);
        let database_path = f.dir.path().join(storage_key.to_string()).join(".0.db");
        let observer = SqliteConnectOptions::new()
            .filename(database_path)
            .journal_mode(SqliteJournalMode::Wal)
            .connect()
            .await?;
        // The UI is still registered and the idle clock fresh: the idle path
        // would keep this library open, shutdown must not.
        drop(handle);
        f.pool.close_all().await?;
        assert!(!f.pool.entries.lock().await.contains_key(&id));
        assert!(wal_path.exists());
        assert_eq!(wal_path.metadata()?.len(), 0);
        observer.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_close_leaves_a_referenced_library_open() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let held = f.pool.acquire(id).await?;
        f.pool.close_all().await?;
        assert!(f.pool.entries.lock().await.contains_key(&id));
        drop(held);
        f.pool.close_all().await?;
        assert!(!f.pool.entries.lock().await.contains_key(&id));
        Ok(())
    }

    #[tokio::test]
    async fn closing_waits_for_in_flight_transaction_before_reopening() -> Result<()> {
        let f = Fixture::new(false).await?;
        let handle = f
            .pool
            .acquire(f.descriptor.catalog_library_id().unwrap())
            .await?;
        let transaction = handle.main_db.begin().await?;
        drop(handle);
        {
            let entries = f.pool.entries.lock().await;
            let entry = entries
                .get(&f.descriptor.catalog_library_id().unwrap())
                .unwrap();
            *entry.last_released.lock().unwrap() = Instant::now() - f.pool.idle_timeout;
        }
        let id = f.descriptor.catalog_library_id().unwrap();
        let pool = f.pool.clone();
        let closing = tokio::spawn(async move { pool.close_idle().await });
        wait_until("idle close to mark library as closing", || async {
            Ok(f.pool.is_closing(id).then_some(()))
        })
        .await?;
        assert!(!closing.is_finished());
        let pool = f.pool.clone();
        let (started, started_rx) = oneshot::channel();
        let reopening = tokio::spawn(async move {
            let _ = started.send(());
            pool.acquire(id).await
        });
        started_rx.await?;
        assert!(!reopening.is_finished());
        transaction.commit().await?;
        tokio_time::timeout(TEST_DEADLINE, closing).await???;
        let reopened = tokio_time::timeout(TEST_DEADLINE, reopening).await???;
        assert_eq!(reopened.library_id, id);
        Ok(())
    }

    #[tokio::test]
    async fn registry_cache_reuses_loaded_registry_and_reloads_on_invalidation() -> Result<()> {
        let f = Fixture::new(false).await?;
        let mut changes = f.pool.subscribe_registry_changes();
        let initial_gen = *changes.borrow();

        let first = f.pool.registry().await?;
        let second = f.pool.registry().await?;
        assert!(Arc::ptr_eq(&first, &second));

        f.pool.invalidate_registry();
        tokio_time::timeout(TEST_DEADLINE, changes.changed()).await??;
        assert_eq!(*changes.borrow(), initial_gen + 1);

        let reloaded = f.pool.registry().await?;
        assert!(!Arc::ptr_eq(&first, &reloaded));
        Ok(())
    }

    #[tokio::test]
    async fn scan_guard_refcounts_nested_scans_and_notifies_on_final_drop() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let notify = f.pool.scan_finished_notify();
        let first_wait = notify.notified();
        tokio::pin!(first_wait);
        first_wait.as_mut().enable();

        assert!(!f.pool.is_scanning(id));
        let outer = f.pool.begin_scan(id);
        assert!(f.pool.is_scanning(id));
        assert!(!f.pool.is_scanning(other));

        let inner = f.pool.begin_scan(id);
        drop(inner);
        assert!(f.pool.is_scanning(id));
        assert!(
            tokio_time::timeout(Duration::from_millis(20), &mut first_wait)
                .await
                .is_err()
        );

        drop(outer);
        assert!(!f.pool.is_scanning(id));
        tokio_time::timeout(TEST_DEADLINE, first_wait).await?;
        Ok(())
    }

    #[tokio::test]
    async fn scan_guard_releases_on_panic() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = Uuid::new_v4();
        let notify = f.pool.scan_finished_notify();
        let wait = notify.notified();
        tokio::pin!(wait);
        wait.as_mut().enable();

        let pool = f.pool.clone();
        let joined = tokio::spawn(async move {
            let _guard = pool.begin_scan(id);
            panic!("simulated scan panic");
        })
        .await;
        assert!(joined.is_err());
        assert!(!f.pool.is_scanning(id));
        tokio_time::timeout(TEST_DEADLINE, wait).await?;
        Ok(())
    }

    #[tokio::test]
    async fn in_flight_open_for_one_library_does_not_block_other_library_or_queries() -> Result<()>
    {
        let f = Fixture::new(false).await?;
        let id_b = f.descriptor.catalog_library_id().unwrap();
        let id_a = Uuid::new_v4();

        // Simulate a slow in-flight initialization for library A.
        let (tx_a, rx_a) = watch::channel(None);
        let epoch_a = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id_a,
                InFlightOp::Opening {
                    epoch,
                    media_root: f.dir.path().join("library-a"),
                    rx: rx_a,
                },
            );
            epoch
        };
        let mut guard_a = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id_a,
            epoch: epoch_a,
            tx: Some(tx_a),
        };

        // Library B and pool metadata queries must complete immediately without waiting for A.
        let b_handle = tokio_time::timeout(TEST_DEADLINE, f.pool.acquire(id_b)).await??;
        assert_eq!(b_handle.library_id, id_b);
        let ui_ids = tokio_time::timeout(TEST_DEADLINE, f.pool.ui_library_ids()).await?;
        assert!(ui_ids.is_empty());
        let served = tokio_time::timeout(TEST_DEADLINE, f.pool.served_library_ids()).await??;
        assert!(served.contains(&id_b));

        // Clean up simulated open for A.
        guard_a.finish(SharedOpenOutcome::Failed(Arc::new(anyhow::anyhow!(
            "cancelled"
        ))));
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_waiters_share_in_flight_open_and_survive_timeout() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let (tx, rx) = watch::channel(None);
        let epoch = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: PathBuf::from(&f.root),
                    rx,
                },
            );
            epoch
        };
        let mut guard = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch,
            tx: Some(tx),
        };

        // Caller 1 times out while waiting on the in-flight open.
        let pool1 = Arc::clone(&f.pool);
        let timed_out = tokio_time::timeout(Duration::from_millis(30), pool1.acquire(id)).await;
        assert!(timed_out.is_err());

        // Caller 2 joins the same in-flight open.
        let pool2 = Arc::clone(&f.pool);
        let (started, started_rx) = oneshot::channel();
        let waiter2 = tokio::spawn(async move {
            let _ = started.send(());
            pool2.acquire(id).await
        });
        started_rx.await?;
        wait_until("waiter 2 to subscribe to in-flight open", || async {
            Ok(guard
                .tx
                .as_ref()
                .is_some_and(|tx| tx.receiver_count() >= 2)
                .then_some(()))
        })
        .await?;
        assert!(!waiter2.is_finished());

        // Finish the open and ensure waiter 2 receives the shared handle cleanly.
        let resources = f.open_resources().await?;
        let entry = Entry {
            resources: Arc::new(resources),
            download_rules: Arc::default(),
            cosmos: Arc::default(),
            readings: Arc::default(),
            ui_users: 0,
            last_released: Arc::new(StdMutex::new(Instant::now())),
        };
        let handle = f.pool.handle_with_use(&entry, LibraryUse::Request);
        f.pool.entries.lock().await.insert(id, entry);
        guard.finish(SharedOpenOutcome::Opened(
            handle.clone().with_use(LibraryUse::Background),
        ));

        let h2 = tokio_time::timeout(TEST_DEADLINE, waiter2).await???;
        assert!(Arc::ptr_eq(&handle.main_db, &h2.main_db));
        assert!(f.pool.in_flight.lock().unwrap().ops.is_empty());
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn failed_acquire_does_not_poison_pool_or_in_flight_map() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let aside = f.dir.path().join("media.missing");
        fs::rename(&f.root, &aside)?;

        let first = f.pool.acquire(id).await;
        assert!(first.is_err());
        assert!(!f.pool.entries.lock().await.contains_key(&id));
        assert!(!f.pool.in_flight.lock().unwrap().ops.contains_key(&id));

        // Restoring the folder allows a clean retry.
        fs::rename(&aside, &f.root)?;
        let retried = f.pool.acquire(id).await?;
        assert_eq!(retried.library_id, id);
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_waiters_preserve_missing_media_folder_error_chain() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let aside = f.dir.path().join("media.offline");
        fs::rename(&f.root, &aside)?;

        let (tx, rx) = watch::channel(None);
        let epoch = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: PathBuf::from(&f.root),
                    rx,
                },
            );
            epoch
        };
        let mut guard = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch,
            tx: Some(tx),
        };

        let pool_w1 = Arc::clone(&f.pool);
        let (s1, s1_rx) = oneshot::channel();
        let waiter1 = tokio::spawn(async move {
            let _ = s1.send(());
            pool_w1.acquire(id).await
        });
        let pool_w2 = Arc::clone(&f.pool);
        let (s2, s2_rx) = oneshot::channel();
        let waiter2 = tokio::spawn(async move {
            let _ = s2.send(());
            pool_w2.acquire(id).await
        });
        s1_rx.await?;
        s2_rx.await?;
        wait_until("waiters to subscribe to in-flight open", || async {
            Ok(guard
                .tx
                .as_ref()
                .is_some_and(|tx| tx.receiver_count() >= 3)
                .then_some(()))
        })
        .await?;

        let open_err = f
            .pool
            .open_library_entry(
                id,
                LibraryUse::Request,
                Some(f.descriptor.clone()),
                epoch,
                &mut guard,
            )
            .await
            .err()
            .context("expected open_library_entry to fail for missing folder")?;
        let shared = Arc::new(open_err);
        guard.finish(SharedOpenOutcome::Failed(Arc::clone(&shared)));
        let spawner_err =
            Arc::try_unwrap(shared).unwrap_or_else(|shared| Error::new(SharedInitError(shared)));

        let err1 = tokio_time::timeout(TEST_DEADLINE, waiter1)
            .await??
            .err()
            .context("waiter 1 should fail")?;
        let err2 = tokio_time::timeout(TEST_DEADLINE, waiter2)
            .await??
            .err()
            .context("waiter 2 should fail")?;

        for (label, error) in [
            ("spawner", &spawner_err),
            ("waiter1", &err1),
            ("waiter2", &err2),
        ] {
            assert!(
                error
                    .chain()
                    .any(|cause| cause.downcast_ref::<MediaFolderMissing>().is_some()),
                "{label} lost MediaFolderMissing in error chain: {error:#}"
            );
            assert_eq!(
                crate::utils::local_open_failure(error),
                OpenLibraryFailureKind::MediaFolderMissing,
                "{label} misclassified open failure"
            );
        }
        assert!(f.pool.in_flight.lock().unwrap().ops.is_empty());
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn release_background_during_open_prevents_resurrection() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let (tx, rx) = watch::channel(None);
        let epoch = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: PathBuf::from(&f.root),
                    rx,
                },
            );
            epoch
        };
        let mut guard = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch,
            tx: Some(tx),
        };

        let pool_waiter = Arc::clone(&f.pool);
        let (started, started_rx) = oneshot::channel();
        let waiter = tokio::spawn(async move {
            let _ = started.send(());
            pool_waiter.acquire(id).await
        });
        started_rx.await?;
        wait_until("waiter to subscribe to in-flight open", || async {
            Ok(guard
                .tx
                .as_ref()
                .is_some_and(|tx| tx.receiver_count() >= 2)
                .then_some(()))
        })
        .await?;

        f.pool.release_background(id).await;
        assert!(
            f.pool.in_flight.lock().unwrap().is_evicted(id, epoch),
            "release_background must bump eviction epoch for an in-flight open"
        );

        let open_res = f
            .pool
            .open_library_entry(
                id,
                LibraryUse::Request,
                Some(f.descriptor.clone()),
                epoch,
                &mut guard,
            )
            .await;
        assert!(
            open_res.is_err(),
            "evicted open must return an error instead of resurrecting the entry"
        );
        assert!(
            !f.pool.entries.lock().await.contains_key(&id),
            "evicted open must not insert into entries"
        );
        assert!(
            !f.pool.is_closing(id),
            "evicted open must clear InFlightOp::Closing after closing the DB"
        );
        assert!(
            !f.pool.in_flight.lock().unwrap().ops.contains_key(&id),
            "in_flight ops must be clean after evicted open finishes"
        );
        assert!(
            !f.pool
                .in_flight
                .lock()
                .unwrap()
                .evicted_epoch
                .contains_key(&id),
            "evicted_epoch must be pruned once no active Opening remains"
        );

        let waiter_res = tokio_time::timeout(TEST_DEADLINE, waiter).await??;
        assert!(
            waiter_res.is_err(),
            "concurrent waiter must receive an error when its open is evicted"
        );

        let reopened = f.pool.acquire(id).await?;
        assert_eq!(reopened.library_id, id);
        Ok(())
    }

    #[tokio::test]
    async fn forget_moved_bumps_evicted_epoch_for_stale_in_flight_open() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();

        // Case 1: in-flight open has a stale media_root path.
        let (tx1, rx1) = watch::channel(None);
        let epoch1 = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: f.dir.path().join("old-location"),
                    rx: rx1,
                },
            );
            epoch
        };
        let mut guard1 = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch: epoch1,
            tx: Some(tx1),
        };
        f.pool.forget_moved(id).await?;
        assert!(
            f.pool.in_flight.lock().unwrap().is_evicted(id, epoch1),
            "forget_moved must evict an in-flight open with a stale media_root"
        );
        guard1.finish(SharedOpenOutcome::Failed(Arc::new(anyhow::anyhow!(
            "stale"
        ))));
        assert!(
            !f.pool
                .in_flight
                .lock()
                .unwrap()
                .evicted_epoch
                .contains_key(&id)
        );

        // Case 2: in-flight open matches the current media_root path and must NOT be evicted.
        let (tx2, rx2) = watch::channel(None);
        let epoch2 = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: PathBuf::from(&f.root),
                    rx: rx2,
                },
            );
            epoch
        };
        let mut guard2 = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch: epoch2,
            tx: Some(tx2),
        };
        f.pool.forget_moved(id).await?;
        assert!(
            !f.pool.in_flight.lock().unwrap().is_evicted(id, epoch2),
            "forget_moved must not evict an in-flight open matching the current media_root"
        );
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());
        guard2.finish(SharedOpenOutcome::Failed(Arc::new(anyhow::anyhow!("done"))));
        Ok(())
    }

    #[tokio::test]
    async fn acquire_ui_shares_unmoved_in_flight_open_without_evicting() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let (tx, rx) = watch::channel(None);
        let epoch = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: PathBuf::from(&f.root),
                    rx,
                },
            );
            epoch
        };
        let mut guard = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch,
            tx: Some(tx),
        };

        let pool_ui = Arc::clone(&f.pool);
        let ui_task = tokio::spawn(async move { pool_ui.acquire_ui(id).await });

        wait_until("acquire_ui to subscribe to unmoved open", || async {
            Ok(guard
                .tx
                .as_ref()
                .is_some_and(|tx| tx.receiver_count() >= 2)
                .then_some(()))
        })
        .await?;
        assert!(
            !f.pool.in_flight.lock().unwrap().is_evicted(id, epoch),
            "concurrent acquire_ui must not evict an unmoved cold in-flight open"
        );
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());

        let opened = match f
            .pool
            .open_library_entry(
                id,
                LibraryUse::Request,
                Some(f.descriptor.clone()),
                epoch,
                &mut guard,
            )
            .await?
        {
            SharedOpenOutcome::Opened(handle) => handle,
            SharedOpenOutcome::MovedEvicted => panic!("unexpected MovedEvicted"),
            SharedOpenOutcome::Failed(error) => return Err(Error::new(SharedInitError(error))),
        };
        let ui_handle = tokio_time::timeout(TEST_DEADLINE, ui_task).await???;
        assert!(Arc::ptr_eq(&opened.main_db, &ui_handle.main_db));
        assert_eq!(f.pool.ui_user_count(id).await, 1);
        assert!(f.pool.in_flight.lock().unwrap().ops.is_empty());
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn acquire_ui_retries_after_evicting_in_flight_open() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let media_root = f.dir.path().join("old-location");

        let (tx, rx) = watch::channel(None);
        let epoch = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: media_root.clone(),
                    rx,
                },
            );
            epoch
        };
        let mut guard = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch,
            tx: Some(tx),
        };

        let pool_ui = Arc::clone(&f.pool);
        let ui_task = tokio::spawn(async move { pool_ui.acquire_ui(id).await });

        wait_until("acquire_ui to evict stale in-flight open", || async {
            Ok(f.pool
                .in_flight
                .lock()
                .unwrap()
                .is_evicted(id, epoch)
                .then_some(()))
        })
        .await?;

        // Finish the evicted open; it transitions through Closing and returns MovedEvicted.
        let open_res = f
            .pool
            .open_library_entry(
                id,
                LibraryUse::Request,
                Some(f.descriptor.clone()),
                epoch,
                &mut guard,
            )
            .await?;
        assert!(
            matches!(open_res, SharedOpenOutcome::MovedEvicted),
            "move-evicted open should report MovedEvicted for media_root={media_root:?}"
        );

        // acquire_ui must wait for the evicted open and Closing to finish, then retry cleanly.
        let ui_handle = tokio_time::timeout(TEST_DEADLINE, ui_task).await???;
        assert_eq!(ui_handle.media_root, f.root);
        assert_eq!(f.pool.ui_user_count(id).await, 1);
        assert!(f.pool.in_flight.lock().unwrap().ops.is_empty());
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());

        f.pool.unregister_ui(id).await;
        drop(ui_handle);
        f.pool.close_all().await?;
        Ok(())
    }

    #[tokio::test]
    async fn evicted_closing_entry_is_not_resurrected_on_close_failure() -> Result<()> {
        for use_release_background in [true, false] {
            let f = Fixture::new(false).await?;
            let id = f.descriptor.catalog_library_id().unwrap();
            let mut resources = f.open_resources().await?;
            if !use_release_background {
                resources.media_root = f
                    .dir
                    .path()
                    .join("old-location")
                    .to_string_lossy()
                    .into_owned();
            }
            // Pre-close the DB so library_sync.clean_close() fails inside close_detached_entries.
            resources.main_db.close_by_ref().await?;

            let entry = Entry {
                resources: Arc::new(resources),
                download_rules: Arc::default(),
                cosmos: Arc::default(),
                readings: Arc::default(),
                ui_users: 0,
                last_released: Arc::new(StdMutex::new(Instant::now())),
            };
            f.pool.entries.lock().await.insert(id, entry);

            let detached = {
                let mut entries = f.pool.entries.lock().await;
                f.pool.detach_for_close(&mut entries, vec![id])
            };
            assert!(f.pool.is_closing(id));

            if use_release_background {
                f.pool.release_background(id).await;
            } else {
                f.pool.forget_moved(id).await?;
            }

            let close_epoch = match f.pool.in_flight.lock().unwrap().ops.get(&id) {
                Some(InFlightOp::Closing { epoch, .. }) => *epoch,
                _ => panic!("expected InFlightOp::Closing"),
            };
            assert!(
                f.pool.in_flight.lock().unwrap().is_evicted(id, close_epoch),
                "eviction during Closing must bump evicted_epoch"
            );

            let close_res = f.pool.close_detached_entries(detached).await;
            assert!(
                close_res.is_err(),
                "expected close_detached_entries to fail"
            );
            assert!(
                !f.pool.entries.lock().await.contains_key(&id),
                "evicted entry must not be resurrected on close failure"
            );
            assert!(f.pool.in_flight.lock().unwrap().ops.is_empty());
            assert!(
                !f.pool
                    .in_flight
                    .lock()
                    .unwrap()
                    .evicted_epoch
                    .contains_key(&id),
                "evicted_epoch must be pruned after Closing finishes"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn no_active_op_does_not_leak_evicted_epoch() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let mut resources = f.open_resources().await?;
        resources.media_root = f
            .dir
            .path()
            .join("old-location")
            .to_string_lossy()
            .into_owned();
        let entry = Entry {
            resources: Arc::new(resources),
            download_rules: Arc::default(),
            cosmos: Arc::default(),
            readings: Arc::default(),
            ui_users: 0,
            last_released: Arc::new(StdMutex::new(Instant::now())),
        };
        f.pool.entries.lock().await.insert(id, entry);

        f.pool.forget_moved(id).await?;
        assert!(!f.pool.entries.lock().await.contains_key(&id));
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());

        let resources = f.open_resources().await?;
        let entry = Entry {
            resources: Arc::new(resources),
            download_rules: Arc::default(),
            cosmos: Arc::default(),
            readings: Arc::default(),
            ui_users: 0,
            last_released: Arc::new(StdMutex::new(Instant::now())),
        };
        f.pool.entries.lock().await.insert(id, entry);

        f.pool.release_background(id).await;
        assert!(!f.pool.entries.lock().await.contains_key(&id));
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn stale_descriptor_is_cleared_after_wait_evicted_open_and_wait_close() -> Result<()> {
        // Case 1: WaitEvictedOpen clears stale descriptor and re-resolves the moved path.
        {
            let f = Fixture::new(false).await?;
            let id = f.descriptor.catalog_library_id().unwrap();
            let old_descriptor = f.descriptor.clone();
            let old_root = PathBuf::from(&f.root);

            let moved = f
                .dir
                .path()
                .join("moved-open")
                .to_string_lossy()
                .into_owned();
            fs::rename(&f.root, &moved)?;
            let mode = check_storage_mode(&f.fsio, &moved)?;
            let mut registry = LibraryRegistry::load(f.dir.path())?;
            resolve_library(&f.fsio, &mut registry, &moved, "Test", mode).await?;
            f.pool.invalidate_registry();

            let (tx, rx) = watch::channel(None);
            let epoch = {
                let mut state = f.pool.in_flight.lock().unwrap();
                let epoch = state.next_epoch();
                state.ops.insert(
                    id,
                    InFlightOp::Opening {
                        epoch,
                        media_root: old_root,
                        rx,
                    },
                );
                state.bump_evicted(id, EvictReason::Moved);
                epoch
            };
            let mut guard = OpenOpGuard {
                in_flight: Arc::clone(&f.pool.in_flight),
                library_id: id,
                epoch,
                tx: Some(tx),
            };

            let pool_waiter = Arc::clone(&f.pool);
            let stale = old_descriptor.clone();
            let waiter = tokio::spawn(async move {
                pool_waiter
                    .acquire_with_descriptor(id, LibraryUse::Request, Some(stale))
                    .await
            });
            wait_until("waiter to subscribe to evicted open", || async {
                Ok(guard
                    .tx
                    .as_ref()
                    .is_some_and(|tx| tx.receiver_count() >= 2)
                    .then_some(()))
            })
            .await?;

            guard.finish(SharedOpenOutcome::MovedEvicted);
            let handle = tokio_time::timeout(TEST_DEADLINE, waiter).await???;
            assert_eq!(
                handle.media_root, moved,
                "WaitEvictedOpen must clear stale descriptor and open the new path"
            );
            drop(handle);
            f.pool.close_all().await?;
        }

        // Case 2: WaitClose clears stale descriptor and re-resolves the moved path.
        {
            let f = Fixture::new(false).await?;
            let id = f.descriptor.catalog_library_id().unwrap();
            let old_descriptor = f.descriptor.clone();
            let old_root = PathBuf::from(&f.root);

            let moved = f
                .dir
                .path()
                .join("moved-close")
                .to_string_lossy()
                .into_owned();
            fs::rename(&f.root, &moved)?;
            let mode = check_storage_mode(&f.fsio, &moved)?;
            let mut registry = LibraryRegistry::load(f.dir.path())?;
            resolve_library(&f.fsio, &mut registry, &moved, "Test", mode).await?;
            f.pool.invalidate_registry();

            let (tx, rx) = watch::channel(false);
            let epoch = {
                let mut state = f.pool.in_flight.lock().unwrap();
                let epoch = state.next_epoch();
                state.ops.insert(
                    id,
                    InFlightOp::Closing {
                        epoch,
                        media_root: old_root,
                        rx,
                    },
                );
                epoch
            };
            let mut guard = CloseOpGuard {
                in_flight: Arc::clone(&f.pool.in_flight),
                library_id: id,
                epoch,
                tx: Some(tx),
            };

            let pool_waiter = Arc::clone(&f.pool);
            let stale = old_descriptor.clone();
            let waiter = tokio::spawn(async move {
                pool_waiter
                    .acquire_with_descriptor(id, LibraryUse::Request, Some(stale))
                    .await
            });
            wait_until("waiter to subscribe to closing op", || async {
                Ok(guard
                    .tx
                    .as_ref()
                    .is_some_and(|tx| tx.receiver_count() >= 2)
                    .then_some(()))
            })
            .await?;

            guard.finish();
            let handle = tokio_time::timeout(TEST_DEADLINE, waiter).await???;
            assert_eq!(
                handle.media_root, moved,
                "WaitClose must clear stale descriptor and open the new path"
            );
            drop(handle);
            f.pool.close_all().await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn wait_open_waiter_retries_cleanly_after_forget_moved_eviction() -> Result<()> {
        let f = Fixture::new(false).await?;
        let id = f.descriptor.catalog_library_id().unwrap();
        let old_descriptor = f.descriptor.clone();
        let old_root = PathBuf::from(&f.root);

        let (tx, rx) = watch::channel(None);
        let epoch = {
            let mut state = f.pool.in_flight.lock().unwrap();
            let epoch = state.next_epoch();
            state.ops.insert(
                id,
                InFlightOp::Opening {
                    epoch,
                    media_root: old_root.clone(),
                    rx,
                },
            );
            epoch
        };
        let mut guard = OpenOpGuard {
            in_flight: Arc::clone(&f.pool.in_flight),
            library_id: id,
            epoch,
            tx: Some(tx),
        };

        // Join as a WaitOpen waiter BEFORE forget_moved bumps evicted_epoch.
        let pool_waiter = Arc::clone(&f.pool);
        let stale = old_descriptor.clone();
        let waiter = tokio::spawn(async move {
            pool_waiter
                .acquire_with_descriptor(id, LibraryUse::Request, Some(stale))
                .await
        });
        wait_until("waiter to enter WaitOpen before eviction", || async {
            Ok(guard
                .tx
                .as_ref()
                .is_some_and(|tx| tx.receiver_count() >= 2)
                .then_some(()))
        })
        .await?;

        // Move the library folder and update the registry, then evict the stale open.
        let moved = f
            .dir
            .path()
            .join("moved-wait-open")
            .to_string_lossy()
            .into_owned();
        fs::rename(&f.root, &moved)?;
        let mode = check_storage_mode(&f.fsio, &moved)?;
        let mut registry = LibraryRegistry::load(f.dir.path())?;
        resolve_library(&f.fsio, &mut registry, &moved, "Test", mode).await?;
        f.pool.invalidate_registry();

        f.pool.forget_moved(id).await?;
        assert_eq!(
            f.pool.in_flight.lock().unwrap().evicted_reason(id, epoch),
            Some(EvictReason::Moved)
        );

        // Recreate old_root temporarily so open_library_entry reaches the eviction check cleanly.
        fs::create_dir_all(&old_root)?;
        let outcome = f
            .pool
            .open_library_entry(
                id,
                LibraryUse::Request,
                Some(old_descriptor),
                epoch,
                &mut guard,
            )
            .await?;
        assert!(matches!(outcome, SharedOpenOutcome::MovedEvicted));

        // The pre-eviction WaitOpen waiter must retry with the updated descriptor and succeed.
        let handle = tokio_time::timeout(TEST_DEADLINE, waiter).await???;
        assert_eq!(handle.media_root, moved);
        assert!(f.pool.in_flight.lock().unwrap().ops.is_empty());
        assert!(f.pool.in_flight.lock().unwrap().evicted_epoch.is_empty());
        drop(handle);
        f.pool.close_all().await?;
        Ok(())
    }

    #[test]
    fn shared_init_error_formats_without_duplicating_inner_message() {
        let inner = Error::new(MediaFolderMissing("/music".to_owned()));
        let wrapped = Error::new(SharedInitError(Arc::new(inner)));
        let formatted = format!("{wrapped:#}");
        assert_eq!(
            formatted,
            "Library initialization failed: Media folder is missing: /music"
        );
        assert_eq!(
            formatted.matches("Media folder is missing: /music").count(),
            1
        );
    }
}
