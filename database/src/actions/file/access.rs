//! Read-only local access state for catalog files.
use crate::entities::{media_files, sync_download_jobs};
use anyhow::{Result, ensure};
#[cfg(not(target_os = "android"))]
use fsio::FileIoError;
use fsio::{FsIo, StorageLocation, is_document_provider_error, is_document_root_unavailable};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect};
use std::path::Component;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use tokio::task;

const ACCESS_QUERY_CHUNK_SIZE: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioAvailability {
    Local,
    RemoteOnly,
    Unavailable,
    ImportPending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioOrigin {
    Host,
    SyncedCopy,
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedFileAccess {
    pub availability: AudioAvailability,
    pub origin: AudioOrigin,
    pub local_path: Option<PathBuf>,
    pub has_remote_content: bool,
}

pub fn audio_origin(availability: AudioAvailability, directory: &str) -> AudioOrigin {
    if availability != AudioAvailability::Local {
        AudioOrigin::Remote
    } else if super::content::is_managed_directory(directory) {
        AudioOrigin::SyncedCopy
    } else {
        AudioOrigin::Host
    }
}

fn row_has_remote_content(row: &media_files::Model) -> bool {
    matches!(
        (row.content_hash.as_deref(), row.content_size),
        (Some(digest), Some(size)) if size >= 0 && super::content::validate_digest(digest).is_ok()
    )
}

fn resolve_local_row_path(
    fsio: &FsIo,
    root: &Path,
    #[cfg(not(target_os = "android"))] canonical_root: Option<&Path>,
    row: &media_files::Model,
) -> Result<Option<PathBuf>> {
    if !row.local_available || row.file_name.is_empty() {
        return Ok(None);
    }
    let relative = PathBuf::from(&row.directory).join(&row.file_name);
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "invalid local path"
    );
    let path = fsio
        .library_path_prefix(root)
        .unwrap_or(Path::new(""))
        .join(&relative);
    // Remote backends (WebDAV/S3) are read-only catalogs where per-row
    // canonicalize/stat calls trigger a network round-trip per file. Trust the
    // validated catalog path here and let playback report missing objects on open.
    if fsio.storage() == StorageLocation::Remote {
        return Ok(Some(path));
    }
    #[cfg(target_os = "android")]
    {
        return Ok(fsio.is_file_sync(&path)?.then_some(path));
    }
    #[cfg(not(target_os = "android"))]
    {
        let node = match fsio.canonicalize(&path) {
            Ok(node) => node,
            Err(FileIoError::PathNotFound(_)) => return Ok(None),
            Err(FileIoError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        if !node.is_file {
            return Ok(None);
        }
        if relative.starts_with(super::content::MANAGED_AUDIO_DIRECTORY) {
            let Some(canonical_root) = canonical_root else {
                anyhow::bail!("invalid library root");
            };
            #[cfg(windows)]
            let check_path = super::content::canonical_download_path(fsio, &path)?;
            #[cfg(not(windows))]
            let check_path = &node.path;
            ensure!(
                check_path.starts_with(canonical_root),
                "local path escapes library root"
            );
        }
        // Keep the scanned path (symlinks included); canonicalization only
        // proves existence and guards the managed-directory escape check.
        Ok(Some(path))
    }
}

fn row_path(fsio: &FsIo, root: &Path, row: &media_files::Model) -> Result<Option<PathBuf>> {
    #[cfg(not(target_os = "android"))]
    let canonical_root = if fsio.storage() != StorageLocation::Remote
        && row.local_available
        && !row.file_name.is_empty()
        && Path::new(&row.directory).starts_with(super::content::MANAGED_AUDIO_DIRECTORY)
    {
        super::content::canonical_download_path(fsio, root).ok()
    } else {
        None
    };
    resolve_local_row_path(
        fsio,
        root,
        #[cfg(not(target_os = "android"))]
        canonical_root.as_deref(),
        row,
    )
}

pub async fn materialized_path<C: ConnectionTrait>(
    db: &C,
    fsio: &FsIo,
    root: &Path,
    id: i32,
) -> Result<Option<PathBuf>> {
    Ok(materialized_path_with_size(db, fsio, root, id)
        .await?
        .map(|(path, _)| path))
}

pub async fn materialized_path_with_size<C: ConnectionTrait>(
    db: &C,
    fsio: &FsIo,
    root: &Path,
    id: i32,
) -> Result<Option<(PathBuf, Option<u64>)>> {
    let Some(row) = media_files::Entity::find_by_id(id).one(db).await? else {
        return Ok(None);
    };
    let size = row
        .content_size
        .and_then(|value| u64::try_from(value).ok())
        .filter(|&value| value > 0);
    let fsio = fsio.clone();
    let root = root.to_path_buf();
    Ok(task::spawn_blocking(move || row_path(&fsio, &root, &row))
        .await??
        .map(|path| (path, size)))
}

/// Resolve local availability, origin, canonical local path, and remote content
/// eligibility for already-loaded `media_files` rows in a single batched pass.
///
/// Computes `has_remote_content` in-memory, hoists `canonical_download_path`
/// once per batch (skipping it on remote backends), performs at most one
/// `fsio.canonicalize` per local file (zero on remote backends), and queries
/// `sync_download_jobs` only when at least one row lacks local audio.
pub async fn resolve_files_access<C: ConnectionTrait>(
    db: &C,
    fsio: &FsIo,
    root: &Path,
    files: &[media_files::Model],
) -> Result<HashMap<i32, ResolvedFileAccess>> {
    if files.is_empty() {
        return Ok(HashMap::new());
    }

    struct LocalProbe {
        id: i32,
        source_uuid: String,
        directory: String,
        local_path: Option<PathBuf>,
        has_remote_content: bool,
        has_raw_content_identity: bool,
    }

    let owned_files = files.to_vec();
    let fsio = fsio.clone();
    let root = root.to_path_buf();
    let probes = task::spawn_blocking(move || -> Result<Vec<LocalProbe>> {
        #[cfg(not(target_os = "android"))]
        let canonical_root = if fsio.storage() != StorageLocation::Remote
            && owned_files.iter().any(|row| {
                row.local_available
                    && !row.file_name.is_empty()
                    && Path::new(&row.directory)
                        .starts_with(super::content::MANAGED_AUDIO_DIRECTORY)
            }) {
            super::content::canonical_download_path(&fsio, &root).ok()
        } else {
            None
        };

        let mut root_unavailable = false;
        let mut results = Vec::with_capacity(owned_files.len());
        for row in owned_files {
            // A provider can lose its grant while the catalog is open.
            // Keep the row visible with its remaining sources of audio.
            let local_path = if root_unavailable {
                None
            } else {
                match resolve_local_row_path(
                    &fsio,
                    &root,
                    #[cfg(not(target_os = "android"))]
                    canonical_root.as_deref(),
                    &row,
                ) {
                    Ok(path) => path,
                    Err(error) if is_document_provider_error(&error) => {
                        root_unavailable = is_document_root_unavailable(&error);
                        None
                    }
                    Err(error) => return Err(error),
                }
            };
            let has_remote_content = row_has_remote_content(&row);
            let has_raw_content_identity = row.content_hash.is_some() && row.content_size.is_some();
            results.push(LocalProbe {
                id: row.id,
                source_uuid: row.source_uuid,
                directory: row.directory,
                local_path,
                has_remote_content,
                has_raw_content_identity,
            });
        }
        Ok(results)
    })
    .await??;

    let missing_uuids: Vec<String> = probes
        .iter()
        .filter(|probe| probe.local_path.is_none())
        .map(|probe| probe.source_uuid.clone())
        .collect();
    let mut pending: HashSet<String> = HashSet::new();
    for chunk in missing_uuids.chunks(ACCESS_QUERY_CHUNK_SIZE) {
        let rows: Vec<String> = sync_download_jobs::Entity::find()
            .select_only()
            .column(sync_download_jobs::Column::FileUuid)
            .filter(sync_download_jobs::Column::FileUuid.is_in(chunk.iter().cloned()))
            .into_tuple()
            .all(db)
            .await?;
        pending.extend(rows);
    }

    let mut resolved = HashMap::with_capacity(probes.len());
    for probe in probes {
        let availability = if probe.local_path.is_some() {
            AudioAvailability::Local
        } else if pending.contains(&probe.source_uuid) {
            AudioAvailability::ImportPending
        } else if probe.has_raw_content_identity {
            AudioAvailability::RemoteOnly
        } else {
            AudioAvailability::Unavailable
        };
        let origin = audio_origin(availability, &probe.directory);
        resolved.insert(
            probe.id,
            ResolvedFileAccess {
                availability,
                origin,
                local_path: probe.local_path,
                has_remote_content: probe.has_remote_content,
            },
        );
    }
    Ok(resolved)
}

pub async fn audio_availability<C: ConnectionTrait>(
    db: &C,
    fsio: &FsIo,
    root: &Path,
    ids: &[i32],
) -> Result<HashMap<i32, AudioAvailability>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut rows = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(ACCESS_QUERY_CHUNK_SIZE) {
        let mut batch = media_files::Entity::find()
            .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
            .all(db)
            .await?;
        rows.append(&mut batch);
    }
    Ok(resolve_files_access(db, fsio, root, &rows)
        .await?
        .into_iter()
        .map(|(id, access)| (id, access.availability))
        .collect())
}

pub async fn is_materialized<C: ConnectionTrait>(
    db: &C,
    fsio: &FsIo,
    root: &Path,
    id: i32,
) -> Result<bool> {
    Ok(materialized_path(db, fsio, root, id).await?.is_some())
}

pub async fn resolve_local_id<C: ConnectionTrait>(db: &C, id: i32) -> Result<Option<i32>> {
    Ok(media_files::Entity::find_by_id(id)
        .one(db)
        .await?
        .map(|row| row.id))
}

pub async fn remote_required_ids<C: ConnectionTrait>(
    db: &C,
    fsio: &FsIo,
    root: &Path,
    ids: &[i32],
) -> Result<HashSet<i32>> {
    Ok(audio_availability(db, fsio, root, ids)
        .await?
        .into_iter()
        .filter_map(|(id, availability)| (availability != AudioAvailability::Local).then_some(id))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{Database, Set};
    use uuid::Uuid;

    #[tokio::test]
    async fn resolve_files_access_chunks_over_1000_ids_and_classifies_states() -> Result<()> {
        let _ = migration::initialize_node_id("cccccccc-cccc-4ccc-8ccc-cccccccccccc".into());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let temp_dir = tempfile::tempdir()?;
        let fsio = FsIo::new();
        let digest = "a".repeat(64);

        // Create one real local file on disk.
        std::fs::create_dir_all(temp_dir.path().join("album"))?;
        std::fs::write(temp_dir.path().join("album").join("track_1.flac"), b"audio")?;

        let total = 1050i32;
        let mut models = Vec::with_capacity(total as usize);
        let mut pending_uuid = String::new();
        for id in 1..=total {
            let uuid = Uuid::new_v4().to_string();
            let (local_available, dir, name, hash, size) = match id {
                1 => (
                    true,
                    "album".to_owned(),
                    "track_1.flac".to_owned(),
                    Some(digest.clone()),
                    Some(5),
                ),
                2 => {
                    pending_uuid = uuid.clone();
                    (
                        false,
                        String::new(),
                        String::new(),
                        Some(digest.clone()),
                        Some(5),
                    )
                }
                3 => (
                    false,
                    String::new(),
                    String::new(),
                    Some(digest.clone()),
                    Some(5),
                ),
                _ => (false, String::new(), String::new(), None, None),
            };
            models.push(media_files::Model {
                id,
                file_name: name.clone(),
                directory: dir.clone(),
                extension: "flac".to_owned(),
                file_hash: format!("h{id}"),
                last_modified: "1704067200".to_owned(),
                change_token: None,
                cover_art_uuid: None,
                cover_art_checked_at: None,
                sample_rate: 44100,
                duration: 120.into(),
                source_uuid: uuid.clone(),
                local_available,
                content_hash: hash.clone(),
                content_size: size,
            });
            media_files::Entity::insert(media_files::ActiveModel {
                id: Set(id),
                file_name: Set(name),
                directory: Set(dir),
                extension: Set("flac".to_owned()),
                file_hash: Set(format!("h{id}")),
                last_modified: Set("1704067200".to_owned()),
                sample_rate: Set(44100),
                duration: Set(120.into()),
                source_uuid: Set(uuid),
                local_available: Set(local_available),
                content_hash: Set(hash),
                content_size: Set(size),
                ..Default::default()
            })
            .exec(&db)
            .await?;
        }

        sync_download_jobs::Entity::insert(sync_download_jobs::ActiveModel {
            id: Set(Uuid::new_v4().to_string()),
            file_uuid: Set(pending_uuid),
            digest: Set(digest.clone()),
            size: Set(5),
            directory: Set("Rune Sync".to_owned()),
            file_name: Set("pending.flac".to_owned()),
            state: Set("pending".to_owned()),
            attempts: Set(0),
            ..Default::default()
        })
        .exec(&db)
        .await?;

        let resolved = resolve_files_access(&db, &fsio, temp_dir.path(), &models).await?;
        assert_eq!(resolved.len(), total as usize);
        assert_eq!(resolved[&1].availability, AudioAvailability::Local);
        assert_eq!(resolved[&1].origin, AudioOrigin::Host);
        assert!(resolved[&1].local_path.is_some());
        assert!(resolved[&1].has_remote_content);

        assert_eq!(resolved[&2].availability, AudioAvailability::ImportPending);
        assert!(resolved[&2].local_path.is_none());
        assert!(resolved[&2].has_remote_content);

        assert_eq!(resolved[&3].availability, AudioAvailability::RemoteOnly);
        assert!(resolved[&3].has_remote_content);

        assert_eq!(
            resolved[&total].availability,
            AudioAvailability::Unavailable
        );
        assert!(!resolved[&total].has_remote_content);

        // Also verify audio_availability handles >1000 IDs without SQLite variable limit errors.
        let ids: Vec<i32> = (1..=total).collect();
        let avail = audio_availability(&db, &fsio, temp_dir.path(), &ids).await?;
        assert_eq!(avail.len(), total as usize);
        assert_eq!(avail[&1], AudioAvailability::Local);
        assert_eq!(avail[&2], AudioAvailability::ImportPending);
        assert_eq!(avail[&3], AudioAvailability::RemoteOnly);
        assert_eq!(avail[&total], AudioAvailability::Unavailable);

        Ok(())
    }

    struct CountingFsIo {
        inner: FsIo,
        storage: StorageLocation,
        canonicalize_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        canonicalize_path_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        is_file_sync_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        exists_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl fsio::FileIo for CountingFsIo {
        fn name(&self) -> &'static str {
            "CountingFsIo"
        }

        fn storage(&self) -> StorageLocation {
            self.storage
        }

        fn open(
            &self,
            path: &Path,
            open_mode: fsio::OpenMode,
        ) -> Result<Box<dyn fsio::FileStream>, fsio::FileIoError> {
            self.inner.open(path, open_mode)
        }

        async fn open_async(
            &self,
            path: &Path,
            open_mode: fsio::OpenMode,
        ) -> Result<Box<dyn fsio::FileStream>, fsio::FileIoError> {
            self.inner.open_async(path, open_mode).await
        }

        fn read(&self, path: &Path) -> Result<Vec<u8>, fsio::FileIoError> {
            self.inner.read(path)
        }

        fn read_to_string(&self, path: &Path) -> Result<String, fsio::FileIoError> {
            self.inner.read_to_string(path)
        }

        async fn write(&self, path: &Path, contents: &[u8]) -> Result<(), fsio::FileIoError> {
            self.inner.write(path, contents).await
        }

        async fn write_string(&self, path: &Path, contents: &str) -> Result<(), fsio::FileIoError> {
            self.inner.write_string(path, contents).await
        }

        async fn create_dir(
            &self,
            parent: &Path,
            name: &str,
        ) -> Result<PathBuf, fsio::FileIoError> {
            self.inner.create_dir(parent, name).await
        }

        fn create_dir_all(&self, path: &Path) -> Result<(), fsio::FileIoError> {
            self.inner.create_dir_all(path)
        }

        async fn read_dir(&self, path: &Path) -> Result<Vec<fsio::FsNode>, fsio::FileIoError> {
            self.inner.read_dir(path).await
        }

        async fn remove_file(&self, path: &Path) -> Result<(), fsio::FileIoError> {
            self.inner.remove_file(path).await
        }

        async fn remove_dir_all(&self, path: &Path) -> Result<(), fsio::FileIoError> {
            self.inner.remove_dir_all(path).await
        }

        fn walk_dir(
            &self,
            path: &Path,
            follow_links: bool,
            cancel: Option<&tokio_util::sync::CancellationToken>,
        ) -> Result<fsio::DirWalk, fsio::FileIoError> {
            self.inner.walk_dir(path, follow_links, cancel)
        }

        fn exists(&self, path: &Path) -> Result<bool, fsio::FileIoError> {
            self.exists_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.exists(path)
        }

        async fn is_file(&self, path: &Path) -> Result<bool, fsio::FileIoError> {
            self.inner.is_file(path).await
        }

        fn is_file_sync(&self, path: &Path) -> Result<bool, fsio::FileIoError> {
            self.is_file_sync_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.is_file_sync(path)
        }

        async fn is_dir(&self, path: &Path) -> Result<bool, fsio::FileIoError> {
            self.inner.is_dir(path).await
        }

        fn canonicalize_path(&self, path: &Path) -> Result<PathBuf, fsio::FileIoError> {
            self.canonicalize_path_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize_path(path)
        }

        fn canonicalize_path_str(&self, path: &str) -> Result<PathBuf, fsio::FileIoError> {
            self.canonicalize_path_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize_path_str(path)
        }

        fn canonicalize(&self, path: &Path) -> Result<fsio::FsNode, fsio::FileIoError> {
            self.canonicalize_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize(path)
        }

        fn canonicalize_str(&self, path: &str) -> Result<fsio::FsNode, fsio::FileIoError> {
            self.canonicalize_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize_str(path)
        }

        fn modified_time(&self, path: &Path) -> Result<u64, fsio::FileIoError> {
            self.inner.modified_time(path)
        }

        async fn ensure_file(&self, path: &Path) -> Result<fsio::FsNode, fsio::FileIoError> {
            self.inner.ensure_file(path).await
        }

        async fn ensure_directory(&self, path: &Path) -> Result<fsio::FsNode, fsio::FileIoError> {
            self.inner.ensure_directory(path).await
        }
    }

    #[tokio::test]
    async fn resolve_files_access_on_remote_fs_skips_per_file_stat_calls() -> Result<()> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let _ = migration::initialize_node_id("cccccccc-cccc-4ccc-8ccc-cccccccccccc".into());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let digest = "b".repeat(64);
        let root = Path::new("/remote/music");

        let canonicalize_calls = Arc::new(AtomicUsize::new(0));
        let canonicalize_path_calls = Arc::new(AtomicUsize::new(0));
        let is_file_sync_calls = Arc::new(AtomicUsize::new(0));
        let exists_calls = Arc::new(AtomicUsize::new(0));
        let fsio = FsIo::from_inner(Arc::new(CountingFsIo {
            inner: FsIo::new_noop(),
            storage: StorageLocation::Remote,
            canonicalize_calls: Arc::clone(&canonicalize_calls),
            canonicalize_path_calls: Arc::clone(&canonicalize_path_calls),
            is_file_sync_calls: Arc::clone(&is_file_sync_calls),
            exists_calls: Arc::clone(&exists_calls),
        }));

        let models = vec![
            media_files::Model {
                id: 1,
                file_name: "track_1.flac".to_owned(),
                directory: "album".to_owned(),
                extension: "flac".to_owned(),
                file_hash: "h1".to_owned(),
                last_modified: "1704067200".to_owned(),
                change_token: None,
                cover_art_uuid: None,
                cover_art_checked_at: None,
                sample_rate: 44100,
                duration: 120.into(),
                source_uuid: Uuid::new_v4().to_string(),
                local_available: true,
                content_hash: None,
                content_size: None,
            },
            media_files::Model {
                id: 2,
                file_name: "synced.flac".to_owned(),
                directory: super::super::content::MANAGED_AUDIO_DIRECTORY.to_owned(),
                extension: "flac".to_owned(),
                file_hash: "h2".to_owned(),
                last_modified: "1704067200".to_owned(),
                change_token: None,
                cover_art_uuid: None,
                cover_art_checked_at: None,
                sample_rate: 44100,
                duration: 120.into(),
                source_uuid: Uuid::new_v4().to_string(),
                local_available: true,
                content_hash: Some(digest.clone()),
                content_size: Some(42),
            },
            media_files::Model {
                id: 3,
                file_name: String::new(),
                directory: String::new(),
                extension: "flac".to_owned(),
                file_hash: "h3".to_owned(),
                last_modified: "1704067200".to_owned(),
                change_token: None,
                cover_art_uuid: None,
                cover_art_checked_at: None,
                sample_rate: 44100,
                duration: 120.into(),
                source_uuid: Uuid::new_v4().to_string(),
                local_available: false,
                content_hash: Some(digest),
                content_size: Some(42),
            },
        ];

        let resolved = resolve_files_access(&db, &fsio, root, &models).await?;
        assert_eq!(canonicalize_calls.load(Ordering::SeqCst), 0);
        assert_eq!(canonicalize_path_calls.load(Ordering::SeqCst), 0);
        assert_eq!(is_file_sync_calls.load(Ordering::SeqCst), 0);
        assert_eq!(exists_calls.load(Ordering::SeqCst), 0);

        assert_eq!(resolved[&1].availability, AudioAvailability::Local);
        assert_eq!(
            resolved[&1].local_path,
            Some(root.join("album").join("track_1.flac"))
        );
        assert_eq!(resolved[&2].availability, AudioAvailability::Local);
        assert_eq!(resolved[&2].origin, AudioOrigin::SyncedCopy);
        assert_eq!(
            resolved[&2].local_path,
            Some(
                root.join(super::super::content::MANAGED_AUDIO_DIRECTORY)
                    .join("synced.flac")
            )
        );
        assert_eq!(resolved[&3].availability, AudioAvailability::RemoteOnly);
        assert!(resolved[&3].local_path.is_none());
        assert!(resolved[&3].has_remote_content);

        // Path traversal must still be rejected on remote backends.
        let invalid = media_files::Model {
            id: 4,
            file_name: "escape.flac".to_owned(),
            directory: "../outside".to_owned(),
            ..models[0].clone()
        };
        assert!(
            resolve_files_access(&db, &fsio, root, &[invalid])
                .await
                .is_err()
        );

        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resolve_files_access_on_local_fs_preserves_missing_and_symlink_behavior() -> Result<()>
    {
        let _ = migration::initialize_node_id("cccccccc-cccc-4ccc-8ccc-cccccccccccc".into());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let temp_dir = tempfile::tempdir()?;
        let album_dir = temp_dir.path().join("album");
        std::fs::create_dir_all(&album_dir)?;
        let target_path = album_dir.join("real.flac");
        let link_path = album_dir.join("link.flac");
        std::fs::write(&target_path, b"audio")?;
        std::os::unix::fs::symlink(&target_path, &link_path)?;

        let fsio = FsIo::new();
        let models = vec![
            media_files::Model {
                id: 1,
                file_name: "link.flac".to_owned(),
                directory: "album".to_owned(),
                extension: "flac".to_owned(),
                file_hash: "h1".to_owned(),
                last_modified: "1704067200".to_owned(),
                change_token: None,
                cover_art_uuid: None,
                cover_art_checked_at: None,
                sample_rate: 44100,
                duration: 120.into(),
                source_uuid: Uuid::new_v4().to_string(),
                local_available: true,
                content_hash: None,
                content_size: None,
            },
            media_files::Model {
                id: 2,
                file_name: "missing.flac".to_owned(),
                directory: "album".to_owned(),
                extension: "flac".to_owned(),
                file_hash: "h2".to_owned(),
                last_modified: "1704067200".to_owned(),
                change_token: None,
                cover_art_uuid: None,
                cover_art_checked_at: None,
                sample_rate: 44100,
                duration: 120.into(),
                source_uuid: Uuid::new_v4().to_string(),
                local_available: true,
                content_hash: None,
                content_size: None,
            },
        ];

        let resolved = resolve_files_access(&db, &fsio, temp_dir.path(), &models).await?;
        assert_eq!(resolved[&1].availability, AudioAvailability::Local);
        assert_eq!(resolved[&1].local_path, Some(link_path));
        assert_eq!(resolved[&2].availability, AudioAvailability::Unavailable);
        assert!(resolved[&2].local_path.is_none());

        Ok(())
    }
}
