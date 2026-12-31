use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{Mutex as StdMutex, OnceLock},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail, ensure};
use fsio::FsIo;
use log::warn;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;

use crate::connection::{MAIN_DATABASE_FILE, StorageMode, redirected_db_dir};
use crate::credentials::{CredentialRef, CredentialStore, CredentialStoreError};
use anyhow::Error;

static REGISTRY_WRITE: Mutex<()> = Mutex::const_new(());

/// The registry file's identity for cache validation: its length and modification time,
/// or `Missing` when the file does not exist. Filesystems with coarse timestamp
/// granularity can give two different writes the same fingerprint, so `save` replaces
/// the cache entry itself instead of relying on the fingerprint alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RegistryFingerprint {
    Missing,
    Present { len: u64, mtime: Option<SystemTime> },
}

impl RegistryFingerprint {
    /// `None` when the file cannot be stat'ed at all, in which case the cache is bypassed.
    fn stat(path: &Path) -> Option<Self> {
        match fs::metadata(path) {
            Ok(metadata) => Some(Self::Present {
                len: metadata.len(),
                mtime: metadata.modified().ok(),
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Some(Self::Missing),
            Err(_) => None,
        }
    }
}

struct CachedRegistry {
    fingerprint: RegistryFingerprint,
    registry: LibraryRegistry,
}

/// Process-wide cache of parsed registries keyed by the canonical registry file path.
/// `load` is sync and runs on runtime threads several times a second, so a hit returns
/// the cached registry after a single `stat`, without reading or parsing the file.
static REGISTRY_CACHE: OnceLock<StdMutex<HashMap<PathBuf, CachedRegistry>>> = OnceLock::new();

fn registry_cache() -> &'static StdMutex<HashMap<PathBuf, CachedRegistry>> {
    REGISTRY_CACHE.get_or_init(StdMutex::default)
}

/// The cache key of a registry file: its path under the canonical configuration
/// directory when that resolves, else the lexically normalized path.
fn registry_cache_key(path: &Path) -> PathBuf {
    if let Some(dir) = path.parent().and_then(|dir| fs::canonicalize(dir).ok())
        && let Some(name) = path.file_name()
    {
        return dir.join(name);
    }
    path.components().collect()
}

fn cached_registry(key: &Path, fingerprint: RegistryFingerprint) -> Option<LibraryRegistry> {
    registry_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(key)
        .filter(|entry| entry.fingerprint == fingerprint)
        .map(|entry| entry.registry.clone())
}

fn cache_registry(key: PathBuf, fingerprint: RegistryFingerprint, registry: &LibraryRegistry) {
    registry_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(
            key,
            CachedRegistry {
                fingerprint,
                registry: registry.clone(),
            },
        );
}

/// Counts actual reads of each registry file, so tests can tell a cache hit apart from a
/// re-read of unchanged bytes.
#[cfg(test)]
static REGISTRY_READS: StdMutex<BTreeMap<PathBuf, usize>> = StdMutex::new(BTreeMap::new());

#[cfg(test)]
fn note_registry_read(key: &Path) {
    *REGISTRY_READS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .entry(key.to_owned())
        .or_insert(0) += 1;
}

#[cfg(test)]
fn registry_reads(key: &Path) -> usize {
    REGISTRY_READS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(key)
        .copied()
        .unwrap_or(0)
}

/// A stable, node-local identity for one registry entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LibraryRecordId(pub Uuid);

/// A node's record of one library or endpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryRecord {
    pub record_id: LibraryRecordId,
    pub alias: String,
    pub library_id: Option<Uuid>,
    pub protocol: ProtocolAdapter,
    pub fs: Vec<FsAdapter>,
    pub catalog: CatalogPlacement,
}

/// How this node talks to the library owner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProtocolAdapter {
    Native,
    RuneForward {
        owner_fingerprint: String,
        mode: RuneForwardMode,
    },
    SubsonicTranslate {
        endpoint: String,
        credential: CredentialRef,
        mode: SubsonicOpenMode,
    },
    /// The user's Apple Music library. Its sign-in lives in memory only, so the record
    /// carries no credential.
    AppleMusic,
}

impl ProtocolAdapter {
    /// The streaming service the library belongs to, which knows its tracks by the service's
    /// own ids and keeps no Rune catalogue on this node. None for a Rune library.
    pub fn service(&self) -> Option<ServiceKind> {
        match self {
            Self::SubsonicTranslate { .. } => Some(ServiceKind::Subsonic),
            Self::AppleMusic => Some(ServiceKind::AppleMusic),
            Self::RuneForward {
                mode: RuneForwardMode::Service { .. },
                ..
            } => Some(ServiceKind::RunePeerService),
            Self::Native | Self::RuneForward { .. } => None,
        }
    }
}

/// A streaming service a library can belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceKind {
    AppleMusic,
    Subsonic,
    RunePeerService,
}

impl ServiceKind {
    /// Every service.
    pub const ALL: [Self; 3] = [Self::AppleMusic, Self::Subsonic, Self::RunePeerService];

    /// Whether a library of the service signs in on this device with what the platform hands
    /// over, kept in memory, rather than with a credential its record keeps. Such a sign-in
    /// cannot be used from another device, so the library stays on this one, out of every
    /// other device's reach, and it is signed in only while this device holds its binding.
    pub fn signs_in_on_this_device(self) -> bool {
        match self {
            Self::AppleMusic => true,
            Self::Subsonic | Self::RunePeerService => false,
        }
    }

    /// Whether the service counts the plays of its tracks itself, so Rune's own scrobblers
    /// leave them to it.
    pub fn counts_its_own_plays(self) -> bool {
        match self {
            Self::AppleMusic => true,
            Self::Subsonic | Self::RunePeerService => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuneForwardMode {
    Replica {
        access_level: Option<LibraryAccess>,
        connection_access: Option<LibraryConnectionAccess>,
    },
    RemoteControl,
    /// Remote streaming service library served by a paired Rune Device: catalogue requests
    /// forward over `/ws`, while audio streams locally via `/libraries/{library_id}/stream`.
    Service {
        library_id: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FsAdapter {
    Local {
        path: String,
    },
    RunePeer {
        fingerprint: String,
    },
    WebDav {
        endpoint: String,
        root: String,
        username: String,
        credential: CredentialRef,
    },
    S3 {
        endpoint: String,
        bucket: String,
        region: String,
        root: String,
        access_key_id: String,
        credential: CredentialRef,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "storage_key", rename_all = "snake_case")]
pub enum CatalogPlacement {
    #[default]
    None,
    InMediaRoot,
    Redirected(Uuid),
    InShare(Uuid),
    ConfigReplica,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubsonicOpenMode {
    RemoteControl,
    PlayOnThisDevice,
}

/// Access granted by the authority of a hosted library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibraryAccess {
    NotShared,
    Read,
    ReadWrite,
}
/// Connection access advertised by the authority of a hosted library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibraryConnectionAccess {
    None,
    View,
    ViewEdit,
}
fn replica_root(config_dir: &Path, library_id: Uuid) -> PathBuf {
    config_dir.join("replicas").join(library_id.to_string())
}

/// Every distinct credential a record references, from its protocol and all its adapters.
fn record_credentials(record: &LibraryRecord) -> Vec<CredentialRef> {
    let protocol = match &record.protocol {
        ProtocolAdapter::SubsonicTranslate { credential, .. } => Some(*credential),
        _ => None,
    };
    let adapters = record.fs.iter().filter_map(|adapter| match adapter {
        FsAdapter::WebDav { credential, .. } | FsAdapter::S3 { credential, .. } => {
            Some(*credential)
        }
        _ => None,
    });
    let mut credentials = Vec::new();
    for credential in protocol.into_iter().chain(adapters) {
        if !credentials.contains(&credential) {
            credentials.push(credential);
        }
    }
    credentials
}

impl LibraryRecord {
    pub fn catalog_library_id(&self) -> Option<Uuid> {
        self.library_id
    }

    /// A folder path available to UI operations that scan local files.
    pub fn local_folder_path(&self) -> Option<&str> {
        self.fs.iter().find_map(|adapter| match adapter {
            FsAdapter::Local { path } => Some(path.as_str()),
            _ => None,
        })
    }

    /// The library's folder, computed against the current configuration directory.
    pub fn root(&self, config_dir: &Path) -> Option<PathBuf> {
        match (&self.catalog, self.local_folder_path()) {
            (CatalogPlacement::InMediaRoot | CatalogPlacement::Redirected(_), Some(path)) => {
                Some(PathBuf::from(path))
            }
            (CatalogPlacement::ConfigReplica, _) => {
                self.library_id.map(|id| replica_root(config_dir, id))
            }
            (CatalogPlacement::Redirected(_) | CatalogPlacement::InShare(_), None)
                if self.fs.iter().any(|adapter| {
                    matches!(adapter, FsAdapter::WebDav { .. } | FsAdapter::S3 { .. })
                }) =>
            {
                Some(PathBuf::new())
            }
            _ => None,
        }
    }

    /// A display value for logs and task notifications; replicas use their alias.
    pub fn display_name(&self) -> Option<String> {
        match &self.protocol {
            ProtocolAdapter::Native => self.local_folder_path().map(str::to_owned).or_else(|| {
                self.fs
                    .iter()
                    .any(|adapter| {
                        matches!(adapter, FsAdapter::WebDav { .. } | FsAdapter::S3 { .. })
                    })
                    .then(|| self.alias.clone())
            }),
            ProtocolAdapter::RuneForward {
                mode: RuneForwardMode::Replica { .. },
                ..
            } => self
                .local_folder_path()
                .map(str::to_owned)
                .or_else(|| Some(self.alias.clone())),
            _ => None,
        }
    }

    pub fn owner_fingerprint(&self) -> Option<&str> {
        match &self.protocol {
            ProtocolAdapter::RuneForward {
                owner_fingerprint,
                mode: RuneForwardMode::Replica { .. },
            } => Some(owner_fingerprint),
            _ => None,
        }
    }

    pub fn access_level(&self) -> Option<LibraryAccess> {
        match &self.protocol {
            ProtocolAdapter::RuneForward {
                mode: RuneForwardMode::Replica { access_level, .. },
                ..
            } => *access_level,
            _ => None,
        }
    }

    pub fn connection_access(&self) -> Option<LibraryConnectionAccess> {
        match &self.protocol {
            ProtocolAdapter::RuneForward {
                mode:
                    RuneForwardMode::Replica {
                        connection_access, ..
                    },
                ..
            } => *connection_access,
            _ => None,
        }
    }

    pub fn is_owned(&self) -> bool {
        matches!(self.protocol, ProtocolAdapter::Native)
    }

    pub fn db_placement(&self) -> Option<DbPlacement> {
        match self.catalog {
            CatalogPlacement::InMediaRoot | CatalogPlacement::ConfigReplica => {
                Some(DbPlacement::Portable)
            }
            CatalogPlacement::Redirected(storage_key) | CatalogPlacement::InShare(storage_key) => {
                Some(DbPlacement::Redirected { storage_key })
            }
            CatalogPlacement::None => None,
        }
    }

    pub fn validate(&self) -> Result<(), InvalidRecord> {
        match &self.protocol {
            ProtocolAdapter::Native => {
                let open_dal_count = self
                    .fs
                    .iter()
                    .filter(|adapter| {
                        matches!(adapter, FsAdapter::WebDav { .. } | FsAdapter::S3 { .. })
                    })
                    .count();
                if open_dal_count > 0
                    && (open_dal_count != 1
                        || self.fs.len() != 1
                        || !matches!(
                            self.catalog,
                            CatalogPlacement::Redirected(_) | CatalogPlacement::InShare(_)
                        ))
                {
                    return Err(InvalidRecord::OpenDalInvalid);
                }
                if self.library_id.is_none()
                    || self.fs.is_empty()
                    || self
                        .fs
                        .iter()
                        .any(|adapter| matches!(adapter, FsAdapter::RunePeer { .. }))
                    || !matches!(
                        self.catalog,
                        CatalogPlacement::InMediaRoot
                            | CatalogPlacement::Redirected(_)
                            | CatalogPlacement::InShare(_)
                    )
                {
                    return Err(InvalidRecord::NativeInvalid);
                }
                if matches!(self.catalog, CatalogPlacement::InShare(_))
                    && (open_dal_count != 1 || self.fs.len() != 1)
                {
                    return Err(InvalidRecord::OpenDalInvalid);
                }
            }
            ProtocolAdapter::RuneForward {
                owner_fingerprint,
                mode: RuneForwardMode::Replica { .. },
            } => {
                if self.fs.iter().any(|adapter| {
                    matches!(adapter, FsAdapter::WebDav { .. } | FsAdapter::S3 { .. })
                }) {
                    return Err(InvalidRecord::OpenDalInvalid);
                }
                if self.library_id.is_none() {
                    return Err(InvalidRecord::ReplicaInvalid);
                }
                let peer_present = self.fs.iter().any(|adapter| matches!(adapter, FsAdapter::RunePeer { fingerprint } if fingerprint == owner_fingerprint));
                let legacy_local = matches!(
                    self.catalog,
                    CatalogPlacement::InMediaRoot | CatalogPlacement::Redirected(_)
                ) && self.local_folder_path().is_some();
                if !(matches!(self.catalog, CatalogPlacement::ConfigReplica) || legacy_local)
                    || !peer_present
                {
                    return Err(InvalidRecord::ReplicaInvalid);
                }
            }
            ProtocolAdapter::RuneForward {
                mode: RuneForwardMode::RemoteControl,
                ..
            } => {
                if self.library_id.is_some()
                    || !self.fs.is_empty()
                    || self.catalog != CatalogPlacement::None
                {
                    return Err(InvalidRecord::RemoteControlInvalid);
                }
            }
            ProtocolAdapter::RuneForward {
                mode: RuneForwardMode::Service { .. },
                ..
            } => {
                if self.library_id.is_some()
                    || !self.fs.is_empty()
                    || self.catalog != CatalogPlacement::None
                {
                    return Err(InvalidRecord::ServiceInvalid);
                }
            }
            ProtocolAdapter::SubsonicTranslate { .. } => {
                if self.library_id.is_some()
                    || !self.fs.is_empty()
                    || self.catalog != CatalogPlacement::None
                {
                    return Err(InvalidRecord::SubsonicInvalid);
                }
            }
            ProtocolAdapter::AppleMusic => {
                if self.library_id.is_some()
                    || !self.fs.is_empty()
                    || self.catalog != CatalogPlacement::None
                {
                    return Err(InvalidRecord::ServiceInvalid);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidRecord {
    #[error("Native record fields are invalid")]
    NativeInvalid,
    #[error("Rune replica fields are invalid")]
    ReplicaInvalid,
    #[error("Remote-control record fields are invalid")]
    RemoteControlInvalid,
    #[error("Subsonic record fields are invalid")]
    SubsonicInvalid,
    #[error("OpenDAL libraries require a redirected catalog and a single filesystem adapter")]
    OpenDalInvalid,
    #[error("Two records share a catalog library id")]
    DuplicateLibraryId,
    #[error("Streaming service record fields are invalid")]
    ServiceInvalid,
}
/// The location of the database relative to the library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DbPlacement {
    Portable,
    Redirected { storage_key: Uuid },
}

/// The current registry format as read from disk. Records stay raw JSON so that one
/// record this build cannot parse does not fail the whole file.
#[derive(Deserialize)]
struct RawRegistryFile {
    libraries: Vec<serde_json::Value>,
    #[serde(default)]
    last_open_record: Option<LibraryRecordId>,
    #[serde(default)]
    removed_redirected_catalogs: BTreeMap<Uuid, RemovedRedirectedCatalog>,
}

/// The registry file as written, with hidden records mixed in untouched.
/// Serializing borrowed records keeps the key order of known records unchanged.
#[derive(Serialize)]
struct SavedRegistryFile<'a> {
    version: u32,
    libraries: Vec<SavedRecord<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_open_record: Option<LibraryRecordId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    removed_redirected_catalogs: Option<&'a BTreeMap<Uuid, RemovedRedirectedCatalog>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum SavedRecord<'a> {
    Known(SavedLibraryRecord<'a>),
    Hidden(&'a serde_json::Value),
}

/// A record this build understands, as written to disk.
#[derive(Serialize)]
struct SavedLibraryRecord<'a> {
    #[serde(flatten)]
    record: &'a LibraryRecord,
    // Builds from before the automatic sync switches became global read this file too. They
    // require this key on every record, treat a record without it as unreadable, and reject
    // `true` on a record that has no catalog. This build ignores the key when reading.
    background_sync: bool,
}

impl<'a> SavedLibraryRecord<'a> {
    fn new(record: &'a LibraryRecord) -> Self {
        Self {
            record,
            background_sync: record.catalog != CatalogPlacement::None,
        }
    }
}

/// The library of a record whose per-library background sync switch is off, in a file written
/// before the automatic sync switches became global. Version 3 keeps the switch and the library
/// id at the top of the record and version 2 inside its `kind`.
fn legacy_background_sync_disabled_library(
    version: u64,
    record: &serde_json::Value,
) -> Option<Uuid> {
    let holder = match version {
        // Only these kinds carried the switch; another kind's stray keys are not one.
        2 => record.get("kind").filter(|kind| {
            matches!(
                kind.get("type").and_then(serde_json::Value::as_str),
                Some("owned" | "rune_replica")
            )
        })?,
        3 => {
            // Only a record that is written back with a flag derived from its catalog stops
            // being reported after the rewrite. A hidden record keeps the flag it has.
            LibraryRecord::deserialize(record)
                .ok()
                .filter(|record| record.catalog != CatalogPlacement::None)?;
            record
        }
        _ => return None,
    };
    let enabled = holder.get("background_sync")?.as_bool()?;
    let library_id = Uuid::deserialize(holder.get("library_id")?).ok()?;
    (!enabled).then_some(library_id)
}

fn hidden_record_id(value: &serde_json::Value) -> Option<LibraryRecordId> {
    LibraryRecordId::deserialize(value.get("record_id")?).ok()
}

mod v2 {
    use super::{
        CatalogPlacement, CredentialRef, DbPlacement, FsAdapter, LibraryAccess,
        LibraryConnectionAccess, LibraryRecordId, ProtocolAdapter, RuneForwardMode,
        SubsonicOpenMode, Uuid,
    };
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Registry {
        version: u32,
        libraries: Vec<Record>,
        #[serde(default)]
        last_open_record: Option<LibraryRecordId>,
    }

    #[derive(Deserialize)]
    struct Record {
        record_id: LibraryRecordId,
        alias: String,
        kind: Kind,
    }

    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Kind {
        Owned {
            library_id: Uuid,
            storage: OwnedStorage,
        },
        RuneReplica {
            library_id: Uuid,
            owner_fingerprint: String,
            #[serde(default)]
            access_level: Option<LibraryAccess>,
            #[serde(default)]
            connection_access: Option<LibraryConnectionAccess>,
            storage: ReplicaStorage,
        },
        RuneRemoteControl {
            fingerprint: String,
        },
        Subsonic {
            endpoint: String,
            credential: CredentialRef,
            mode: SubsonicOpenMode,
        },
    }

    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum OwnedStorage {
        Local {
            path: String,
            placement: DbPlacement,
        },
    }

    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum ReplicaStorage {
        Local {
            path: String,
            placement: DbPlacement,
        },
        Replica,
    }

    pub(super) struct ConvertedRegistry {
        pub libraries: Vec<super::LibraryRecord>,
        pub last_open_record: Option<LibraryRecordId>,
    }

    fn catalog(placement: DbPlacement) -> CatalogPlacement {
        match placement {
            DbPlacement::Portable => CatalogPlacement::InMediaRoot,
            DbPlacement::Redirected { storage_key } => CatalogPlacement::Redirected(storage_key),
        }
    }

    pub(super) fn convert(data: &[u8]) -> anyhow::Result<ConvertedRegistry> {
        use super::LibraryRecord;

        let registry: Registry = serde_json::from_slice(data)?;
        anyhow::ensure!(registry.version == 2, "Expected v2 library registry");
        let libraries = registry
            .libraries
            .into_iter()
            .map(|record| {
                let (library_id, protocol, fs, catalog) = match record.kind {
                    Kind::Owned {
                        library_id,
                        storage: OwnedStorage::Local { path, placement },
                    } => (
                        Some(library_id),
                        ProtocolAdapter::Native,
                        vec![FsAdapter::Local { path }],
                        catalog(placement),
                    ),
                    Kind::RuneReplica {
                        library_id,
                        owner_fingerprint,
                        access_level,
                        connection_access,
                        storage,
                    } => {
                        let (fs, catalog) = match storage {
                            ReplicaStorage::Replica => (
                                vec![FsAdapter::RunePeer {
                                    fingerprint: owner_fingerprint.clone(),
                                }],
                                CatalogPlacement::ConfigReplica,
                            ),
                            ReplicaStorage::Local { path, placement } => (
                                vec![
                                    FsAdapter::Local { path },
                                    FsAdapter::RunePeer {
                                        fingerprint: owner_fingerprint.clone(),
                                    },
                                ],
                                catalog(placement),
                            ),
                        };
                        (
                            Some(library_id),
                            ProtocolAdapter::RuneForward {
                                owner_fingerprint,
                                mode: RuneForwardMode::Replica {
                                    access_level,
                                    connection_access,
                                },
                            },
                            fs,
                            catalog,
                        )
                    }
                    Kind::RuneRemoteControl { fingerprint } => (
                        None,
                        ProtocolAdapter::RuneForward {
                            owner_fingerprint: fingerprint,
                            mode: RuneForwardMode::RemoteControl,
                        },
                        Vec::new(),
                        CatalogPlacement::None,
                    ),
                    Kind::Subsonic {
                        endpoint,
                        credential,
                        mode,
                    } => (
                        None,
                        ProtocolAdapter::SubsonicTranslate {
                            endpoint,
                            credential,
                            mode,
                        },
                        Vec::new(),
                        CatalogPlacement::None,
                    ),
                };
                LibraryRecord {
                    record_id: record.record_id,
                    alias: record.alias,
                    library_id,
                    protocol,
                    fs,
                    catalog,
                }
            })
            .collect();
        Ok(ConvertedRegistry {
            libraries,
            last_open_record: registry.last_open_record,
        })
    }
}

fn write_v2_conversion(path: &Path, original: &[u8], file: &v2::ConvertedRegistry) -> Result<()> {
    let dir = path.parent().context("Registry has no parent directory")?;
    let backup = dir.join("libraries.json.v2.bak");
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&backup)
    {
        Ok(mut backup_file) => {
            if let Err(error) = backup_file.write_all(original) {
                drop(backup_file);
                let _ = fs::remove_file(&backup);
                return Err(error).context("Failed to write v2 registry backup");
            }
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).context("Failed to create v2 registry backup"),
    }
    let temp = dir.join(format!(".libraries-{}.tmp", Uuid::new_v4()));
    let data = serde_json::to_vec_pretty(&SavedRegistryFile {
        version: 3,
        libraries: file
            .libraries
            .iter()
            .map(|record| SavedRecord::Known(SavedLibraryRecord::new(record)))
            .collect(),
        last_open_record: file.last_open_record,
        removed_redirected_catalogs: None,
    })?;
    let result = (|| -> Result<()> {
        fs::write(&temp, data).context("Failed to write converted registry")?;
        fs::rename(&temp, path).context("Failed to replace converted registry")?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
#[derive(Serialize, Deserialize)]
struct PortableFile {
    version: u32,
    library_id: Uuid,
    alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    authority: Option<LegacyAuthority>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum LegacyAuthority {
    Owned,
    Hosted { fingerprint: String },
}

#[derive(Clone, Serialize, Deserialize)]
struct RemovedRedirectedCatalog {
    library_id: Uuid,
    authority: LegacyAuthority,
}
#[derive(Deserialize)]
struct Version {
    version: u32,
}

fn check_version(data: &[u8]) -> Result<()> {
    let version: Version = serde_json::from_slice(data).context("Invalid library file version")?;
    if version.version > 1 {
        bail!("Unsupported library file version {}", version.version);
    }
    Ok(())
}

/// The libraries known to this node, stored under its configuration directory.
#[derive(Clone)]
pub struct LibraryRegistry {
    pub libraries: Vec<LibraryRecord>,
    pub invalid: Vec<(LibraryRecordId, InvalidRecord)>,
    pub last_open_record: Option<LibraryRecordId>,
    // Removed local catalogs keep their identity outside the list of active registrations.
    removed_redirected_catalogs: BTreeMap<Uuid, RemovedRedirectedCatalog>,
    invalid_records: Vec<LibraryRecord>,
    /// Records this build cannot deserialize, kept as raw JSON and written back unchanged.
    /// Each is paired with the number of understood records that preceded it in the file.
    hidden_records: Vec<(usize, serde_json::Value)>,
    /// A last-open record that points at a hidden record, kept so a save does not drop it.
    /// If this build clears `last_open_record`, this value is written back.
    hidden_last_open_id: Option<LibraryRecordId>,
    path: PathBuf,
}

#[derive(Debug, thiserror::Error)]
#[error("Library registry reset required: old libraries.json moved to libraries.json.old")]
pub struct LibraryRegistryResetRequired;

fn validate_registry_version(data: &[u8]) -> Result<()> {
    let version: Version = serde_json::from_slice(data).context("Invalid library file version")?;
    match version.version {
        1 => Err(LibraryRegistryResetRequired.into()),
        2 | 3 => Ok(()),
        other => bail!("Unsupported library registry version {other}"),
    }
}
impl LibraryRegistry {
    /// Load the registry, converting v2 and moving v1 files aside because their format is ambiguous.
    /// Read the registry. A version 2 file is converted in memory only; it is
    /// written back as version 3 by the next write, which holds the writer lock.
    /// This must not take `REGISTRY_WRITE`: it is sync and runs on runtime threads
    /// while async writers hold that lock across awaits.
    pub fn load(config_dir: &Path) -> Result<Self> {
        Self::load_inner(config_dir, false)
    }

    /// Load for a writer that already holds `REGISTRY_WRITE`; persists a v2 conversion.
    fn load_locked(config_dir: &Path) -> Result<Self> {
        Self::load_inner(config_dir, true)
    }

    fn load_inner(config_dir: &Path, persist_conversion: bool) -> Result<Self> {
        let path = config_dir.join("libraries.json");
        let key = registry_cache_key(&path);
        let fingerprint = RegistryFingerprint::stat(&path);
        // A writer that persists a v2 conversion always reads the file itself, so a plain
        // load's cache entry cannot stand in for it.
        if !persist_conversion
            && let Some(fingerprint) = fingerprint
            && let Some(cached) = cached_registry(&key, fingerprint)
        {
            return Ok(cached);
        }
        #[cfg(test)]
        note_registry_read(&key);
        let mut hidden_records = Vec::new();
        let loaded = match fs::read(&path) {
            Ok(data) => match validate_registry_version(&data) {
                Ok(()) => {
                    let version: Version = serde_json::from_slice(&data)?;
                    if version.version == 2 {
                        let file = v2::convert(&data).context("Invalid v2 library registry")?;
                        if persist_conversion {
                            write_v2_conversion(&path, &data, &file)?;
                        }
                        (file.libraries, file.last_open_record, BTreeMap::new())
                    } else {
                        let file: RawRegistryFile =
                            serde_json::from_slice(&data).context("Invalid library registry")?;
                        let mut records = Vec::new();
                        for value in file.libraries {
                            match LibraryRecord::deserialize(&value) {
                                Ok(record) => records.push(record),
                                Err(error) => {
                                    warn!(
                                        "Hiding library record {} that this build cannot read: {error}",
                                        hidden_record_id(&value)
                                            .map_or("<unknown id>".to_owned(), |id| id
                                                .0
                                                .to_string())
                                    );
                                    hidden_records.push((records.len(), value));
                                }
                            }
                        }
                        (
                            records,
                            file.last_open_record,
                            file.removed_redirected_catalogs,
                        )
                    }
                }
                Err(error)
                    if error
                        .downcast_ref::<LibraryRegistryResetRequired>()
                        .is_some() =>
                {
                    let primary_backup = config_dir.join("libraries.json.old");
                    let old_path = if primary_backup.exists() {
                        config_dir.join(format!("libraries.json.old.{}", Uuid::new_v4()))
                    } else {
                        primary_backup
                    };
                    fs::rename(&path, &old_path)
                        .context("Failed to move old library registry aside")?;
                    warn!(
                        "Old library registry moved to {}; the registry was reset",
                        old_path.display()
                    );
                    (Vec::new(), None, BTreeMap::new())
                }
                Err(error) => return Err(error),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => (Vec::new(), None, BTreeMap::new()),
            Err(e) => return Err(e).context("Failed to read library registry"),
        };
        let (records, mut last_open_record, removed_redirected_catalogs) = loaded;
        let mut hidden_last_open_id = None;
        if let Some(id) = last_open_record
            && !records.iter().any(|record| record.record_id == id)
            && hidden_records
                .iter()
                .any(|(_, value)| hidden_record_id(value) == Some(id))
        {
            hidden_last_open_id = last_open_record.take();
        }
        let mut counts = HashMap::new();
        for record in &records {
            if let Some(id) = record.library_id {
                *counts.entry(id).or_insert(0usize) += 1;
            }
        }
        let mut libraries = Vec::new();
        let mut invalid = Vec::new();
        let mut invalid_records = Vec::new();
        for record in records {
            let result = if record
                .library_id
                .is_some_and(|id| counts.get(&id).copied().unwrap_or_default() > 1)
            {
                Err(InvalidRecord::DuplicateLibraryId)
            } else {
                record.validate()
            };
            match result {
                Ok(()) => libraries.push(record),
                Err(error) => {
                    invalid.push((record.record_id, error));
                    invalid_records.push(record);
                }
            }
        }
        let invalid_ids: HashSet<_> = invalid.iter().map(|(id, _)| *id).collect();
        libraries.retain(|record| !invalid_ids.contains(&record.record_id));
        let registry = Self {
            libraries,
            invalid,
            invalid_records,
            hidden_records,
            hidden_last_open_id,
            last_open_record,
            removed_redirected_catalogs,
            path,
        };
        // Cache under the fingerprint taken before the read: when the file changes while
        // it is being read, the stored fingerprint no longer matches and the next load
        // reads the file again. `save` replaces the entry itself, which also covers its
        // own writes on filesystems whose timestamps are too coarse for a new fingerprint.
        if let Some(fingerprint) = fingerprint {
            cache_registry(key, fingerprint, &registry);
        }
        Ok(registry)
    }
    pub fn record(&self, record_id: LibraryRecordId) -> Result<&LibraryRecord> {
        if let Some((_, invalid)) = self.invalid.iter().find(|(id, _)| *id == record_id) {
            return Err(Error::new(*invalid));
        }
        self.libraries
            .iter()
            .find(|record| record.record_id == record_id)
            .context("Library record is not registered on this node")
    }

    /// Iterate over records that were retained because their configuration is invalid.
    pub fn invalid_records(&self) -> impl Iterator<Item = (&LibraryRecord, InvalidRecord)> {
        self.invalid_records.iter().filter_map(|record| {
            self.invalid
                .iter()
                .find(|(record_id, _)| *record_id == record.record_id)
                .map(|(_, reason)| (record, *reason))
        })
    }

    pub fn catalog(&self, library_id: Uuid) -> Result<&LibraryRecord> {
        self.libraries
            .iter()
            .find(|record| record.catalog_library_id() == Some(library_id))
            .context("Catalog library is not registered on this node")
    }

    pub fn catalogs(&self) -> impl Iterator<Item = &LibraryRecord> {
        self.libraries
            .iter()
            .filter(|record| record.catalog_library_id().is_some())
    }

    pub fn validate(&self) -> Result<(), InvalidRecord> {
        let mut seen = HashSet::new();
        for record in &self.libraries {
            record.validate()?;
            if let Some(id) = record.library_id
                && !seen.insert(id)
            {
                return Err(InvalidRecord::DuplicateLibraryId);
            }
        }
        Ok(())
    }

    /// Resolve a config-local replica by its catalog identity.
    pub fn replica(&self, library_id: Uuid) -> Result<&LibraryRecord> {
        let record = self.catalog(library_id)?;
        ensure!(
            matches!(
                record.protocol,
                ProtocolAdapter::RuneForward {
                    mode: RuneForwardMode::Replica { .. },
                    ..
                }
            ),
            "Library is not a config-local replica"
        );
        Ok(record)
    }
    /// Load, modify and persist a registry under the process-wide writer lock.
    pub async fn update<T>(
        config_dir: &Path,
        change: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let _guard = REGISTRY_WRITE.lock().await;
        let mut registry = Self::load_locked(config_dir)?;
        let before = registry.libraries.clone();
        let before_invalid_records = registry.invalid_records.clone();
        let before_last_open_record = registry.last_open_record;
        let result = change(&mut registry)?;
        if registry.libraries != before
            || registry.invalid_records != before_invalid_records
            || registry.last_open_record != before_last_open_record
        {
            registry.validate().map_err(Error::new)?;
            for record in &registry.libraries {
                let changed =
                    before.iter().find(|old| old.record_id == record.record_id) != Some(record);
                if changed
                    && record.library_id.is_some_and(|id| {
                        registry
                            .invalid_records
                            .iter()
                            .any(|invalid| invalid.library_id == Some(id))
                    })
                {
                    return Err(Error::new(InvalidRecord::DuplicateLibraryId));
                }
            }
            registry.save()?;
        }
        Ok(result)
    }

    /// The libraries whose per-library background sync switch was off in a file written before
    /// the automatic sync switches became global. Such a library was also refused to other
    /// devices, so the caller has to keep refusing it by other means and then call `rewrite`,
    /// after which the library is no longer reported. Call this before the first registry
    /// write: a write converts a version 2 file, which drops the switches.
    ///
    /// This reads the file without the writer lock and changes nothing.
    pub fn legacy_background_sync_disabled(config_dir: &Path) -> Result<Vec<Uuid>> {
        let data = match fs::read(config_dir.join("libraries.json")) {
            Ok(data) => data,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context("Failed to read library registry"),
        };
        let file: serde_json::Value =
            serde_json::from_slice(&data).context("Invalid library registry")?;
        let Some(version) = file.get("version").and_then(serde_json::Value::as_u64) else {
            return Ok(Vec::new());
        };
        let Some(records) = file.get("libraries").and_then(serde_json::Value::as_array) else {
            return Ok(Vec::new());
        };
        Ok(records
            .iter()
            .filter_map(|record| legacy_background_sync_disabled_library(version, record))
            .collect())
    }

    /// Write the registry back in this build's format without changing a record.
    pub async fn rewrite(config_dir: &Path) -> Result<()> {
        let _guard = REGISTRY_WRITE.lock().await;
        Self::load_locked(config_dir)?.save()
    }

    /// Remove one node-local record without changing its catalog or storage files.
    ///
    /// Every credential the record references is removed before the record. If any of
    /// them cannot be removed, the record stays registered so the removal can be retried.
    /// This includes an unreadable credential store: the record cannot be removed until
    /// the store can be read again.
    pub async fn remove_record(
        config_dir: &Path,
        record_id: LibraryRecordId,
        credentials: &CredentialStore,
    ) -> Result<bool> {
        // The credentials go first: until the record is dropped it remains the durable
        // reference, so a failed removal can be retried instead of orphaning a secret.
        let registry = Self::load(config_dir)?;
        let references = registry
            .libraries
            .iter()
            .chain(registry.invalid_records.iter())
            .find(|record| record.record_id == record_id)
            .map(record_credentials)
            .unwrap_or_default();
        for credential in references {
            match credentials.remove(credential).await {
                Ok(()) | Err(CredentialStoreError::CredentialMissing(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Self::update(config_dir, |registry| {
            if let Some(index) = registry
                .libraries
                .iter()
                .position(|record| record.record_id == record_id)
            {
                let record = registry.libraries.remove(index);
                if let CatalogPlacement::Redirected(storage_key) = record.catalog
                    && record.local_folder_path().is_some()
                    && let Some(library_id) = record.catalog_library_id()
                {
                    let authority = local_authority(&record);
                    registry.removed_redirected_catalogs.insert(
                        storage_key,
                        RemovedRedirectedCatalog {
                            library_id,
                            authority,
                        },
                    );
                }
                if registry.last_open_record == Some(record_id) {
                    registry.last_open_record = None;
                }
                return Ok(true);
            }
            let Some(index) = registry
                .invalid_records
                .iter()
                .position(|record| record.record_id == record_id)
            else {
                return Ok(false);
            };
            registry.invalid_records.remove(index);
            registry.invalid.retain(|(id, _)| *id != record_id);
            Ok(true)
        })
        .await
    }

    /// Record an authority's current grant on its replica.
    pub async fn set_access_level(
        config_dir: &Path,
        library_id: Uuid,
        fingerprint: &str,
        level: LibraryAccess,
    ) -> Result<bool> {
        Self::update(config_dir, |registry| {
            let Some(library) = registry.libraries.iter_mut().find(|library| {
                library.library_id == Some(library_id) && matches!(&library.protocol, ProtocolAdapter::RuneForward { owner_fingerprint, mode: RuneForwardMode::Replica { .. } } if owner_fingerprint == fingerprint)
            }) else {
                return Ok(false);
            };
            let ProtocolAdapter::RuneForward { mode: RuneForwardMode::Replica { access_level, .. }, .. } = &mut library.protocol else { unreachable!() };
            let changed = *access_level != Some(level);
            *access_level = Some(level);
            Ok(changed)
        })
        .await
    }

    /// Record an authority's current connection grant on its replica.
    pub async fn set_connection_access(
        config_dir: &Path,
        library_id: Uuid,
        fingerprint: &str,
        access: LibraryConnectionAccess,
    ) -> Result<bool> {
        Self::update(config_dir, |registry| {
            let Some(library) = registry.libraries.iter_mut().find(|library| {
                library.library_id == Some(library_id) && matches!(&library.protocol, ProtocolAdapter::RuneForward { owner_fingerprint, mode: RuneForwardMode::Replica { .. } } if owner_fingerprint == fingerprint)
            }) else {
                return Ok(false);
            };
            let ProtocolAdapter::RuneForward { mode: RuneForwardMode::Replica { connection_access, .. }, .. } = &mut library.protocol else { unreachable!() };
            let changed = *connection_access != Some(access);
            *connection_access = Some(access);
            Ok(changed)
        })
        .await
    }

    /// Register a trusted Rune peer as a remote-control endpoint.
    pub async fn register_remote_control(
        config_dir: &Path,
        fingerprint: &str,
        alias: &str,
    ) -> Result<LibraryRecord> {
        Self::update(config_dir, |registry| {
            if let Some(record) = registry.libraries.iter().find(|record| {
                matches!(&record.protocol, ProtocolAdapter::RuneForward { owner_fingerprint: stored, mode: RuneForwardMode::RemoteControl } if stored == fingerprint)
            }) {
                return Ok(record.clone());
            }
            let record = LibraryRecord {
                record_id: LibraryRecordId(Uuid::new_v4()),
                alias: alias.to_owned(),
                library_id: None,
                protocol: ProtocolAdapter::RuneForward { owner_fingerprint: fingerprint.to_owned(), mode: RuneForwardMode::RemoteControl },
                fs: Vec::new(), catalog: CatalogPlacement::None,
            };
            record.validate()?;
            registry.libraries.push(record.clone());
            Ok(record)
        }).await
    }

    /// Register a remote streaming service library advertised by a trusted Rune Device.
    pub async fn register_peer_service(
        config_dir: &Path,
        fingerprint: &str,
        remote_library_id: Uuid,
        alias: &str,
    ) -> Result<LibraryRecord> {
        Self::update(config_dir, |registry| {
            if let Some(existing) = registry.libraries.iter_mut().find(|record| {
                matches!(
                    &record.protocol,
                    ProtocolAdapter::RuneForward {
                        owner_fingerprint,
                        mode: RuneForwardMode::Service { library_id },
                    } if owner_fingerprint == fingerprint && *library_id == remote_library_id
                )
            }) {
                if existing.alias.is_empty() && !alias.is_empty() {
                    existing.alias = alias.to_owned();
                }
                return Ok(existing.clone());
            }
            let record = LibraryRecord {
                record_id: LibraryRecordId(Uuid::new_v4()),
                alias: alias.to_owned(),
                library_id: None,
                protocol: ProtocolAdapter::RuneForward {
                    owner_fingerprint: fingerprint.to_owned(),
                    mode: RuneForwardMode::Service {
                        library_id: remote_library_id,
                    },
                },
                fs: Vec::new(),
                catalog: CatalogPlacement::None,
            };
            record.validate()?;
            registry.libraries.push(record.clone());
            Ok(record)
        })
        .await
    }

    /// Reload for a writer that already holds `REGISTRY_WRITE`; persists a v2 conversion.
    fn reload(&mut self) -> Result<()> {
        *self = Self::load_locked(
            self.path
                .parent()
                .context("Registry has no parent directory")?,
        )?;
        Ok(())
    }

    // Callers hold REGISTRY_WRITE across load, modification and atomic replacement.
    fn save(&self) -> Result<()> {
        self.validate().map_err(Error::new)?;
        let dir = self
            .path
            .parent()
            .context("Registry has no parent directory")?;
        fs::create_dir_all(dir).context("Failed to create registry directory")?;
        match fs::read(&self.path) {
            Ok(data) => {
                let version: Version =
                    serde_json::from_slice(&data).context("Invalid library file version")?;
                if version.version == 1 {
                    bail!(LibraryRegistryResetRequired);
                }
                ensure!(
                    version.version == 3,
                    "Unsupported library registry version {}",
                    version.version
                );
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("Failed to read library registry before saving"),
        }
        let temp = dir.join(format!(".libraries-{}.tmp", Uuid::new_v4()));
        let mut libraries: Vec<SavedRecord> = self
            .libraries
            .iter()
            .chain(self.invalid_records.iter())
            .map(|record| SavedRecord::Known(SavedLibraryRecord::new(record)))
            .collect();
        // Put each hidden record back after the same number of understood records
        // that preceded it when loaded, or at the end if some were removed since.
        for (offset, (anchor, value)) in self.hidden_records.iter().enumerate() {
            libraries.insert(
                (anchor + offset).min(libraries.len()),
                SavedRecord::Hidden(value),
            );
        }
        let data = serde_json::to_vec_pretty(&SavedRegistryFile {
            version: 3,
            libraries,
            last_open_record: self.last_open_record.or(self.hidden_last_open_id),
            removed_redirected_catalogs: (!self.removed_redirected_catalogs.is_empty())
                .then_some(&self.removed_redirected_catalogs),
        })?;
        let result = (|| -> Result<()> {
            fs::write(&temp, data).context("Failed to write temporary registry")?;
            fs::rename(&temp, &self.path).context("Failed to replace registry")?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result?;
        // Replace the cache entry with the state just written, so the next load sees it
        // immediately even when this write shares its fingerprint with the previous file.
        if let Some(fingerprint) = RegistryFingerprint::stat(&self.path) {
            cache_registry(registry_cache_key(&self.path), fingerprint, self);
        }
        Ok(())
    }
}

fn local_authority(record: &LibraryRecord) -> LegacyAuthority {
    match record.owner_fingerprint() {
        Some(fingerprint) => LegacyAuthority::Hosted {
            fingerprint: fingerprint.to_owned(),
        },
        None => LegacyAuthority::Owned,
    }
}

pub(crate) async fn registry_write_guard() -> MutexGuard<'static, ()> {
    REGISTRY_WRITE.lock().await
}

/// The namespace a portable catalog already records, read without opening it as a
/// library. `None` when the file holds no catalog yet, so a new folder still gets a
/// fresh identity. Recovery only runs SELECT queries and never migrates the catalog.
async fn recorded_portable_namespace(fsio: &FsIo, db_file: &Path) -> Result<Option<Uuid>> {
    // A document-provider catalog has no local path of its own; SQLite needs the
    // one the provider exposes for it.
    let local_path = fsio
        .ensure_sqlite_path(db_file)
        .await
        .context("Failed to reach catalog to recover its identity")?;
    recorded_local_sqlite_namespace(&local_path).await
}

async fn recorded_local_sqlite_namespace(local_path: &Path) -> Result<Option<Uuid>> {
    use sea_orm::sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
    let readonly_result: Result<Option<Uuid>> = async {
        let mut connection = SqliteConnectOptions::new()
            .filename(local_path)
            .read_only(true)
            .busy_timeout(Duration::from_secs(5))
            .connect()
            .await?;
        let namespace = query_portable_namespace(&mut connection).await;
        let _ = connection.close().await;
        namespace
    }
    .await;
    match readonly_result {
        Ok(namespace) => Ok(namespace),
        Err(readonly_err) => {
            // An unclean shutdown in WAL mode leaves frames a read-only handle
            // cannot replay, the same limitation recorded_migrations works around.
            let mut wal_os = local_path.as_os_str().to_os_string();
            wal_os.push("-wal");
            if !PathBuf::from(wal_os).exists() {
                return Err(readonly_err).context("Failed to open catalog to recover its identity");
            }
            warn!(
                "Read-only identity check failed on WAL database ({readonly_err:#}); retrying with WAL recovery"
            );
            let mut connection = SqliteConnectOptions::new()
                .filename(local_path)
                .create_if_missing(false)
                .busy_timeout(Duration::from_secs(5))
                .connect()
                .await
                .context("Failed to open catalog to recover its identity")?;
            let namespace = query_portable_namespace(&mut connection).await;
            let _ = connection.close().await;
            namespace
        }
    }
}

async fn query_portable_namespace(
    connection: &mut sea_orm::sqlx::SqliteConnection,
) -> Result<Option<Uuid>> {
    let has_meta: Option<String> = sea_orm::sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'sync_meta'",
    )
    .fetch_optional(&mut *connection)
    .await?;
    if has_meta.is_none() {
        return Ok(None);
    }
    let row: Option<(Vec<u8>,)> =
        sea_orm::sqlx::query_as("SELECT namespace FROM sync_meta ORDER BY namespace ASC LIMIT 1")
            .fetch_optional(&mut *connection)
            .await?;
    match row {
        Some((bytes,)) => Ok(Some(Uuid::from_slice(&bytes)?)),
        None => Ok(None),
    }
}

/// Resolve a local library when redirected catalogs use the registry directory as their root.
pub async fn resolve_library(
    fsio: &FsIo,
    registry: &mut LibraryRegistry,
    root: &str,
    alias: &str,
    mode: StorageMode,
) -> Result<LibraryRecord> {
    let db_root = registry
        .path
        .parent()
        .context("Library registry has no directory")?
        .to_owned();
    resolve_library_with_db_root(fsio, registry, &db_root, root, alias, mode).await
}

/// Resolve a local library when redirected catalogs are stored outside the registry directory.
pub async fn resolve_library_with_db_root(
    fsio: &FsIo,
    registry: &mut LibraryRegistry,
    db_root: &Path,
    root: &str,
    alias: &str,
    mode: StorageMode,
) -> Result<LibraryRecord> {
    resolve_library_with_db_root_with_options(fsio, registry, db_root, root, alias, mode, false)
        .await
}

/// Resolve a local library with explicit options for adopting unrecorded legacy redirected catalogs.
pub async fn resolve_library_with_db_root_with_options(
    fsio: &FsIo,
    registry: &mut LibraryRegistry,
    db_root: &Path,
    root: &str,
    alias: &str,
    mode: StorageMode,
    adopt_legacy_redirect: bool,
) -> Result<LibraryRecord> {
    let _guard = REGISTRY_WRITE.lock().await;
    registry.reload()?;
    let rune_dir = if cfg!(target_os = "android") && root.starts_with("content://") {
        PathBuf::from(".rune")
    } else {
        Path::new(root).join(".rune")
    };
    let descriptor_path = rune_dir.join("library.json");
    let mut portable = None;
    let mut restored_authority = None;
    let (id, placement) = match mode {
        StorageMode::Portable => {
            let file = if fsio.exists(&descriptor_path)? {
                let data = fsio
                    .read(&descriptor_path)
                    .context("Failed to read library descriptor")?;
                check_version(&data)?;
                serde_json::from_slice::<PortableFile>(&data)
                    .context("Invalid library descriptor")?
            } else {
                // A catalog that outlived its descriptor still records its namespace;
                // recover that identity instead of minting a new one and stranding replicas.
                let db_file = rune_dir.join(MAIN_DATABASE_FILE);
                let recovered = if fsio.exists(&db_file)? {
                    recorded_portable_namespace(fsio, &db_file).await?
                } else {
                    None
                };
                PortableFile {
                    version: 1,
                    library_id: recovered.unwrap_or_else(Uuid::new_v4),
                    alias: String::new(),
                    authority: None,
                }
            };
            let id = file.library_id;
            portable = Some(file);
            (id, DbPlacement::Portable)
        }
        StorageMode::Redirected(key) => {
            let registered_id = registry
                .libraries
                .iter()
                .find(|entry| {
                    entry.db_placement() == Some(DbPlacement::Redirected { storage_key: key })
                })
                .and_then(LibraryRecord::catalog_library_id);
            let id = match registered_id {
                Some(id) => id,
                None => match registry.removed_redirected_catalogs.get(&key) {
                    Some(removed) => {
                        let id = removed.library_id;
                        ensure!(
                            !registry
                                .libraries
                                .iter()
                                .any(|entry| entry.catalog_library_id() == Some(id)),
                            "Catalog {id} is already registered at another storage location"
                        );
                        restored_authority = Some(removed.authority.clone());
                        id
                    }
                    None => {
                        let path = redirected_db_dir(db_root, key).join(MAIN_DATABASE_FILE);
                        if path.try_exists()? {
                            if !adopt_legacy_redirect {
                                return Err(crate::error::OrphanedRedirectCatalog { path }.into());
                            }
                            if registry.invalid_records.iter().any(|invalid| {
                                invalid.db_placement()
                                    == Some(DbPlacement::Redirected { storage_key: key })
                            }) {
                                return Err(crate::error::OrphanedRedirectCatalog { path }.into());
                            }
                            let recovered = recorded_local_sqlite_namespace(&path).await?;
                            if let Some(ns) = recovered {
                                if registry
                                    .libraries
                                    .iter()
                                    .chain(registry.invalid_records.iter())
                                    .any(|entry| entry.catalog_library_id() == Some(ns))
                                {
                                    return Err(
                                        crate::error::OrphanedRedirectCatalog { path }.into()
                                    );
                                }
                                ns
                            } else {
                                Uuid::new_v4()
                            }
                        } else {
                            Uuid::new_v4()
                        }
                    }
                },
            };
            (id, DbPlacement::Redirected { storage_key: key })
        }
    };
    let authority = portable
        .as_ref()
        .map(|file| file.authority.clone().unwrap_or(LegacyAuthority::Owned))
        .or(restored_authority)
        .or_else(|| {
            registry
                .libraries
                .iter()
                .find(|entry| entry.catalog_library_id() == Some(id))
                .map(local_authority)
        })
        .unwrap_or(LegacyAuthority::Owned);
    let stored_alias = registry
        .libraries
        .iter()
        .find(|entry| entry.catalog_library_id() == Some(id))
        .map(|entry| entry.alias.as_str())
        .or_else(|| portable.as_ref().map(|file| file.alias.as_str()))
        .unwrap_or_default();
    let alias = if alias.is_empty() {
        stored_alias
    } else {
        alias
    }
    .to_owned();
    if let Some(mut file) = portable {
        file.alias.clone_from(&alias);
        fsio.create_dir_all(&rune_dir)
            .context("Failed to create library directory")?;
        let data = serde_json::to_vec_pretty(&file)?;
        // Install through a sibling temp file so a crash cannot leave a catalog
        // whose descriptor is half-written or missing.
        let temp = rune_dir.join(format!(".library-{}.tmp", Uuid::new_v4()));
        fsio.write(&temp, &data)
            .await
            .context("Failed to write library descriptor")?;
        match fsio.rename_file(&temp, &descriptor_path).await {
            Ok(()) => {}
            Err(fsio::FileIoError::NotSupported(_)) => {
                let _ = fsio.remove_file(&temp).await;
                fsio.write(&descriptor_path, &data)
                    .await
                    .context("Failed to write library descriptor")?;
            }
            Err(error) => {
                let _ = fsio.remove_file(&temp).await;
                return Err(Error::new(error).context("Failed to install library descriptor"));
            }
        }
    }
    let existing = registry
        .libraries
        .iter()
        .find(|entry| entry.catalog_library_id() == Some(id));
    // Opening a replica's folder by path must not turn it into a path entry.
    // Opening a replica folder by path must not turn it into a local path record.
    let was_replica = matches!(
        existing.map(|record| &record.catalog),
        Some(CatalogPlacement::ConfigReplica)
    );
    let record_id = existing
        .map(|record| record.record_id)
        .unwrap_or(LibraryRecordId(Uuid::new_v4()));
    let catalog = match placement {
        DbPlacement::Portable => {
            if was_replica {
                CatalogPlacement::ConfigReplica
            } else {
                CatalogPlacement::InMediaRoot
            }
        }
        DbPlacement::Redirected { storage_key } => CatalogPlacement::Redirected(storage_key),
    };
    let (protocol, fs) = match authority {
        LegacyAuthority::Owned => (
            ProtocolAdapter::Native,
            vec![FsAdapter::Local {
                path: root.to_owned(),
            }],
        ),
        LegacyAuthority::Hosted { fingerprint } => {
            let access_level = existing.and_then(LibraryRecord::access_level);
            let connection_access = existing.and_then(LibraryRecord::connection_access);
            let mut adapters = Vec::new();
            if !was_replica {
                adapters.push(FsAdapter::Local {
                    path: root.to_owned(),
                });
            }
            adapters.push(FsAdapter::RunePeer {
                fingerprint: fingerprint.clone(),
            });
            (
                ProtocolAdapter::RuneForward {
                    owner_fingerprint: fingerprint,
                    mode: RuneForwardMode::Replica {
                        access_level,
                        connection_access,
                    },
                },
                adapters,
            )
        }
    };
    let record = LibraryRecord {
        record_id,
        alias,
        library_id: Some(id),
        protocol,
        fs,
        catalog,
    };
    record.validate().map_err(Error::new)?;
    if registry
        .invalid_records
        .iter()
        .any(|invalid| invalid.library_id == Some(id))
    {
        return Err(Error::new(InvalidRecord::DuplicateLibraryId));
    }
    registry.libraries.retain(|entry| {
        let collision = entry.catalog_library_id() != Some(id)
            && record.root(Path::new("")) == entry.root(Path::new(""));
        if collision {
            warn!(
                "Removing stale library {} for path {}",
                entry.catalog_library_id().unwrap_or_default(),
                root
            );
        }
        entry.catalog_library_id() != Some(id) && !collision
    });
    registry.libraries.push(record.clone());
    if let CatalogPlacement::Redirected(key) = record.catalog {
        registry.removed_redirected_catalogs.remove(&key);
    }
    registry.validate().map_err(Error::new)?;
    registry.save()?;
    Ok(record)
}

/// Register a remote library in a single Portable folder in this node's config directory.
///
/// A folder whose hosted descriptor names another identity or authority is a copy this node
/// can no longer sync, left by a removed replica; it is reset so the library can be added.
/// A folder a record still roots at, or one holding a local library's catalog, is never reset.
pub async fn create_replica(
    config_dir: &Path,
    registry: &mut LibraryRegistry,
    library_id: Uuid,
    alias: &str,
    authority_fingerprint: &str,
) -> Result<LibraryRecord> {
    let _guard = REGISTRY_WRITE.lock().await;
    registry.reload()?;
    if let Some(existing) = registry
        .libraries
        .iter()
        .find(|entry| entry.catalog_library_id() == Some(library_id))
    {
        if matches!(existing.protocol, ProtocolAdapter::Native) {
            bail!("Cannot create a replica of a library this node owns");
        }
        if !matches!(&existing.protocol, ProtocolAdapter::RuneForward { owner_fingerprint, mode: RuneForwardMode::Replica { .. } } if owner_fingerprint == authority_fingerprint)
        {
            bail!("Library already has a different authority");
        }
        return Ok(existing.clone());
    }
    if registry
        .invalid_records
        .iter()
        .any(|record| record.library_id == Some(library_id))
    {
        return Err(Error::new(InvalidRecord::DuplicateLibraryId));
    }
    let root = replica_root(config_dir, library_id);
    let rune_dir = root.join(".rune");
    let path = rune_dir.join("library.json");
    let authority = LegacyAuthority::Hosted {
        fingerprint: authority_fingerprint.to_owned(),
    };
    let fresh_descriptor = || -> Result<PortableFile> {
        fs::create_dir_all(&rune_dir).context("Failed to create replica directory")?;
        let file = PortableFile {
            version: 1,
            library_id,
            alias: alias.to_owned(),
            authority: Some(authority.clone()),
        };
        fs::write(&path, serde_json::to_vec_pretty(&file)?)
            .context("Failed to write replica descriptor")?;
        Ok(file)
    };
    let file = match fs::read(&path) {
        Ok(data) => {
            check_version(&data)?;
            let file: PortableFile =
                serde_json::from_slice(&data).context("Invalid replica descriptor")?;
            if file.library_id == library_id && file.authority.as_ref() == Some(&authority) {
                file
            } else {
                let hosted = matches!(file.authority, Some(LegacyAuthority::Hosted { .. }));
                let in_use = registry
                    .libraries
                    .iter()
                    .chain(registry.invalid_records.iter())
                    .any(|entry| {
                        entry
                            .root(config_dir)
                            .is_some_and(|entry_root| entry_root == root)
                    });
                if !hosted || in_use {
                    bail!("Replica folder has a different identity or authority");
                }
                warn!(
                    "Resetting the replica folder of library {library_id}: its descriptor names a different identity or authority"
                );
                fs::remove_dir_all(&root).context("Failed to reset the stale replica folder")?;
                fresh_descriptor()?
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => fresh_descriptor()?,
        Err(error) => return Err(error).context("Failed to read replica descriptor"),
    };
    let record = LibraryRecord {
        record_id: LibraryRecordId(Uuid::new_v4()),
        alias: file.alias,
        library_id: Some(library_id),
        protocol: ProtocolAdapter::RuneForward {
            owner_fingerprint: authority_fingerprint.to_owned(),
            mode: RuneForwardMode::Replica {
                access_level: None,
                connection_access: None,
            },
        },
        fs: vec![FsAdapter::RunePeer {
            fingerprint: authority_fingerprint.to_owned(),
        }],
        catalog: CatalogPlacement::ConfigReplica,
    };
    record.validate().map_err(Error::new)?;
    registry.libraries.push(record.clone());
    registry.validate().map_err(Error::new)?;
    if let Err(error) = registry.save() {
        registry.libraries.pop();
        return Err(error);
    }
    Ok(record)
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;
    use tempfile::TempDir;

    struct Fixture {
        dir: TempDir,
        fsio: FsIo,
        registry: LibraryRegistry,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let registry = LibraryRegistry::load(dir.path()).unwrap();
            Self {
                dir,
                fsio: FsIo::new(),
                registry,
            }
        }
        fn root(&self, name: &str) -> String {
            let path = self.dir.path().join(name);
            fs::create_dir_all(path.join(".rune")).unwrap();
            path.to_str().unwrap().to_owned()
        }
        async fn resolve(&mut self, root: &str, alias: &str, mode: StorageMode) -> LibraryRecord {
            resolve_library(&self.fsio, &mut self.registry, root, alias, mode)
                .await
                .unwrap()
        }
    }

    fn native_record(id: Uuid, path: &str) -> LibraryRecord {
        LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Owned".into(),
            library_id: Some(id),
            protocol: ProtocolAdapter::Native,
            fs: vec![FsAdapter::Local { path: path.into() }],
            catalog: CatalogPlacement::InMediaRoot,
        }
    }

    fn replica_record(id: Uuid, fingerprint: &str) -> LibraryRecord {
        LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Replica".into(),
            library_id: Some(id),
            protocol: ProtocolAdapter::RuneForward {
                owner_fingerprint: fingerprint.into(),
                mode: RuneForwardMode::Replica {
                    access_level: None,
                    connection_access: None,
                },
            },
            fs: vec![FsAdapter::RunePeer {
                fingerprint: fingerprint.into(),
            }],
            catalog: CatalogPlacement::ConfigReplica,
        }
    }

    fn remote_control_record(fingerprint: &str) -> LibraryRecord {
        LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Control".into(),
            library_id: None,
            protocol: ProtocolAdapter::RuneForward {
                owner_fingerprint: fingerprint.into(),
                mode: RuneForwardMode::RemoteControl,
            },
            fs: Vec::new(),
            catalog: CatalogPlacement::None,
        }
    }

    fn subsonic_record(credential: CredentialRef, mode: SubsonicOpenMode) -> LibraryRecord {
        LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Subsonic".into(),
            library_id: None,
            protocol: ProtocolAdapter::SubsonicTranslate {
                endpoint: "https://music.example".into(),
                credential,
                mode,
            },
            fs: Vec::new(),
            catalog: CatalogPlacement::None,
        }
    }

    fn apple_music_record() -> LibraryRecord {
        LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Apple Music".into(),
            library_id: None,
            protocol: ProtocolAdapter::AppleMusic,
            fs: Vec::new(),
            catalog: CatalogPlacement::None,
        }
    }

    fn write_v2_registry_fixture(dir: &Path) -> Vec<u8> {
        let data = br#"{
  "version": 2,
  "libraries": [
    {"record_id":"00000000-0000-0000-0000-000000000001","alias":"Owned portable","kind":{"type":"owned","library_id":"10000000-0000-0000-0000-000000000001","storage":{"type":"local","path":"/music/portable","placement":{"type":"portable"}},"background_sync":true}},
    {"record_id":"00000000-0000-0000-0000-000000000002","alias":"Owned redirected","kind":{"type":"owned","library_id":"10000000-0000-0000-0000-000000000002","storage":{"type":"local","path":"/music/redirected","placement":{"type":"redirected","storage_key":"20000000-0000-0000-0000-000000000002"}},"background_sync":false}},
    {"record_id":"00000000-0000-0000-0000-000000000003","alias":"Replica config","kind":{"type":"rune_replica","library_id":"10000000-0000-0000-0000-000000000003","owner_fingerprint":"owner-config","access_level":"ReadWrite","connection_access":"ViewEdit","background_sync":true,"storage":{"type":"replica"}}},
    {"record_id":"00000000-0000-0000-0000-000000000004","alias":"Replica local","kind":{"type":"rune_replica","library_id":"10000000-0000-0000-0000-000000000004","owner_fingerprint":"owner-local","access_level":"Read","connection_access":"View","background_sync":false,"storage":{"type":"local","path":"/music/legacy","placement":{"type":"redirected","storage_key":"20000000-0000-0000-0000-000000000004"}}}},
    {"record_id":"00000000-0000-0000-0000-000000000005","alias":"Remote control","kind":{"type":"rune_remote_control","fingerprint":"remote-owner"}},
    {"record_id":"00000000-0000-0000-0000-000000000006","alias":"Subsonic","kind":{"type":"subsonic","endpoint":"https://music.example","credential":"30000000-0000-0000-0000-000000000006","mode":"play_on_this_device"}}
  ],
  "last_open_record":"00000000-0000-0000-0000-000000000004"
}"#;
        fs::write(dir.join("libraries.json"), data).unwrap();
        data.to_vec()
    }

    #[tokio::test]
    async fn v2_registry_converts_all_record_kinds_and_keeps_backup() {
        let dir = TempDir::new().unwrap();
        let original = write_v2_registry_fixture(dir.path());

        let registry = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(registry.libraries.len(), 6);
        assert!(registry.invalid.is_empty());
        assert_eq!(
            registry
                .libraries
                .iter()
                .map(|record| record.record_id)
                .collect::<Vec<_>>(),
            (1..=6)
                .map(|id| LibraryRecordId(Uuid::from_u128(id)))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            registry.last_open_record,
            Some(LibraryRecordId(
                Uuid::parse_str("00000000-0000-0000-0000-000000000004").unwrap()
            ))
        );
        assert_eq!(registry.libraries[0].protocol, ProtocolAdapter::Native);
        assert_eq!(
            registry.libraries[0].fs,
            vec![FsAdapter::Local {
                path: "/music/portable".into()
            }]
        );
        assert_eq!(registry.libraries[0].catalog, CatalogPlacement::InMediaRoot);
        assert_eq!(
            registry.libraries[1].catalog,
            CatalogPlacement::Redirected(
                Uuid::parse_str("20000000-0000-0000-0000-000000000002").unwrap()
            )
        );
        assert_eq!(
            registry.libraries[2].fs,
            vec![FsAdapter::RunePeer {
                fingerprint: "owner-config".into()
            }]
        );
        assert_eq!(
            registry.libraries[2].catalog,
            CatalogPlacement::ConfigReplica
        );
        assert_eq!(
            registry.libraries[2].access_level(),
            Some(LibraryAccess::ReadWrite)
        );
        assert_eq!(
            registry.libraries[2].connection_access(),
            Some(LibraryConnectionAccess::ViewEdit)
        );
        assert_eq!(
            registry.libraries[3].fs,
            vec![
                FsAdapter::Local {
                    path: "/music/legacy".into()
                },
                FsAdapter::RunePeer {
                    fingerprint: "owner-local".into()
                }
            ]
        );
        assert_eq!(
            registry.libraries[3].catalog,
            CatalogPlacement::Redirected(
                Uuid::parse_str("20000000-0000-0000-0000-000000000004").unwrap()
            )
        );
        assert!(matches!(
            registry.libraries[4].protocol,
            ProtocolAdapter::RuneForward {
                mode: RuneForwardMode::RemoteControl,
                ..
            }
        ));
        assert_eq!(registry.libraries[4].catalog, CatalogPlacement::None);
        assert!(
            matches!(&registry.libraries[5].protocol, ProtocolAdapter::SubsonicTranslate { endpoint, mode: SubsonicOpenMode::PlayOnThisDevice, .. } if endpoint == "https://music.example")
        );
        assert!(
            matches!(&registry.libraries[5].protocol, ProtocolAdapter::SubsonicTranslate { credential, .. } if credential == &CredentialRef(Uuid::parse_str("30000000-0000-0000-0000-000000000006").unwrap()))
        );
        // A plain load only converts in memory; the first write persists version 3.
        assert_eq!(
            fs::read(dir.path().join("libraries.json")).unwrap(),
            original
        );
        LibraryRegistry::update(dir.path(), |_| Ok(()))
            .await
            .unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join("libraries.json")).unwrap()).unwrap();
        assert_eq!(written["version"], 3);
        assert_eq!(
            fs::read(dir.path().join("libraries.json.v2.bak")).unwrap(),
            original
        );
    }

    #[tokio::test]
    async fn load_does_not_wait_for_the_writer_lock() {
        let dir = TempDir::new().unwrap();
        write_v2_registry_fixture(dir.path());
        // Async writers hold the lock across awaits; a sync load on a runtime
        // thread that waited for it would never let the holder run again.
        let _writer = registry_write_guard().await;
        let path = dir.path().to_path_buf();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let _ = sender.send(LibraryRegistry::load(&path).map(|r| r.libraries.len()));
        });
        let loaded = receiver
            .recv_timeout(Duration::from_secs(60))
            .expect("load waited for the registry writer lock");
        assert_eq!(loaded.unwrap(), 6);
    }

    #[tokio::test]
    async fn registering_after_loading_v2_succeeds() {
        let dir = TempDir::new().unwrap();
        write_v2_registry_fixture(dir.path());
        let _registry = LibraryRegistry::load(dir.path()).unwrap();
        let added = LibraryRegistry::register_remote_control(dir.path(), "new-owner", "New peer")
            .await
            .unwrap();
        assert_eq!(added.alias, "New peer");
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries.len(),
            7
        );
    }

    #[test]
    fn invalid_v2_records_are_retained_in_invalid_list_after_conversion() {
        let dir = TempDir::new().unwrap();
        write_v2_registry_fixture(dir.path());
        let existing_backup = b"keep the earlier backup";
        fs::write(dir.path().join("libraries.json.v2.bak"), existing_backup).unwrap();
        let path = dir.path().join("libraries.json");
        let contents = fs::read_to_string(&path).unwrap();
        let contents = contents.replace(
            "10000000-0000-0000-0000-000000000002",
            "10000000-0000-0000-0000-000000000001",
        );
        fs::write(path, contents).unwrap();

        let registry = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(
            registry.invalid,
            vec![
                (
                    LibraryRecordId(Uuid::from_u128(1)),
                    InvalidRecord::DuplicateLibraryId
                ),
                (
                    LibraryRecordId(Uuid::from_u128(2)),
                    InvalidRecord::DuplicateLibraryId
                )
            ]
        );
        assert_eq!(registry.libraries.len(), 4);
        assert_eq!(
            fs::read(dir.path().join("libraries.json.v2.bak")).unwrap(),
            existing_backup
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_registry_writers_keep_all_updates() {
        let dir = TempDir::new().unwrap();
        let mut writers = Vec::new();
        // All writers start with the same stale snapshot, as independent requests can.
        for _ in 0..32 {
            writers.push((LibraryRegistry::load(dir.path()).unwrap(), Uuid::new_v4()));
        }
        let mut tasks = Vec::new();
        for (mut registry, id) in writers {
            let config = dir.path().to_owned();
            tasks.push(tokio::spawn(async move {
                let library = create_replica(&config, &mut registry, id, "Replica", "owner")
                    .await
                    .unwrap();
                LibraryRegistry::set_access_level(&config, id, "owner", LibraryAccess::Read)
                    .await
                    .unwrap();
                let path = library.root(&config).unwrap().to_str().unwrap().to_owned();
                resolve_library(
                    &FsIo::new(),
                    &mut registry,
                    &path,
                    "Replica",
                    StorageMode::Portable,
                )
                .await
                .unwrap();
                id
            }));
        }
        let mut ids = Vec::new();
        for task in tasks {
            ids.push(task.await.unwrap());
        }
        let registry = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(registry.libraries.len(), ids.len());
        for id in ids {
            assert!(
                registry
                    .libraries
                    .iter()
                    .any(|library| library.catalog_library_id() == Some(id)
                        && library.access_level() == Some(LibraryAccess::Read))
            );
        }
    }
    #[tokio::test]
    async fn replica_authority_reopen_and_idempotency() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        let first = create_replica(f.dir.path(), &mut f.registry, id, "Remote", "owner")
            .await
            .unwrap();
        assert!(
            matches!(&first.protocol, ProtocolAdapter::RuneForward { owner_fingerprint, mode: RuneForwardMode::Replica { .. } } if owner_fingerprint == "owner")
        );
        assert_eq!(first.db_placement(), Some(DbPlacement::Portable));
        let root = first.root(f.dir.path()).unwrap();
        assert_eq!(root, f.dir.path().join("replicas").join(id.to_string()));
        let path = root.to_str().unwrap();
        let data = fs::read(root.join(".rune/library.json")).unwrap();
        let file: PortableFile = serde_json::from_slice(&data).unwrap();
        assert_eq!(file.version, 1);
        assert_eq!(
            file.authority,
            Some(LegacyAuthority::Hosted {
                fingerprint: "owner".into()
            })
        );
        f.registry = LibraryRegistry::load(f.dir.path()).unwrap();
        let second = create_replica(f.dir.path(), &mut f.registry, id, "Changed", "owner")
            .await
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(f.registry.libraries.len(), 1);
        assert_eq!(
            fs::read_dir(f.dir.path().join("replicas")).unwrap().count(),
            1
        );
        let reopened = f.resolve(path, "", StorageMode::Portable).await;
        assert_eq!(reopened, first);
        // A descriptor survives a registry loss or a crash before registration.
        f.registry.libraries.clear();
        f.registry.save().unwrap();
        let recovered = create_replica(f.dir.path(), &mut f.registry, id, "Changed", "owner")
            .await
            .unwrap();
        let mut expected = first.clone();
        expected.record_id = recovered.record_id;
        assert_eq!(recovered, expected);
        assert!(
            create_replica(f.dir.path(), &mut f.registry, id, "", "other")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn replica_refuses_owned_library() {
        let mut f = Fixture::new();
        let root = f.root("owned");
        let owned = f.resolve(&root, "Owned", StorageMode::Portable).await;
        assert!(matches!(owned.protocol, ProtocolAdapter::Native));
        assert!(
            create_replica(
                f.dir.path(),
                &mut f.registry,
                owned.catalog_library_id().unwrap(),
                "",
                "peer"
            )
            .await
            .is_err()
        );
        assert_eq!(f.registry.libraries, vec![owned]);
        assert!(!f.dir.path().join("replicas").exists());
    }

    #[tokio::test]
    async fn removed_redirected_library_reopens_with_its_retained_catalog() -> Result<()> {
        assert_redirected_readd_preserves_authority(None).await
    }

    #[tokio::test]
    async fn removed_legacy_redirected_replica_reopens_with_its_hosted_authority() -> Result<()> {
        assert_redirected_readd_preserves_authority(Some("legacy-host")).await
    }

    #[tokio::test]
    async fn an_old_redirected_catalog_without_authority_is_not_registered() -> Result<()> {
        let mut fixture = Fixture::new();
        let db_root = fixture.dir.path().join("catalogs");
        let root = fixture.root("media");
        crate::connection::create_redirect(&fixture.fsio, &root).await?;
        let mode = crate::connection::check_storage_mode(&fixture.fsio, &root)?;
        let node = Uuid::new_v4();
        let db = crate::connection::connect_main_db(
            &fixture.fsio,
            &root,
            db_root.to_str(),
            &node.to_string(),
        )
        .await?;
        let library_id = Uuid::new_v4();
        crate::sync::LibrarySyncStore::open(db.clone(), node, Some(library_id)).await?;
        db.close().await?;

        let error = resolve_library_with_db_root(
            &fixture.fsio,
            &mut fixture.registry,
            &db_root,
            &root,
            "",
            mode,
        )
        .await
        .expect_err("a catalog without recorded authority must not be registered");
        assert!(
            error.to_string().contains("recorded authority"),
            "{error:#}"
        );
        assert!(
            LibraryRegistry::load(fixture.dir.path())?
                .libraries
                .is_empty()
        );
        Ok(())
    }

    async fn assert_redirected_readd_preserves_authority(owner: Option<&str>) -> Result<()> {
        let mut fixture = Fixture::new();
        let db_root = fixture.dir.path().join("catalogs");
        let root = fixture.root("media");
        crate::connection::create_redirect(&fixture.fsio, &root).await?;
        let mode = crate::connection::check_storage_mode(&fixture.fsio, &root)?;
        if let Some(owner) = owner {
            let StorageMode::Redirected(storage_key) = mode else {
                bail!("fixture is not redirected");
            };
            let legacy = serde_json::json!({
                "version": 2,
                "libraries": [{
                    "record_id": Uuid::new_v4(),
                    "alias": "Legacy replica",
                    "kind": {
                        "type": "rune_replica",
                        "library_id": Uuid::new_v4(),
                        "owner_fingerprint": owner,
                        "access_level": "Read",
                        "connection_access": "View",
                        "storage": {
                            "type": "local",
                            "path": root,
                            "placement": {"type": "redirected", "storage_key": storage_key},
                        },
                    },
                }],
            });
            fs::write(
                fixture.dir.path().join("libraries.json"),
                serde_json::to_vec(&legacy)?,
            )?;
        }
        let original = fixture.resolve(&root, "Original", mode.clone()).await;
        assert_eq!(original.owner_fingerprint(), owner);
        let node = Uuid::new_v4();
        let node_string = node.to_string();
        let connect = || {
            crate::connection::connect_main_db(&fixture.fsio, &root, db_root.to_str(), &node_string)
        };
        let db = connect().await?;
        crate::sync::LibrarySyncStore::open(db.clone(), node, original.catalog_library_id())
            .await?;
        db.close().await?;

        let credentials = CredentialStore::open(fixture.dir.path());
        assert!(
            LibraryRegistry::remove_record(fixture.dir.path(), original.record_id, &credentials)
                .await?
        );
        assert!(
            LibraryRegistry::load(fixture.dir.path())?
                .libraries
                .is_empty()
        );
        let restored = resolve_library_with_db_root(
            &fixture.fsio,
            &mut fixture.registry,
            &db_root,
            &root,
            "Restored",
            mode.clone(),
        )
        .await?;
        let db = connect().await?;
        crate::sync::LibrarySyncStore::open(db.clone(), node, restored.catalog_library_id())
            .await?;
        db.close().await?;
        assert_eq!(restored.catalog_library_id(), original.catalog_library_id());
        assert_ne!(restored.record_id, original.record_id);
        assert_eq!(restored.owner_fingerprint(), owner);
        assert_eq!(restored.access_level(), None);
        assert_eq!(restored.connection_access(), None);
        let retry = fixture.resolve(&root, "", mode).await;
        assert_eq!(retry, restored);
        Ok(())
    }

    #[tokio::test]
    async fn authority_defaults_owned_and_redirected_preserves_registry() {
        let mut f = Fixture::new();
        let root = f.root("old");
        let id = Uuid::new_v4();
        fs::write(
            Path::new(&root).join(".rune/library.json"),
            format!(r#"{{"version":1,"library_id":"{id}","alias":"Old"}}"#),
        )
        .unwrap();
        let owned = f.resolve(&root, "", StorageMode::Portable).await;
        assert!(matches!(owned.protocol, ProtocolAdapter::Native));
        assert_eq!(owned.catalog_library_id(), Some(id));
        f.registry.libraries[0].protocol = ProtocolAdapter::RuneForward {
            owner_fingerprint: "owner".into(),
            mode: RuneForwardMode::Replica {
                access_level: Some(LibraryAccess::Read),
                connection_access: None,
            },
        };
        f.registry.libraries[0].fs.push(FsAdapter::RunePeer {
            fingerprint: "owner".into(),
        });
        f.registry.save().unwrap();
        let reopened_owned = f.resolve(&root, "", StorageMode::Portable).await;
        assert!(matches!(reopened_owned.protocol, ProtocolAdapter::Native));
        let key = Uuid::new_v4();
        f.resolve(&root, "", StorageMode::Redirected(key)).await;
        let authority = ProtocolAdapter::RuneForward {
            owner_fingerprint: "owner".into(),
            mode: RuneForwardMode::Replica {
                access_level: Some(LibraryAccess::Read),
                connection_access: None,
            },
        };
        f.registry.libraries[0].protocol = authority.clone();
        f.registry.libraries[0].catalog = CatalogPlacement::Redirected(key);
        f.registry.libraries[0].fs.push(FsAdapter::RunePeer {
            fingerprint: "owner".into(),
        });
        f.registry.save().unwrap();
        f.registry = LibraryRegistry::load(f.dir.path()).unwrap();
        let reopened = f.resolve(&root, "", StorageMode::Redirected(key)).await;
        assert_eq!(reopened.protocol, authority);

        let hosted_root = f.root("hosted_local");
        let hosted_id = Uuid::new_v4();
        let hosted_authority = LegacyAuthority::Hosted {
            fingerprint: "remote-owner".into(),
        };
        fs::write(
            Path::new(&hosted_root).join(".rune/library.json"),
            serde_json::to_vec(&PortableFile {
                version: 1,
                library_id: hosted_id,
                alias: "Hosted local".into(),
                authority: Some(hosted_authority),
            })
            .unwrap(),
        )
        .unwrap();
        let hosted = f.resolve(&hosted_root, "", StorageMode::Portable).await;
        assert!(matches!(
            &hosted.protocol,
            ProtocolAdapter::RuneForward {
                mode: RuneForwardMode::Replica { .. },
                ..
            }
        ));
        assert_eq!(hosted.local_folder_path(), Some(hosted_root.as_str()));
        assert_eq!(hosted.root(f.dir.path()), Some(PathBuf::from(hosted_root)));
    }

    #[tokio::test]
    async fn portable_reopen_move_and_distinct() {
        let mut f = Fixture::new();
        let root = f.root("one");
        let first = f.resolve(&root, "First", StorageMode::Portable).await;
        assert!(Path::new(&root).join(".rune/library.json").exists());
        let second = f.resolve(&root, "", StorageMode::Portable).await;
        assert_eq!(first.catalog_library_id(), second.catalog_library_id());
        assert_eq!(second.alias, "First");
        let moved = f.dir.path().join("moved");
        fs::rename(&root, &moved).unwrap();
        let moved = moved.to_str().unwrap();
        let third = f.resolve(moved, "Renamed", StorageMode::Portable).await;
        assert_eq!(first.catalog_library_id(), third.catalog_library_id());
        assert!(
            matches!(&third.protocol, ProtocolAdapter::Native)
                && third.local_folder_path() == Some(moved)
        );
        let other = f.root("other");
        let fourth = f.resolve(&other, "Other", StorageMode::Portable).await;
        assert_ne!(first.catalog_library_id(), fourth.catalog_library_id());
        let loaded = LibraryRegistry::load(f.dir.path()).unwrap();
        assert_eq!(loaded.libraries.len(), 2);
        assert!(loaded.libraries.contains(&third));
    }

    #[tokio::test]
    async fn portable_readd_recovers_identity_from_its_catalog() -> Result<()> {
        let mut fixture = Fixture::new();
        let root = fixture.root("media");
        let original = fixture
            .resolve(&root, "Original", StorageMode::Portable)
            .await;
        let node = Uuid::new_v4();
        let db = crate::connection::connect_main_db(&fixture.fsio, &root, None, &node.to_string())
            .await?;
        crate::sync::LibrarySyncStore::open(db.clone(), node, original.catalog_library_id())
            .await?;
        db.close().await?;

        // The descriptor is lost while the catalog keeps its recorded namespace.
        let descriptor = Path::new(&root).join(".rune/library.json");
        fs::remove_file(&descriptor)?;

        let restored = fixture
            .resolve(&root, "Restored", StorageMode::Portable)
            .await;
        assert_eq!(
            restored.catalog_library_id(),
            original.catalog_library_id(),
            "a catalog that outlived its descriptor must keep its identity"
        );
        assert!(descriptor.is_file(), "the descriptor must be written back");
        let again = fixture.resolve(&root, "", StorageMode::Portable).await;
        assert_eq!(again.catalog_library_id(), original.catalog_library_id());
        Ok(())
    }

    #[tokio::test]
    async fn redirected_reopen() {
        let mut f = Fixture::new();
        let root = f.root("one");
        let key = Uuid::new_v4();
        let first = f
            .resolve(&root, "First", StorageMode::Redirected(key))
            .await;
        f.registry = LibraryRegistry::load(f.dir.path()).unwrap();
        let second = f.resolve(&root, "", StorageMode::Redirected(key)).await;
        assert_eq!(first.catalog_library_id(), second.catalog_library_id());
        assert!(!Path::new(&root).join(".rune/library.json").exists());
    }
    #[tokio::test]
    async fn newer_versions_are_untouched() {
        let mut f = Fixture::new();
        let registry_path = f.dir.path().join("libraries.json");
        let content = r#"{"version":4,"libraries":[]}"#;
        fs::write(&registry_path, content).unwrap();
        assert!(LibraryRegistry::load(f.dir.path()).is_err());
        assert_eq!(fs::read_to_string(&registry_path).unwrap(), content);
        fs::remove_file(registry_path).unwrap();
        let root = f.root("one");
        let descriptor_path = Path::new(&root).join(".rune/library.json");
        let content = format!(
            r#"{{"version":2,"library_id":"{}","alias":"x"}}"#,
            Uuid::new_v4()
        );
        fs::write(&descriptor_path, &content).unwrap();
        assert!(
            resolve_library(&f.fsio, &mut f.registry, &root, "", StorageMode::Portable)
                .await
                .is_err()
        );
        assert_eq!(fs::read_to_string(descriptor_path).unwrap(), content);
    }
    #[tokio::test]
    async fn path_collision_replaces_stale_entry() {
        let mut f = Fixture::new();
        let root = f.root("one");
        let old = f
            .resolve(&root, "Old", StorageMode::Redirected(Uuid::new_v4()))
            .await;
        let current = f.resolve(&root, "New", StorageMode::Portable).await;
        assert_ne!(old.catalog_library_id(), current.catalog_library_id());
        assert_eq!(f.registry.libraries, vec![current]);
    }

    #[tokio::test]
    async fn replica_follows_a_moved_config_dir() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        let replica = create_replica(f.dir.path(), &mut f.registry, id, "Remote", "owner")
            .await
            .unwrap();
        assert_eq!(replica.catalog, CatalogPlacement::ConfigReplica);
        assert_eq!(
            replica.root(f.dir.path()).unwrap(),
            f.dir.path().join("replicas").join(id.to_string())
        );
        assert_eq!(replica.display_name().unwrap(), "Remote");
        let json = fs::read_to_string(f.dir.path().join("libraries.json")).unwrap();
        assert!(!json.contains(f.dir.path().to_str().unwrap()));
        // An iOS reinstall gives the app a new data directory holding the same files.
        let moved = TempDir::new().unwrap();
        fs::copy(
            f.dir.path().join("libraries.json"),
            moved.path().join("libraries.json"),
        )
        .unwrap();
        let from = f.dir.path().join("replicas").join(id.to_string());
        let to = moved.path().join("replicas").join(id.to_string());
        fs::create_dir_all(to.join(".rune")).unwrap();
        fs::copy(
            from.join(".rune/library.json"),
            to.join(".rune/library.json"),
        )
        .unwrap();
        let registry = LibraryRegistry::load(moved.path()).unwrap();
        let loaded = registry.replica(id).unwrap();
        assert_eq!(loaded.root(moved.path()), Some(to));
        assert!(
            loaded
                .root(moved.path())
                .unwrap()
                .join(".rune/library.json")
                .exists()
        );
    }

    #[tokio::test]
    async fn resolving_a_replica_folder_keeps_replica_storage() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let replica = create_replica(f.dir.path(), &mut f.registry, id, "Remote", "owner")
            .await
            .unwrap();
        create_replica(f.dir.path(), &mut f.registry, other, "Other", "owner")
            .await
            .unwrap();
        let root = replica.root(f.dir.path()).unwrap();
        let resolved = f
            .resolve(root.to_str().unwrap(), "", StorageMode::Portable)
            .await;
        assert_eq!(resolved.catalog_library_id(), Some(id));
        assert_eq!(resolved.catalog, CatalogPlacement::ConfigReplica);
        // Replicas do not collide with each other the way path entries do.
        assert_eq!(f.registry.libraries.len(), 2);
    }

    /// Writes a replica descriptor naming `library_id` and `fingerprint`, with a catalog copy
    /// beside it, as a removed replica leaves them.
    fn write_replica_folder(dir: &Path, library_id: Uuid, descriptor_id: Uuid, fingerprint: &str) {
        let rune_dir = dir
            .join("replicas")
            .join(library_id.to_string())
            .join(".rune");
        fs::create_dir_all(&rune_dir).unwrap();
        let file = PortableFile {
            version: 1,
            library_id: descriptor_id,
            alias: "Stale".into(),
            authority: Some(LegacyAuthority::Hosted {
                fingerprint: fingerprint.into(),
            }),
        };
        fs::write(
            rune_dir.join("library.json"),
            serde_json::to_vec_pretty(&file).unwrap(),
        )
        .unwrap();
        fs::write(rune_dir.join(MAIN_DATABASE_FILE), b"stale catalog").unwrap();
    }

    #[tokio::test]
    async fn adding_a_replica_resets_a_folder_left_by_another_authority() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        write_replica_folder(f.dir.path(), id, id, "old-owner");
        let replica = create_replica(f.dir.path(), &mut f.registry, id, "Remote", "new-owner")
            .await
            .unwrap();
        assert_eq!(replica.alias, "Remote");
        let rune_dir = f
            .dir
            .path()
            .join("replicas")
            .join(id.to_string())
            .join(".rune");
        let file: PortableFile =
            serde_json::from_slice(&fs::read(rune_dir.join("library.json")).unwrap()).unwrap();
        assert_eq!(file.library_id, id);
        assert_eq!(
            file.authority,
            Some(LegacyAuthority::Hosted {
                fingerprint: "new-owner".into()
            })
        );
        assert!(!rune_dir.join(MAIN_DATABASE_FILE).exists());
    }

    #[tokio::test]
    async fn adding_a_replica_resets_a_folder_whose_descriptor_names_another_library() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        write_replica_folder(f.dir.path(), id, Uuid::new_v4(), "owner");
        let replica = create_replica(f.dir.path(), &mut f.registry, id, "Remote", "owner")
            .await
            .unwrap();
        assert_eq!(replica.alias, "Remote");
        let rune_dir = f
            .dir
            .path()
            .join("replicas")
            .join(id.to_string())
            .join(".rune");
        let file: PortableFile =
            serde_json::from_slice(&fs::read(rune_dir.join("library.json")).unwrap()).unwrap();
        assert_eq!(file.library_id, id);
        assert!(!rune_dir.join(MAIN_DATABASE_FILE).exists());
    }

    #[tokio::test]
    async fn adding_a_replica_never_resets_a_local_library_folder() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        let rune_dir = f
            .dir
            .path()
            .join("replicas")
            .join(id.to_string())
            .join(".rune");
        fs::create_dir_all(&rune_dir).unwrap();
        let file = PortableFile {
            version: 1,
            library_id: Uuid::new_v4(),
            alias: "Local".into(),
            authority: Some(LegacyAuthority::Owned),
        };
        let descriptor = serde_json::to_vec_pretty(&file).unwrap();
        fs::write(rune_dir.join("library.json"), &descriptor).unwrap();
        fs::write(rune_dir.join(MAIN_DATABASE_FILE), b"local catalog").unwrap();
        assert!(
            create_replica(f.dir.path(), &mut f.registry, id, "Remote", "owner")
                .await
                .is_err()
        );
        assert_eq!(fs::read(rune_dir.join("library.json")).unwrap(), descriptor);
        assert_eq!(
            fs::read(rune_dir.join(MAIN_DATABASE_FILE)).unwrap(),
            b"local catalog"
        );
    }

    #[tokio::test]
    async fn adding_a_replica_never_resets_a_folder_a_record_still_roots_at() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        write_replica_folder(f.dir.path(), id, id, "old-owner");
        let root = f.dir.path().join("replicas").join(id.to_string());
        let owned = native_record(Uuid::new_v4(), root.to_str().unwrap());
        LibraryRegistry::update(f.dir.path(), |registry| {
            registry.libraries.push(owned.clone());
            Ok(())
        })
        .await
        .unwrap();
        assert!(
            create_replica(f.dir.path(), &mut f.registry, id, "Remote", "new-owner")
                .await
                .is_err()
        );
        assert!(root.join(".rune").join(MAIN_DATABASE_FILE).exists());
    }

    #[tokio::test]
    async fn adding_a_replica_leaves_a_newer_descriptor_untouched() {
        let mut f = Fixture::new();
        let id = Uuid::new_v4();
        let rune_dir = f
            .dir
            .path()
            .join("replicas")
            .join(id.to_string())
            .join(".rune");
        fs::create_dir_all(&rune_dir).unwrap();
        let descriptor = format!(
            r#"{{"version":2,"library_id":"{}","alias":"Newer"}}"#,
            Uuid::new_v4()
        );
        fs::write(rune_dir.join("library.json"), &descriptor).unwrap();
        assert!(
            create_replica(f.dir.path(), &mut f.registry, id, "Remote", "owner")
                .await
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(rune_dir.join("library.json")).unwrap(),
            descriptor
        );
    }

    #[tokio::test]
    async fn every_record_kind_round_trips_through_serde() {
        let records = [
            native_record(Uuid::new_v4(), "/music"),
            replica_record(Uuid::new_v4(), "owner-fingerprint"),
            remote_control_record("remote-fingerprint"),
            subsonic_record(
                CredentialRef(Uuid::new_v4()),
                SubsonicOpenMode::PlayOnThisDevice,
            ),
            apple_music_record(),
        ];
        for record in records {
            assert_eq!(record.validate(), Ok(()));
            let json = serde_json::to_vec(&record).unwrap();
            assert_eq!(
                serde_json::from_slice::<LibraryRecord>(&json).unwrap(),
                record
            );
            let dir = TempDir::new().unwrap();
            LibraryRegistry::update(dir.path(), |registry| {
                registry.libraries.push(record.clone());
                Ok(())
            })
            .await
            .unwrap();
            assert_eq!(
                LibraryRegistry::load(dir.path())
                    .unwrap()
                    .record(record.record_id)
                    .unwrap(),
                &record
            );
        }
    }

    #[test]
    fn each_protocol_shape_and_validation_rule_is_typed() {
        let native = native_record(Uuid::new_v4(), "/music");
        let replica = replica_record(Uuid::new_v4(), "owner");
        let remote = remote_control_record("peer");
        let subsonic = subsonic_record(
            CredentialRef(Uuid::new_v4()),
            SubsonicOpenMode::RemoteControl,
        );
        let apple_music = apple_music_record();
        for record in [&native, &replica, &remote, &subsonic, &apple_music] {
            assert_eq!(record.validate(), Ok(()));
        }

        let mut invalid_native = native.clone();
        invalid_native.library_id = None;
        assert_eq!(invalid_native.validate(), Err(InvalidRecord::NativeInvalid));

        let mut invalid_replica = replica.clone();
        invalid_replica.fs.clear();
        assert_eq!(
            invalid_replica.validate(),
            Err(InvalidRecord::ReplicaInvalid)
        );

        let mut invalid_remote = remote.clone();
        invalid_remote.fs.push(FsAdapter::Local {
            path: "/music".into(),
        });
        assert_eq!(
            invalid_remote.validate(),
            Err(InvalidRecord::RemoteControlInvalid)
        );

        let mut invalid_subsonic = subsonic.clone();
        invalid_subsonic.fs.push(FsAdapter::Local {
            path: "/music".into(),
        });
        assert_eq!(
            invalid_subsonic.validate(),
            Err(InvalidRecord::SubsonicInvalid)
        );

        let mut invalid_apple_music = apple_music.clone();
        invalid_apple_music.library_id = Some(Uuid::new_v4());
        assert_eq!(
            invalid_apple_music.validate(),
            Err(InvalidRecord::ServiceInvalid)
        );

        let opendal = LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "OpenDAL".into(),
            library_id: Some(Uuid::new_v4()),
            protocol: ProtocolAdapter::Native,
            fs: vec![FsAdapter::WebDav {
                endpoint: "http://127.0.0.1:1".into(),
                root: "/music/".into(),
                username: "user".into(),
                credential: CredentialRef(Uuid::new_v4()),
            }],
            catalog: CatalogPlacement::Redirected(Uuid::new_v4()),
        };
        assert_eq!(opendal.validate(), Ok(()));
        assert_eq!(opendal.root(Path::new("/config")), Some(PathBuf::new()));
        let mut in_share = opendal.clone();
        in_share.catalog = CatalogPlacement::InShare(Uuid::new_v4());
        assert_eq!(in_share.validate(), Ok(()));
        assert!(matches!(
            in_share.db_placement(),
            Some(DbPlacement::Redirected { .. })
        ));
        let mut local_in_share = in_share.clone();
        local_in_share.fs = vec![FsAdapter::Local {
            path: "/music".into(),
        }];
        assert_eq!(
            local_in_share.validate(),
            Err(InvalidRecord::OpenDalInvalid)
        );
        let mut opendal_in_media_root = opendal.clone();
        opendal_in_media_root.catalog = CatalogPlacement::InMediaRoot;
        assert_eq!(
            opendal_in_media_root.validate(),
            Err(InvalidRecord::OpenDalInvalid)
        );
        let mut opendal_with_local = opendal.clone();
        opendal_with_local.fs.push(FsAdapter::Local {
            path: "/music".into(),
        });
        assert_eq!(
            opendal_with_local.validate(),
            Err(InvalidRecord::OpenDalInvalid)
        );
        let mut replica_with_opendal = replica.clone();
        replica_with_opendal.fs.push(opendal.fs[0].clone());
        assert_eq!(
            replica_with_opendal.validate(),
            Err(InvalidRecord::OpenDalInvalid)
        );

        let mut duplicate = LibraryRegistry::load(Path::new("/unused")).unwrap();
        let id = native.library_id.unwrap();
        duplicate.libraries = vec![native.clone(), native_record(id, "/other")];
        assert_eq!(duplicate.validate(), Err(InvalidRecord::DuplicateLibraryId));
    }

    #[tokio::test]
    async fn invalid_registration_is_refused_without_changing_registry_file() {
        let dir = TempDir::new().unwrap();
        let valid = native_record(Uuid::new_v4(), "/music");
        LibraryRegistry::update(dir.path(), |registry| {
            registry.libraries.push(valid);
            Ok(())
        })
        .await
        .unwrap();
        let before = fs::read(dir.path().join("libraries.json")).unwrap();
        let mut invalid = native_record(Uuid::new_v4(), "/bad");
        invalid.fs.clear();
        let error = LibraryRegistry::update(dir.path(), |registry| {
            registry.libraries.push(invalid);
            Ok(())
        })
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<InvalidRecord>(),
            Some(&InvalidRecord::NativeInvalid)
        );
        assert_eq!(fs::read(dir.path().join("libraries.json")).unwrap(), before);
    }

    #[tokio::test]
    async fn removing_opendal_record_removes_its_credential() {
        use crate::credentials::{Credential, Secret};

        let dir = TempDir::new().unwrap();
        let credentials = CredentialStore::open(dir.path());
        let credential = credentials
            .put(Credential {
                username: "user".into(),
                secret: Secret::new(b"secret".to_vec()),
            })
            .await
            .unwrap();
        let record = LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "WebDAV".into(),
            library_id: Some(Uuid::new_v4()),
            protocol: ProtocolAdapter::Native,
            fs: vec![FsAdapter::WebDav {
                endpoint: "http://example.test".into(),
                root: "/music/".into(),
                username: "user".into(),
                credential,
            }],
            catalog: CatalogPlacement::Redirected(Uuid::new_v4()),
        };
        LibraryRegistry::update(dir.path(), |registry| {
            registry.libraries.push(record.clone());
            Ok(())
        })
        .await
        .unwrap();
        assert!(credentials.get(credential).await.is_ok());
        assert!(
            LibraryRegistry::remove_record(dir.path(), record.record_id, &credentials)
                .await
                .unwrap()
        );
        assert!(matches!(
            credentials.get(credential).await,
            Err(CredentialStoreError::CredentialMissing(_))
        ));
    }

    async fn register_webdav_record(
        dir: &Path,
        credentials: &CredentialStore,
    ) -> (LibraryRecord, CredentialRef) {
        use crate::credentials::{Credential, Secret};

        let credential = credentials
            .put(Credential {
                username: "user".into(),
                secret: Secret::new(b"secret".to_vec()),
            })
            .await
            .unwrap();
        let record = LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "WebDAV".into(),
            library_id: Some(Uuid::new_v4()),
            protocol: ProtocolAdapter::Native,
            fs: vec![FsAdapter::WebDav {
                endpoint: "http://example.test".into(),
                root: "/music/".into(),
                username: "user".into(),
                credential,
            }],
            catalog: CatalogPlacement::Redirected(Uuid::new_v4()),
        };
        LibraryRegistry::update(dir, |registry| {
            registry.libraries.push(record.clone());
            Ok(())
        })
        .await
        .unwrap();
        (record, credential)
    }

    #[tokio::test]
    async fn failed_credential_removal_keeps_record_for_retry() {
        let dir = TempDir::new().unwrap();
        let credentials = CredentialStore::open(dir.path());
        let (record, credential) = register_webdav_record(dir.path(), &credentials).await;

        let key_file = dir.path().join("credentials.key");
        let key = fs::read(&key_file).unwrap();
        fs::write(&key_file, &key[..key.len() - 1]).unwrap();
        assert!(
            LibraryRegistry::remove_record(dir.path(), record.record_id, &credentials)
                .await
                .is_err()
        );
        assert_eq!(
            LibraryRegistry::load(dir.path())
                .unwrap()
                .record(record.record_id)
                .unwrap(),
            &record
        );

        fs::write(&key_file, &key).unwrap();
        assert!(credentials.get(credential).await.is_ok());
        assert!(
            LibraryRegistry::remove_record(dir.path(), record.record_id, &credentials)
                .await
                .unwrap()
        );
        assert!(
            LibraryRegistry::load(dir.path())
                .unwrap()
                .libraries
                .is_empty()
        );
        assert!(matches!(
            credentials.get(credential).await,
            Err(CredentialStoreError::CredentialMissing(_))
        ));
    }

    #[tokio::test]
    async fn removal_completes_when_credential_is_already_gone() {
        let dir = TempDir::new().unwrap();
        let credentials = CredentialStore::open(dir.path());
        let (record, credential) = register_webdav_record(dir.path(), &credentials).await;
        credentials.remove(credential).await.unwrap();

        assert!(
            LibraryRegistry::remove_record(dir.path(), record.record_id, &credentials)
                .await
                .unwrap()
        );
        assert!(
            LibraryRegistry::load(dir.path())
                .unwrap()
                .libraries
                .is_empty()
        );
        assert!(
            !LibraryRegistry::remove_record(dir.path(), record.record_id, &credentials)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn removing_a_record_removes_every_credential_it_references() {
        use crate::credentials::{Credential, Secret};

        let dir = TempDir::new().unwrap();
        let credentials = CredentialStore::open(dir.path());
        let mut stored = Vec::new();
        for secret in [b"webdav".as_slice(), b"s3".as_slice()] {
            stored.push(
                credentials
                    .put(Credential {
                        username: "user".into(),
                        secret: Secret::new(secret.to_vec()),
                    })
                    .await
                    .unwrap(),
            );
        }
        let record = LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Two remotes".into(),
            library_id: Some(Uuid::new_v4()),
            protocol: ProtocolAdapter::Native,
            fs: vec![
                FsAdapter::WebDav {
                    endpoint: "http://example.test".into(),
                    root: "/music/".into(),
                    username: "user".into(),
                    credential: stored[0],
                },
                FsAdapter::S3 {
                    endpoint: "http://s3.example.test".into(),
                    bucket: "music".into(),
                    region: "us-east-1".into(),
                    root: "/".into(),
                    access_key_id: "key".into(),
                    credential: stored[1],
                },
            ],
            catalog: CatalogPlacement::Redirected(Uuid::new_v4()),
        };
        fs::write(
            dir.path().join("libraries.json"),
            serde_json::to_vec(&saved_registry(std::slice::from_ref(&record))).unwrap(),
        )
        .unwrap();
        let retained = vec![(record.record_id, InvalidRecord::OpenDalInvalid)];
        assert_eq!(LibraryRegistry::load(dir.path()).unwrap().invalid, retained);

        let key_file = dir.path().join("credentials.key");
        let key = fs::read(&key_file).unwrap();
        fs::write(&key_file, &key[..key.len() - 1]).unwrap();
        assert!(
            LibraryRegistry::remove_record(dir.path(), record.record_id, &credentials)
                .await
                .is_err()
        );
        assert_eq!(LibraryRegistry::load(dir.path()).unwrap().invalid, retained);
        fs::write(&key_file, &key).unwrap();
        for credential in &stored {
            assert!(credentials.get(*credential).await.is_ok());
        }

        assert!(
            LibraryRegistry::remove_record(dir.path(), record.record_id, &credentials)
                .await
                .unwrap()
        );
        assert!(
            LibraryRegistry::load(dir.path())
                .unwrap()
                .invalid
                .is_empty()
        );
        for credential in &stored {
            assert!(matches!(
                credentials.get(*credential).await,
                Err(CredentialStoreError::CredentialMissing(_))
            ));
        }
    }

    #[tokio::test]
    async fn invalid_loaded_record_is_listed_openable_as_error_and_removable() {
        let dir = TempDir::new().unwrap();
        let mut valid = native_record(Uuid::new_v4(), "/music");
        valid.alias = "Valid".into();
        let mut invalid = native_record(Uuid::new_v4(), "/broken");
        invalid.fs.clear();
        invalid.alias = "Invalid".into();
        fs::write(
            dir.path().join("libraries.json"),
            serde_json::to_vec(&saved_registry(&[valid.clone(), invalid.clone()])).unwrap(),
        )
        .unwrap();
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(loaded.record(valid.record_id).unwrap(), &valid);
        assert_eq!(
            loaded.invalid,
            vec![(invalid.record_id, InvalidRecord::NativeInvalid)]
        );
        assert_eq!(
            loaded
                .record(invalid.record_id)
                .unwrap_err()
                .downcast_ref::<InvalidRecord>(),
            Some(&InvalidRecord::NativeInvalid)
        );
        let credentials = CredentialStore::open(dir.path());
        assert!(
            LibraryRegistry::remove_record(dir.path(), invalid.record_id, &credentials)
                .await
                .unwrap()
        );
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert!(loaded.invalid.is_empty());
        assert_eq!(loaded.libraries, vec![valid]);
    }

    #[test]
    fn legacy_registry_is_typed_reset_and_moved_aside() {
        let old = br#"{"version":1,"libraries":[]}"#;
        let error = validate_registry_version(old).unwrap_err();
        assert!(
            error
                .downcast_ref::<LibraryRegistryResetRequired>()
                .is_some()
        );

        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("libraries.json"), old).unwrap();
        let registry = LibraryRegistry::load(dir.path()).unwrap();
        assert!(registry.libraries.is_empty());
        assert!(!dir.path().join("libraries.json").exists());
        assert_eq!(
            fs::read(dir.path().join("libraries.json.old")).unwrap(),
            old
        );
    }

    #[test]
    fn non_catalog_records_are_not_catalogs_and_have_no_catalog_paths() {
        let registry = LibraryRegistry {
            libraries: vec![
                remote_control_record("peer"),
                subsonic_record(
                    CredentialRef(Uuid::new_v4()),
                    SubsonicOpenMode::RemoteControl,
                ),
            ],
            invalid: Vec::new(),
            invalid_records: Vec::new(),
            hidden_records: Vec::new(),
            hidden_last_open_id: None,
            last_open_record: None,
            removed_redirected_catalogs: BTreeMap::new(),
            path: PathBuf::new(),
        };
        assert_eq!(registry.catalogs().count(), 0);
        for record in &registry.libraries {
            assert_eq!(record.catalog_library_id(), None);
            assert_eq!(record.root(Path::new("/config")), None);
            assert_eq!(record.display_name(), None);
        }
    }

    fn unknown_protocol_record() -> serde_json::Value {
        serde_json::json!({
            "record_id": Uuid::new_v4(),
            "alias": "From a newer build",
            "library_id": null,
            "protocol": { "type": "something_new", "extra": [1, 2, 3] },
            "fs": [],
            "catalog": { "type": "none" },
            "background_sync": false,
            "future_field": { "kept": true }
        })
    }

    /// A record as this build writes it to the registry file.
    fn to_value(record: &LibraryRecord) -> serde_json::Value {
        serde_json::to_value(SavedLibraryRecord::new(record)).unwrap()
    }

    fn saved_registry(libraries: &[LibraryRecord]) -> SavedRegistryFile<'_> {
        SavedRegistryFile {
            version: 3,
            libraries: libraries
                .iter()
                .map(|record| SavedRecord::Known(SavedLibraryRecord::new(record)))
                .collect(),
            last_open_record: None,
            removed_redirected_catalogs: None,
        }
    }

    /// `LibraryRecord` as builds from before the automatic sync switches became global
    /// declared it: `background_sync` is a required key.
    #[derive(Deserialize)]
    struct OldLibraryRecord {
        record_id: LibraryRecordId,
        alias: String,
        library_id: Option<Uuid>,
        protocol: ProtocolAdapter,
        fs: Vec<FsAdapter>,
        catalog: CatalogPlacement,
        background_sync: bool,
    }

    /// What such a build makes of one record of the file: `None` when it cannot parse the
    /// record, which it then hides, and otherwise the result of its validation. Its rules were
    /// today's plus two on the flag: a remote-control record must not have it, and no record
    /// without a catalog may have it.
    fn old_build_reads(record: &serde_json::Value) -> Option<Result<(), String>> {
        let old = OldLibraryRecord::deserialize(record).ok()?;
        let flag_without_catalog = old.background_sync && old.catalog == CatalogPlacement::None;
        let record = LibraryRecord {
            record_id: old.record_id,
            alias: old.alias,
            library_id: old.library_id,
            protocol: old.protocol,
            fs: old.fs,
            catalog: old.catalog,
        };
        Some(match record.validate() {
            Err(error) => Err(error.to_string()),
            Ok(()) if flag_without_catalog => Err("background sync without a catalog".into()),
            Ok(()) => Ok(()),
        })
    }

    fn in_share_record(credential: CredentialRef) -> LibraryRecord {
        LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Share".into(),
            library_id: Some(Uuid::new_v4()),
            protocol: ProtocolAdapter::Native,
            fs: vec![FsAdapter::WebDav {
                endpoint: "http://example.test".into(),
                root: "/music/".into(),
                username: "user".into(),
                credential,
            }],
            catalog: CatalogPlacement::InShare(Uuid::new_v4()),
        }
    }

    #[test]
    fn record_without_the_background_sync_key_parses() {
        let record = native_record(Uuid::new_v4(), "/music");
        let value = serde_json::to_value(&record).unwrap();
        assert!(value.get("background_sync").is_none());
        assert_eq!(LibraryRecord::deserialize(&value).unwrap(), record);

        let dir = TempDir::new().unwrap();
        write_registry_values(dir.path(), vec![value], None);
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert!(loaded.invalid.is_empty());
        assert_eq!(loaded.libraries, vec![record]);
    }

    #[tokio::test]
    async fn saved_file_is_readable_by_builds_that_require_the_background_sync_key() {
        let dir = TempDir::new().unwrap();
        let credential = CredentialRef(Uuid::new_v4());
        let records = vec![
            native_record(Uuid::new_v4(), "/music"),
            replica_record(Uuid::new_v4(), "owner"),
            in_share_record(credential),
            remote_control_record("peer"),
            subsonic_record(credential, SubsonicOpenMode::PlayOnThisDevice),
        ];
        LibraryRegistry::update(dir.path(), |registry| {
            registry.libraries.extend(records.iter().cloned());
            Ok(())
        })
        .await
        .unwrap();

        let saved = registry_libraries(dir.path());
        assert_eq!(saved.len(), records.len());
        for (value, record) in saved.iter().zip(&records) {
            // The exact value matters: an old build hides a record without the key and
            // rejects `true` on a record without a catalog.
            assert_eq!(
                value["background_sync"],
                serde_json::Value::Bool(record.catalog != CatalogPlacement::None),
                "{}",
                record.alias
            );
            assert_eq!(old_build_reads(value), Some(Ok(())), "{}", record.alias);
        }
        // The old reader is strict about the key, so the loop above is not vacuous.
        let mut without_key = saved[0].clone();
        without_key
            .as_object_mut()
            .unwrap()
            .remove("background_sync");
        assert_eq!(old_build_reads(&without_key), None);
        let mut flag_on_remote_control = saved[3].clone();
        flag_on_remote_control["background_sync"] = true.into();
        assert!(matches!(
            old_build_reads(&flag_on_remote_control),
            Some(Err(_))
        ));
    }

    #[tokio::test]
    async fn converted_v2_file_is_readable_by_builds_that_require_the_background_sync_key() {
        let dir = TempDir::new().unwrap();
        write_v2_registry_fixture(dir.path());
        LibraryRegistry::rewrite(dir.path()).await.unwrap();

        let file = read_registry_file(dir.path());
        assert_eq!(file["version"], 3);
        let saved = registry_libraries(dir.path());
        assert_eq!(saved.len(), 6);
        for value in &saved {
            assert_eq!(old_build_reads(value), Some(Ok(())), "{}", value["alias"]);
        }
        let flags: Vec<_> = saved
            .iter()
            .map(|value| value["background_sync"].as_bool().unwrap())
            .collect();
        assert_eq!(flags, [true, true, true, true, false, false]);
    }

    #[tokio::test]
    async fn legacy_scan_reports_disabled_libraries_of_a_v2_file_until_it_is_rewritten() {
        let dir = TempDir::new().unwrap();
        assert_eq!(
            LibraryRegistry::legacy_background_sync_disabled(dir.path()).unwrap(),
            Vec::<Uuid>::new()
        );
        let original = write_v2_registry_fixture(dir.path());
        let disabled = vec![
            Uuid::parse_str("10000000-0000-0000-0000-000000000002").unwrap(),
            Uuid::parse_str("10000000-0000-0000-0000-000000000004").unwrap(),
        ];
        assert_eq!(
            LibraryRegistry::legacy_background_sync_disabled(dir.path()).unwrap(),
            disabled
        );
        // The scan reads only.
        assert_eq!(
            fs::read(dir.path().join("libraries.json")).unwrap(),
            original
        );

        // A write that changes nothing leaves the file alone, so the explicit rewrite exists.
        LibraryRegistry::rewrite(dir.path()).await.unwrap();
        assert_eq!(
            LibraryRegistry::legacy_background_sync_disabled(dir.path()).unwrap(),
            Vec::<Uuid>::new()
        );
    }

    #[test]
    fn legacy_scan_reads_the_switch_only_from_the_kinds_that_had_one() {
        let dir = TempDir::new().unwrap();
        let catalog = Uuid::new_v4();
        // A remote-control record never had the switch; keys a hand edit left on it must not
        // deny the catalog they name.
        let file = serde_json::json!({
            "version": 2,
            "libraries": [{
                "record_id": Uuid::new_v4(),
                "alias": "Controlled",
                "kind": {
                    "type": "rune_remote_control",
                    "fingerprint": "peer",
                    "library_id": catalog,
                    "background_sync": false,
                },
            }],
        });
        fs::write(
            dir.path().join("libraries.json"),
            serde_json::to_vec(&file).unwrap(),
        )
        .unwrap();

        assert_eq!(
            LibraryRegistry::legacy_background_sync_disabled(dir.path()).unwrap(),
            Vec::<Uuid>::new()
        );
    }

    #[tokio::test]
    async fn old_v3_file_with_disabled_libraries_loads_valid_and_is_reported_until_rewritten() {
        let dir = TempDir::new().unwrap();
        let on = native_record(Uuid::new_v4(), "/on");
        let off = native_record(Uuid::new_v4(), "/off");
        let off_replica = replica_record(Uuid::new_v4(), "owner");
        let control = remote_control_record("peer");
        let old_value = |record: &LibraryRecord, enabled: bool| {
            let mut value = serde_json::to_value(record).unwrap();
            value["background_sync"] = enabled.into();
            value
        };
        let mut hidden = unknown_protocol_record();
        hidden["library_id"] = serde_json::to_value(Uuid::new_v4()).unwrap();
        write_registry_values(
            dir.path(),
            vec![
                old_value(&on, true),
                old_value(&off, false),
                old_value(&off_replica, false),
                old_value(&control, false),
                hidden.clone(),
            ],
            None,
        );

        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert!(loaded.invalid.is_empty());
        assert_eq!(
            loaded.libraries,
            vec![
                on.clone(),
                off.clone(),
                off_replica.clone(),
                control.clone()
            ]
        );
        // Neither the record without a library nor the one this build cannot read and
        // therefore writes back unchanged is reported.
        assert_eq!(
            LibraryRegistry::legacy_background_sync_disabled(dir.path()).unwrap(),
            vec![off.library_id.unwrap(), off_replica.library_id.unwrap()]
        );

        // A write that changes nothing does not touch the file.
        let before = fs::read(dir.path().join("libraries.json")).unwrap();
        LibraryRegistry::update(dir.path(), |_| Ok(()))
            .await
            .unwrap();
        assert_eq!(fs::read(dir.path().join("libraries.json")).unwrap(), before);

        LibraryRegistry::rewrite(dir.path()).await.unwrap();
        assert_eq!(
            registry_libraries(dir.path()),
            vec![
                to_value(&on),
                to_value(&off),
                to_value(&off_replica),
                to_value(&control),
                hidden
            ]
        );
        assert_eq!(to_value(&off)["background_sync"], true);
        assert_eq!(to_value(&control)["background_sync"], false);
        assert_eq!(
            LibraryRegistry::legacy_background_sync_disabled(dir.path()).unwrap(),
            Vec::<Uuid>::new()
        );
        let reloaded = LibraryRegistry::load(dir.path()).unwrap();
        assert!(reloaded.invalid.is_empty());
        assert_eq!(reloaded.libraries, vec![on, off, off_replica, control]);
    }

    fn write_registry_values(
        dir: &Path,
        libraries: Vec<serde_json::Value>,
        last_open_record: Option<LibraryRecordId>,
    ) {
        let mut file = serde_json::json!({ "version": 3, "libraries": libraries });
        if let Some(id) = last_open_record {
            file["last_open_record"] = serde_json::to_value(id).unwrap();
        }
        fs::write(
            dir.join("libraries.json"),
            serde_json::to_vec_pretty(&file).unwrap(),
        )
        .unwrap();
    }

    fn read_registry_file(dir: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(dir.join("libraries.json")).unwrap()).unwrap()
    }

    fn registry_libraries(dir: &Path) -> Vec<serde_json::Value> {
        read_registry_file(dir)["libraries"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn record_id_of(value: &serde_json::Value) -> LibraryRecordId {
        serde_json::from_value(value["record_id"].clone()).unwrap()
    }

    #[test]
    fn apple_music_record_has_the_shape_an_older_build_keeps() {
        let record = apple_music_record();
        let value = to_value(&record);
        assert_eq!(
            value["protocol"],
            serde_json::json!({ "type": "apple_music" })
        );
        // A build without the variant hides the record by its id and writes it back as is.
        assert_eq!(hidden_record_id(&value), Some(record.record_id));
    }

    #[test]
    fn invalid_apple_music_record_is_reported_invalid() {
        let dir = TempDir::new().unwrap();
        let mut record = apple_music_record();
        record.fs.push(FsAdapter::Local {
            path: "/music".into(),
        });
        write_registry_values(dir.path(), vec![to_value(&record)], None);
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert!(loaded.libraries.is_empty());
        assert_eq!(
            loaded.invalid,
            vec![(record.record_id, InvalidRecord::ServiceInvalid)]
        );
    }

    #[test]
    fn unknown_protocol_record_is_hidden_and_the_rest_loads() {
        let dir = TempDir::new().unwrap();
        let valid = native_record(Uuid::new_v4(), "/music");
        write_registry_values(
            dir.path(),
            vec![to_value(&valid), unknown_protocol_record()],
            None,
        );
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(loaded.libraries, vec![valid]);
        assert!(loaded.invalid.is_empty());
    }

    #[tokio::test]
    async fn saving_without_hidden_records_keeps_the_previous_bytes() {
        let dir = TempDir::new().unwrap();
        let first = native_record(Uuid::new_v4(), "/first");
        let second = replica_record(Uuid::new_v4(), "owner");
        let write = |libraries: Vec<LibraryRecord>| {
            serde_json::to_vec_pretty(&saved_registry(&libraries)).unwrap()
        };
        fs::write(
            dir.path().join("libraries.json"),
            write(vec![first.clone(), second.clone()]),
        )
        .unwrap();
        let added = LibraryRegistry::register_remote_control(dir.path(), "peer", "Peer")
            .await
            .unwrap();
        assert_eq!(
            fs::read(dir.path().join("libraries.json")).unwrap(),
            write(vec![first, second, added])
        );
    }

    #[tokio::test]
    async fn hidden_records_keep_their_place_across_saves() {
        let dir = TempDir::new().unwrap();
        let first = to_value(&native_record(Uuid::new_v4(), "/first"));
        let second = to_value(&native_record(Uuid::new_v4(), "/second"));
        let mut broken = native_record(Uuid::new_v4(), "/broken");
        broken.fs.clear();
        let broken = to_value(&broken);
        let (a, b, c) = (
            unknown_protocol_record(),
            unknown_protocol_record(),
            unknown_protocol_record(),
        );
        write_registry_values(
            dir.path(),
            vec![
                first.clone(),
                a.clone(),
                b.clone(),
                second.clone(),
                broken.clone(),
                c.clone(),
            ],
            None,
        );
        let added = LibraryRegistry::register_remote_control(dir.path(), "peer", "Peer")
            .await
            .unwrap();
        let added = to_value(&added);
        // Known-invalid records are written after the valid ones, as before.
        assert_eq!(
            registry_libraries(dir.path()),
            vec![
                first.clone(),
                a.clone(),
                b.clone(),
                second.clone(),
                added.clone(),
                c.clone(),
                broken.clone()
            ]
        );

        let first_id = record_id_of(&first);
        let credentials = CredentialStore::open(dir.path());
        assert!(
            LibraryRegistry::remove_record(dir.path(), first_id, &credentials)
                .await
                .unwrap()
        );
        let libraries = registry_libraries(dir.path());
        // Hidden records stay at their recorded index, capped at the end of the list.
        assert_eq!(libraries, vec![second, a, b, added, broken, c]);
    }

    #[tokio::test]
    async fn malformed_record_is_hidden_like_an_unknown_one() {
        let dir = TempDir::new().unwrap();
        let valid = native_record(Uuid::new_v4(), "/music");
        let mut malformed = to_value(&native_record(Uuid::new_v4(), "/other"));
        malformed.as_object_mut().unwrap().remove("alias");
        write_registry_values(dir.path(), vec![to_value(&valid), malformed.clone()], None);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![valid]
        );
        LibraryRegistry::register_remote_control(dir.path(), "peer", "Peer")
            .await
            .unwrap();
        assert_eq!(registry_libraries(dir.path())[1], malformed);
    }

    #[tokio::test]
    async fn last_open_record_at_a_hidden_record_loads_and_is_preserved() {
        let dir = TempDir::new().unwrap();
        let valid = native_record(Uuid::new_v4(), "/music");
        let unknown = unknown_protocol_record();
        let unknown_id = record_id_of(&unknown);
        write_registry_values(
            dir.path(),
            vec![to_value(&valid), unknown],
            Some(unknown_id),
        );
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(loaded.libraries, vec![valid]);
        assert_eq!(loaded.last_open_record, None);

        LibraryRegistry::register_remote_control(dir.path(), "peer", "Peer")
            .await
            .unwrap();
        assert_eq!(
            read_registry_file(dir.path())["last_open_record"],
            serde_json::to_value(unknown_id).unwrap()
        );
    }

    #[tokio::test]
    async fn opening_another_library_replaces_a_hidden_last_open_record() {
        let dir = TempDir::new().unwrap();
        let valid = native_record(Uuid::new_v4(), "/music");
        let unknown = unknown_protocol_record();
        write_registry_values(
            dir.path(),
            vec![to_value(&valid), unknown.clone()],
            Some(record_id_of(&unknown)),
        );
        LibraryRegistry::update(dir.path(), |registry| {
            registry.last_open_record = Some(valid.record_id);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().last_open_record,
            Some(valid.record_id)
        );
        assert!(registry_libraries(dir.path()).contains(&unknown));
    }

    #[test]
    fn last_open_record_at_an_understood_record_is_kept_with_hidden_records() {
        let dir = TempDir::new().unwrap();
        let valid = native_record(Uuid::new_v4(), "/music");
        write_registry_values(
            dir.path(),
            vec![to_value(&valid), unknown_protocol_record()],
            Some(valid.record_id),
        );
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(loaded.last_open_record, Some(valid.record_id));
    }

    #[tokio::test]
    async fn register_peer_service_is_idempotent_and_preserves_existing_alias() {
        let dir = TempDir::new().unwrap();
        let remote_id = Uuid::new_v4();
        let first = LibraryRegistry::register_peer_service(
            dir.path(),
            "peer-fp",
            remote_id,
            "Streaming Service",
        )
        .await
        .unwrap();
        assert_eq!(first.alias, "Streaming Service");
        assert!(matches!(
            first.protocol,
            ProtocolAdapter::RuneForward {
                ref owner_fingerprint,
                mode: RuneForwardMode::Service { library_id },
            } if owner_fingerprint == "peer-fp" && library_id == remote_id
        ));

        // Re-registering the same (fingerprint, remote_library_id) returns the same record
        // without clobbering a user-customized alias.
        LibraryRegistry::update(dir.path(), |registry| {
            registry.libraries[0].alias = "My Custom Name".to_owned();
            Ok(())
        })
        .await
        .unwrap();
        let second = LibraryRegistry::register_peer_service(
            dir.path(),
            "peer-fp",
            remote_id,
            "Upstream Alias",
        )
        .await
        .unwrap();
        assert_eq!(second.record_id, first.record_id);
        assert_eq!(second.alias, "My Custom Name");

        // Round-trip through the JSON on disk: `load` would be served from the cache.
        let on_disk = registry_libraries(dir.path());
        assert_eq!(on_disk.len(), 1);
        assert_eq!(
            serde_json::from_value::<LibraryRecord>(on_disk[0].clone()).unwrap(),
            second
        );
    }

    #[test]
    fn peer_service_record_validation_rejects_fs_and_catalog() {
        let remote_id = Uuid::new_v4();
        let base = LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: "Remote Stream".into(),
            library_id: None,
            protocol: ProtocolAdapter::RuneForward {
                owner_fingerprint: "peer-fp".into(),
                mode: RuneForwardMode::Service {
                    library_id: remote_id,
                },
            },
            fs: Vec::new(),
            catalog: CatalogPlacement::None,
        };
        assert!(base.validate().is_ok());

        let mut with_fs = base.clone();
        with_fs.fs.push(FsAdapter::Local {
            path: "/music".into(),
        });
        assert!(matches!(
            with_fs.validate(),
            Err(InvalidRecord::ServiceInvalid)
        ));

        let mut with_catalog = base.clone();
        with_catalog.catalog = CatalogPlacement::ConfigReplica;
        assert!(matches!(
            with_catalog.validate(),
            Err(InvalidRecord::ServiceInvalid)
        ));

        let mut with_library_id = base;
        with_library_id.library_id = Some(Uuid::new_v4());
        assert!(matches!(
            with_library_id.validate(),
            Err(InvalidRecord::ServiceInvalid)
        ));
    }

    fn cache_key_of(dir: &Path) -> PathBuf {
        registry_cache_key(&dir.join("libraries.json"))
    }

    #[test]
    fn repeated_loads_are_served_from_the_cache_without_reading_the_file() {
        let dir = TempDir::new().unwrap();
        let key = cache_key_of(dir.path());
        // A missing file is cached as well: repeated loads read it only once.
        assert!(
            LibraryRegistry::load(dir.path())
                .unwrap()
                .libraries
                .is_empty()
        );
        assert!(
            LibraryRegistry::load(dir.path())
                .unwrap()
                .libraries
                .is_empty()
        );
        assert_eq!(registry_reads(&key), 1);

        let record = native_record(Uuid::new_v4(), "/music");
        write_registry_values(dir.path(), vec![to_value(&record)], None);
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(loaded.libraries, vec![record.clone()]);
        assert_eq!(registry_reads(&key), 2);
        for _ in 0..10 {
            assert_eq!(
                LibraryRegistry::load(dir.path()).unwrap().libraries,
                vec![record.clone()]
            );
        }
        assert_eq!(registry_reads(&key), 2);
    }

    #[tokio::test]
    async fn save_refreshes_the_cache_so_the_next_load_is_fresh_without_a_read() {
        let dir = TempDir::new().unwrap();
        let key = cache_key_of(dir.path());
        let first = native_record(Uuid::new_v4(), "/first");
        LibraryRegistry::update(dir.path(), |registry| {
            registry.libraries.push(first.clone());
            Ok(())
        })
        .await
        .unwrap();
        // Same-length write: on filesystems with coarse timestamps the file fingerprint
        // can stay identical, so only the save-side cache replacement makes this fresh.
        LibraryRegistry::update(dir.path(), |registry| {
            registry.libraries[0].alias = "Other".into();
            Ok(())
        })
        .await
        .unwrap();
        let reads_before_load = registry_reads(&key);
        let loaded = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(loaded.libraries.len(), 1);
        assert_eq!(loaded.libraries[0].record_id, first.record_id);
        assert_eq!(loaded.libraries[0].alias, "Other");
        assert_eq!(registry_reads(&key), reads_before_load);
    }

    #[test]
    fn external_modification_of_the_file_invalidates_the_cache() {
        let dir = TempDir::new().unwrap();
        let key = cache_key_of(dir.path());
        let first = native_record(Uuid::new_v4(), "/first");
        write_registry_values(dir.path(), vec![to_value(&first)], None);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![first.clone()]
        );
        let reads = registry_reads(&key);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![first.clone()]
        );
        assert_eq!(registry_reads(&key), reads);

        // Different length: the fingerprint no longer matches, so the file is re-read.
        let second = native_record(Uuid::new_v4(), "/second");
        write_registry_values(dir.path(), vec![to_value(&first), to_value(&second)], None);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![first.clone(), second]
        );
        assert_eq!(registry_reads(&key), reads + 1);
        // The re-read state is cached again.
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries.len(),
            2
        );
        assert_eq!(registry_reads(&key), reads + 1);
    }

    #[test]
    fn external_same_length_rewrite_with_a_new_mtime_invalidates_the_cache() {
        let dir = TempDir::new().unwrap();
        let key = cache_key_of(dir.path());
        let first = native_record(Uuid::new_v4(), "/first");
        write_registry_values(dir.path(), vec![to_value(&first)], None);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![first.clone()]
        );
        let reads = registry_reads(&key);

        // Same length, different content: only the modification time tells the writes
        // apart. Wait out coarse filesystem timestamp granularity so it really changes.
        let path = dir.path().join("libraries.json");
        let original_mtime = fs::metadata(&path).unwrap().modified().unwrap();
        let mut changed = first.clone();
        changed.alias = "Other".into();
        let mut changed_mtime = original_mtime;
        for _ in 0..60 {
            write_registry_values(dir.path(), vec![to_value(&changed)], None);
            changed_mtime = fs::metadata(&path).unwrap().modified().unwrap();
            if changed_mtime != original_mtime {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert_ne!(changed_mtime, original_mtime);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![changed]
        );
        assert_eq!(registry_reads(&key), reads + 1);
    }

    #[test]
    fn external_deletion_and_recreation_of_the_file_invalidates_the_cache() {
        let dir = TempDir::new().unwrap();
        let key = cache_key_of(dir.path());
        let record = native_record(Uuid::new_v4(), "/music");
        write_registry_values(dir.path(), vec![to_value(&record)], None);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![record]
        );
        let reads = registry_reads(&key);
        fs::remove_file(dir.path().join("libraries.json")).unwrap();
        assert!(
            LibraryRegistry::load(dir.path())
                .unwrap()
                .libraries
                .is_empty()
        );
        assert_eq!(registry_reads(&key), reads + 1);
        let recreated = native_record(Uuid::new_v4(), "/music2");
        write_registry_values(dir.path(), vec![to_value(&recreated)], None);
        assert_eq!(
            LibraryRegistry::load(dir.path()).unwrap().libraries,
            vec![recreated]
        );
        assert_eq!(registry_reads(&key), reads + 2);
    }

    async fn create_sqlite_with_namespace(path: &Path, namespace: Option<Uuid>) {
        use sea_orm::sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut conn = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .connect()
            .await
            .unwrap();
        sea_orm::sqlx::query("CREATE TABLE sentinel (value TEXT NOT NULL)")
            .execute(&mut conn)
            .await
            .unwrap();
        sea_orm::sqlx::query("INSERT INTO sentinel (value) VALUES ('v1.1.0-catalog')")
            .execute(&mut conn)
            .await
            .unwrap();
        if let Some(ns) = namespace {
            sea_orm::sqlx::query("CREATE TABLE sync_meta (namespace BLOB NOT NULL)")
                .execute(&mut conn)
                .await
                .unwrap();
            sea_orm::sqlx::query("INSERT INTO sync_meta (namespace) VALUES (?1)")
                .bind(ns.as_bytes().as_slice())
                .execute(&mut conn)
                .await
                .unwrap();
        }
        conn.close().await.unwrap();
    }

    #[tokio::test]
    async fn resolve_library_default_rejects_unrecorded_redirected_catalog() {
        let dir = TempDir::new().unwrap();
        let media = dir.path().join("media");
        let db_root = dir.path().join("db");
        fs::create_dir_all(media.join(".rune")).unwrap();
        let storage_key = Uuid::new_v4();
        let db_file = redirected_db_dir(&db_root, storage_key).join(MAIN_DATABASE_FILE);
        create_sqlite_with_namespace(&db_file, None).await;
        let redirect_file = media.join(".rune").join(".redirect");
        fs::write(&redirect_file, storage_key.to_string()).unwrap();

        let fsio = FsIo::new();
        let mut registry = LibraryRegistry::load(dir.path()).unwrap();
        let err = resolve_library_with_db_root(
            &fsio,
            &mut registry,
            &db_root,
            media.to_str().unwrap(),
            "Legacy",
            StorageMode::Redirected(storage_key),
        )
        .await
        .unwrap_err();
        assert!(
            err.downcast_ref::<crate::error::OrphanedRedirectCatalog>()
                .is_some(),
            "expected OrphanedRedirectCatalog, got: {err:#}"
        );
    }

    #[tokio::test]
    async fn resolve_library_adopt_legacy_redirect_preserves_catalog_and_records_owned() {
        let dir = TempDir::new().unwrap();
        let media = dir.path().join("media");
        let db_root = dir.path().join("db");
        fs::create_dir_all(media.join(".rune")).unwrap();
        let storage_key = Uuid::new_v4();
        let expected_ns = Uuid::new_v4();
        let db_file = redirected_db_dir(&db_root, storage_key).join(MAIN_DATABASE_FILE);
        create_sqlite_with_namespace(&db_file, Some(expected_ns)).await;
        let original_bytes = fs::read(&db_file).unwrap();
        let redirect_file = media.join(".rune").join(".redirect");
        fs::write(&redirect_file, storage_key.to_string()).unwrap();

        let fsio = FsIo::new();
        let mut registry = LibraryRegistry::load(dir.path()).unwrap();
        let record = resolve_library_with_db_root_with_options(
            &fsio,
            &mut registry,
            &db_root,
            media.to_str().unwrap(),
            "Legacy Redirect",
            StorageMode::Redirected(storage_key),
            true,
        )
        .await
        .unwrap();

        assert_eq!(record.catalog_library_id(), Some(expected_ns));
        assert_eq!(record.catalog, CatalogPlacement::Redirected(storage_key));
        assert_eq!(record.protocol, ProtocolAdapter::Native);
        assert_eq!(local_authority(&record), LegacyAuthority::Owned);
        assert_eq!(
            fs::read_to_string(&redirect_file).unwrap(),
            storage_key.to_string()
        );
        assert_eq!(fs::read(&db_file).unwrap(), original_bytes);
    }

    #[tokio::test]
    async fn resolve_library_adopt_legacy_redirect_rejects_conflicting_key_or_namespace() {
        let dir = TempDir::new().unwrap();
        let media = dir.path().join("media");
        let db_root = dir.path().join("db");
        fs::create_dir_all(media.join(".rune")).unwrap();
        let storage_key = Uuid::new_v4();
        let conflict_ns = Uuid::new_v4();
        let db_file = redirected_db_dir(&db_root, storage_key).join(MAIN_DATABASE_FILE);
        create_sqlite_with_namespace(&db_file, Some(conflict_ns)).await;

        let fsio = FsIo::new();

        // Case 1: invalid record already references the same redirected storage key.
        let invalid_key_record = LibraryRecord {
            record_id: LibraryRecordId(Uuid::new_v4()),
            alias: String::new(),
            library_id: Some(Uuid::new_v4()),
            protocol: ProtocolAdapter::Native,
            fs: Vec::new(),
            catalog: CatalogPlacement::Redirected(storage_key),
        };
        write_registry_values(dir.path(), vec![to_value(&invalid_key_record)], None);
        let mut registry = LibraryRegistry::load(dir.path()).unwrap();
        assert_eq!(registry.invalid_records.len(), 1);
        let err = resolve_library_with_db_root_with_options(
            &fsio,
            &mut registry,
            &db_root,
            media.to_str().unwrap(),
            "Conflict Key",
            StorageMode::Redirected(storage_key),
            true,
        )
        .await
        .unwrap_err();
        assert!(
            err.downcast_ref::<crate::error::OrphanedRedirectCatalog>()
                .is_some(),
            "expected OrphanedRedirectCatalog for storage key conflict, got: {err:#}"
        );

        // Case 2: active record already uses the recovered namespace.
        let existing_ns_record = native_record(conflict_ns, "/existing");
        write_registry_values(dir.path(), vec![to_value(&existing_ns_record)], None);
        let mut registry = LibraryRegistry::load(dir.path()).unwrap();
        let err = resolve_library_with_db_root_with_options(
            &fsio,
            &mut registry,
            &db_root,
            media.to_str().unwrap(),
            "Conflict NS",
            StorageMode::Redirected(storage_key),
            true,
        )
        .await
        .unwrap_err();
        assert!(
            err.downcast_ref::<crate::error::OrphanedRedirectCatalog>()
                .is_some(),
            "expected OrphanedRedirectCatalog for namespace conflict, got: {err:#}"
        );
    }

    #[tokio::test]
    async fn resolve_library_adopt_legacy_redirect_mints_id_without_sync_meta() {
        let dir = TempDir::new().unwrap();
        let media = dir.path().join("media");
        let db_root = dir.path().join("db");
        fs::create_dir_all(media.join(".rune")).unwrap();
        let storage_key = Uuid::new_v4();
        let db_file = redirected_db_dir(&db_root, storage_key).join(MAIN_DATABASE_FILE);
        create_sqlite_with_namespace(&db_file, None).await;
        let original_bytes = fs::read(&db_file).unwrap();
        let redirect_file = media.join(".rune").join(".redirect");
        fs::write(&redirect_file, storage_key.to_string()).unwrap();

        let fsio = FsIo::new();
        let mut registry = LibraryRegistry::load(dir.path()).unwrap();
        let record = resolve_library_with_db_root_with_options(
            &fsio,
            &mut registry,
            &db_root,
            media.to_str().unwrap(),
            "Legacy Redirect No Sync Meta",
            StorageMode::Redirected(storage_key),
            true,
        )
        .await
        .unwrap();

        let library_id = record
            .catalog_library_id()
            .expect("expected minted library id");
        assert!(!library_id.is_nil());
        assert_eq!(record.catalog, CatalogPlacement::Redirected(storage_key));
        assert_eq!(record.protocol, ProtocolAdapter::Native);
        assert_eq!(local_authority(&record), LegacyAuthority::Owned);
        assert_eq!(
            fs::read_to_string(&redirect_file).unwrap(),
            storage_key.to_string()
        );
        assert_eq!(fs::read(&db_file).unwrap(), original_bytes);
    }
}
