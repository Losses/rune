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
    entries: Mutex<HashMap<Uuid, Entry>>,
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
            entries: Mutex::new(HashMap::new()),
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
        descriptor: Option<LibraryRecord>,
    ) -> Result<LibraryHandle> {
        // Keep initialization alive if a worker is cancelled while waiting for it. Dropping
        // the future while migrations are in flight would release the serialization lock
        // before SQLite has necessarily stopped executing the migration statements.
        let pool = self.clone();
        tokio::spawn(async move {
            pool.acquire_inner(library_id, library_use, descriptor)
                .await
        })
        .await
        .context("Library acquisition task failed")?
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

    async fn acquire_inner(
        self: &Arc<Self>,
        library_id: Uuid,
        library_use: LibraryUse,
        descriptor: Option<LibraryRecord>,
    ) -> Result<LibraryHandle> {
        let mut entries = self.entries.lock().await;
        // A library that is already open needs no registry read: the handle comes from its
        // entry, and the access check uses the record this call path already fetched or
        // the one the entry was opened with.
        if let Some(entry) = entries.get(&library_id) {
            let descriptor = descriptor.as_ref().unwrap_or(&entry.resources.descriptor);
            ensure!(
                descriptor.access_level() != Some(LibraryAccess::NotShared),
                "Library access revoked"
            );
            return Ok(self.handle_with_use(entry, library_use));
        }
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
            ensure!(
                check_storage_mode(&fsio, path)? == mode,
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
        let handle = self.handle_with_use(&entry, library_use);
        let hook = self
            .opened_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .map(|hook| (hook, self.handle_with_use(&entry, LibraryUse::Background)));
        entries.insert(library_id, entry);
        self.library_opened.notify_waiters();
        drop(entries);
        if let Some((hook, opened)) = hook {
            hook(opened);
        }
        Ok(handle)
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
        if entries
            .get(&library_id)
            .is_some_and(|entry| entry.ui_users == 0)
        {
            entries.remove(&library_id);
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
        Self::close_entries(&mut entries, idle).await
    }

    /// Close every library no handle still references, ignoring the idle clock.
    /// Used at node shutdown so the open library's WAL is folded and its writer
    /// counter persisted before the process exits; the idle path would skip it
    /// because releasing the UI refreshes `last_released`.
    pub(crate) async fn close_all(&self) -> Result<()> {
        let mut entries = self.entries.lock().await;
        let (closeable, held): (Vec<_>, Vec<_>) = entries.keys().copied().partition(|id| {
            entries
                .get(id)
                .is_some_and(|entry| Arc::strong_count(&entry.resources) == 1)
        });
        for id in held {
            log::warn!("Library {id} is still in use at shutdown; leaving it open");
        }
        Self::close_entries(&mut entries, closeable).await
    }

    async fn close_entries(entries: &mut HashMap<Uuid, Entry>, ids: Vec<Uuid>) -> Result<()> {
        for id in ids {
            if let Some(entry) = entries.get(&id) {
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
            }
            entries.remove(&id);
        }
        Ok(())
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
            wait_until("idle library to close", || async {
                Ok((!self
                    .pool
                    .entries
                    .lock()
                    .await
                    .contains_key(&self.descriptor.catalog_library_id().unwrap()))
                .then_some(()))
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
        let pool = f.pool.clone();
        let closing = tokio::spawn(async move { pool.close_idle().await });
        wait_until("idle close to hold the library entry lock", || async {
            Ok(f.pool.entries.try_lock().is_err().then_some(()))
        })
        .await?;
        assert!(!closing.is_finished());
        let pool = f.pool.clone();
        let id = f.descriptor.catalog_library_id().unwrap();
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
}
