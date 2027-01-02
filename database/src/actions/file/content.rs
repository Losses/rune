//! Verified, bounded transfer of audio blobs.
use crate::sync::model::BlobRef;
use anyhow::{Context, Result, ensure};
use blake3::Hasher;
use fsio::{FsIo, OpenMode};
use sea_orm::{
    ExprTrait,
    sea_query::{Expr, Query},
};
use std::collections;
use std::collections::HashSet;
use std::path::Component;
use std::{
    io::Read,
    path::{Path, PathBuf},
};
use tokio::task;
use uuid::Uuid;

use crate::actions::resolved_metadata::queries::verified_audio;
/// Maximum accepted audio object size (8 GiB).
pub const MAX_BLOB_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Reserved application-managed content; ordinary library scans do not author it.
pub const MANAGED_AUDIO_DIRECTORY: &str = "Rune Sync";

pub(crate) fn canonical_download_path(
    fsio: &FsIo,
    path: &Path,
) -> Result<PathBuf, fsio::FileIoError> {
    // A short Windows root and its long child must use the same path prefix.
    #[cfg(windows)]
    if fsio.storage() == fsio::StorageLocation::Local {
        return std::fs::canonicalize(path).map_err(fsio::FileIoError::Io);
    }
    fsio.canonicalize_path(path)
}

pub fn is_managed_directory(directory: &str) -> bool {
    directory == MANAGED_AUDIO_DIRECTORY
        || directory.starts_with(&format!("{MANAGED_AUDIO_DIRECTORY}/"))
        || directory.starts_with(&format!("{MANAGED_AUDIO_DIRECTORY}\\"))
}

/// Validate the full lowercase BLAKE3 digest used to identify audio.
pub fn validate_digest(digest: &str) -> Result<()> {
    ensure!(
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid blob digest"
    );
    Ok(())
}

/// Validate a filename extension supplied by a peer.
pub fn validate_extension(extension: &str) -> Result<()> {
    ensure!(
        !extension.is_empty()
            && extension.len() <= 12
            && extension
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        "invalid audio extension"
    );
    Ok(())
}

/// Compute a full digest without loading the file into memory.
pub fn hash_file(fsio: &FsIo, path: &Path) -> Result<BlobRef> {
    let mut input = fsio.open(path, OpenMode::Read)?;
    let mut hasher = Hasher::new();
    let mut size = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).context("blob size overflow")?;
        ensure!(size <= MAX_BLOB_BYTES, "blob too large");
        hasher.update(&buffer[..n]);
    }
    Ok(BlobRef {
        digest: hasher.finalize().to_hex().to_string(),
        size,
    })
}

/// Cheap (size, modification time) identity of a file, used to detect a new
/// version landing during inspection or computation without re-reading the body.
/// `None` when the backend cannot report both, so the caller falls back to a
/// full re-hash rather than trusting an incomplete proof.
pub(crate) fn file_version_snapshot(fsio: &FsIo, path: &Path) -> Option<(u64, u64)> {
    let node = fsio.canonicalize(path).ok()?;
    let modified = fsio.modified_time(path).ok()?;
    Some((node.size, modified))
}

/// Execute `work` only while `path` matches `expected`.
///
/// Performs a single pre-work BLAKE3 hash after snapshotting `(size, mtime)`.
/// If the snapshot is available and unchanged after `work`, skips the second
/// full-file hash; otherwise falls back to re-hashing to confirm the bytes did
/// not change mid-flight. Returns `Ok(None)` when pre- or post-verification
/// fails.
pub(crate) fn run_with_verified_content<T>(
    fsio: &FsIo,
    path: &Path,
    expected: &BlobRef,
    work: impl FnOnce() -> Result<T>,
) -> Result<Option<T>> {
    run_with_captured_content(fsio, path, Some(expected), work)
        .map(|result| result.map(|(_, output)| output))
}

/// Maximum audio file size buffered in memory for single-read hash + decode (64 MiB).
/// Larger files fall back to streaming BLAKE3 verification followed by path-based decoding.
pub(crate) const MAX_SINGLE_READ_BYTES: u64 = 64 * 1024 * 1024;

/// Compute the full BLAKE3 digest of `path` in a single read pass. When `size_hint`
/// is present and does not exceed `max_bytes`, also retains the exact file bytes in
/// memory for callers that immediately decode the file. If the file grows past
/// `max_bytes` or memory reservation fails, drops the buffer immediately and finishes
/// streaming the full digest without failing.
pub(crate) fn read_and_hash_file_bounded(
    fsio: &FsIo,
    path: &Path,
    max_bytes: u64,
    size_hint: Option<u64>,
) -> Result<(BlobRef, Option<Vec<u8>>)> {
    let mut input = fsio.open(path, OpenMode::Read)?;
    let mut hasher = Hasher::new();
    let mut size = 0u64;
    let mut chunk = [0u8; 64 * 1024];

    let mut buffer = size_hint
        .filter(|&hint| hint <= max_bytes)
        .and_then(|hint| usize::try_from(hint).ok())
        .and_then(|cap| {
            let mut vec = Vec::new();
            vec.try_reserve_exact(cap).ok().map(|()| vec)
        });

    loop {
        let n = input.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).context("blob size overflow")?;
        ensure!(size <= MAX_BLOB_BYTES, "blob too large");
        let slice = &chunk[..n];
        hasher.update(slice);

        if let Some(vec) = buffer.as_mut() {
            if size <= max_bytes && vec.try_reserve(slice.len()).is_ok() {
                vec.extend_from_slice(slice);
            } else {
                // Drop the partial buffer immediately to release memory and keep hashing.
                buffer = None;
            }
        }
    }

    Ok((
        BlobRef {
            digest: hasher.finalize().to_hex().to_string(),
            size,
        },
        buffer,
    ))
}

/// Execute `work` only while `path` matches `expected`, passing the verified file bytes
/// when the file fits within [`MAX_SINGLE_READ_BYTES`].
pub(crate) fn run_with_verified_content_bytes<T>(
    fsio: &FsIo,
    path: &Path,
    expected: &BlobRef,
    work: impl FnOnce(Option<Vec<u8>>) -> Result<T>,
) -> Result<Option<T>> {
    run_with_captured_content_bytes(fsio, path, Some(expected), work)
        .map(|result| result.map(|(_, output)| output))
}

/// Execute `work` and capture the file's verified content identity.
///
/// For files whose pre-work snapshot reports a size at or below
/// [`MAX_SINGLE_READ_BYTES`], reads and BLAKE3-hashes the entire file in a single pass
/// and passes the exact bytes to `work(Some(bytes))` so downstream decoders do not
/// reopen or re-read the file. Larger files or backends without snapshot metadata fall
/// back cleanly to streaming `hash_file` and `work(None)`.
pub(crate) fn run_with_captured_content_bytes<T>(
    fsio: &FsIo,
    path: &Path,
    expected: Option<&BlobRef>,
    work: impl FnOnce(Option<Vec<u8>>) -> Result<T>,
) -> Result<Option<(BlobRef, T)>> {
    let before = file_version_snapshot(fsio, path);
    let (computed, bytes) = match before {
        Some((size, _)) if size <= MAX_SINGLE_READ_BYTES => {
            read_and_hash_file_bounded(fsio, path, MAX_SINGLE_READ_BYTES, Some(size))?
        }
        _ => (hash_file(fsio, path)?, None),
    };
    if let Some(expected) = expected
        && computed != *expected
    {
        return Ok(None);
    }
    let output = work(bytes)?;
    let unchanged = before.is_some() && file_version_snapshot(fsio, path) == before;
    if !unchanged && hash_file(fsio, path)? != computed {
        return Ok(None);
    }
    Ok(Some((computed, output)))
}

/// Execute `work` and capture the file's verified content identity.
///
/// When `expected` is provided, returns `Ok(None)` if the file does not match
/// it before or after `work`. When `expected` is `None` (for example after a
/// remote scan deferred full-file hashing), computes the identity once before
/// `work` and re-hashes afterwards only if the `(size, mtime)` snapshot changed
/// or is unavailable.
pub(crate) fn run_with_captured_content<T>(
    fsio: &FsIo,
    path: &Path,
    expected: Option<&BlobRef>,
    work: impl FnOnce() -> Result<T>,
) -> Result<Option<(BlobRef, T)>> {
    let before = file_version_snapshot(fsio, path);
    let computed = hash_file(fsio, path)?;
    if let Some(expected) = expected
        && computed != *expected
    {
        return Ok(None);
    }
    let output = work()?;
    let unchanged = before.is_some() && file_version_snapshot(fsio, path) == before;
    if !unchanged && hash_file(fsio, path)? != computed {
        return Ok(None);
    }
    Ok(Some((computed, output)))
}

/// Return the local download path after validating all remote components.
pub fn blob_path(fsio: &FsIo, root: &Path, digest: &str, extension: &str) -> Result<PathBuf> {
    validate_digest(digest)?;
    validate_extension(extension)?;
    ensure!(
        !root.components().any(|c| matches!(c, Component::ParentDir)),
        "invalid library root"
    );
    let dir = root.join(MANAGED_AUDIO_DIRECTORY);
    fsio.create_dir_all(&dir)?;
    #[cfg(not(target_os = "android"))]
    {
        let canonical_root = canonical_download_path(fsio, root).context("invalid library root")?;
        let canonical_dir = canonical_download_path(fsio, &dir)?;
        ensure!(
            canonical_dir.starts_with(&canonical_root),
            "download directory escapes library root"
        );
        Ok(canonical_dir.join(format!("{digest}.{extension}")))
    }
    #[cfg(target_os = "android")]
    Ok(dir.join(format!("{digest}.{extension}")))
}

/// Return a distinct managed path for a track even when other tracks share its content.
pub fn blob_path_for_track(
    fsio: &FsIo,
    root: &Path,
    track_id: Uuid,
    digest: &str,
    extension: &str,
) -> Result<PathBuf> {
    let base = blob_path(fsio, root, digest, extension)?;
    let directory = base
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing download directory"))?
        .join(track_id.to_string());
    fsio.create_dir_all(&directory)?;
    #[cfg(not(target_os = "android"))]
    {
        let parent = canonical_download_path(fsio, base.parent().unwrap())?;
        let canonical = canonical_download_path(fsio, &directory)?;
        ensure!(
            canonical.starts_with(parent),
            "track directory escapes library root"
        );
        Ok(canonical.join(format!("{digest}.{extension}")))
    }
    #[cfg(target_os = "android")]
    Ok(directory.join(format!("{digest}.{extension}")))
}

use super::access::materialized_path;
use crate::{
    actions::resolved_metadata,
    entities::{media_files, sync_download_jobs},
    sync::SeaOrmSyncStore,
};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect, TransactionTrait,
};

pub async fn catalog_track(
    db: &DatabaseConnection,
    local_file_id: i32,
) -> Result<Option<(Uuid, BlobRef, String)>> {
    let Some(file) = media_files::Entity::find_by_id(local_file_id)
        .one(db)
        .await?
    else {
        return Ok(None);
    };
    Ok(match (file.content_hash, file.content_size) {
        (Some(digest), Some(size)) => {
            validate_digest(&digest)?;
            Some((
                file.source_uuid.parse()?,
                BlobRef {
                    digest,
                    size: u64::try_from(size)?,
                },
                file.extension,
            ))
        }
        _ => None,
    })
}

/// Identify rows that carry a valid portable audio content identity.
pub async fn remote_content_ids(
    db: &DatabaseConnection,
    ids: &[i32],
) -> Result<collections::HashSet<i32>> {
    let mut found = HashSet::new();
    for chunk in ids.chunks(512) {
        let rows = media_files::Entity::find()
            .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
            .filter(media_files::Column::ContentHash.is_not_null())
            .filter(media_files::Column::ContentSize.is_not_null())
            .all(db)
            .await?;
        found.extend(rows.into_iter().filter_map(|row| {
            match (row.content_hash.as_deref(), row.content_size) {
                (Some(digest), Some(size)) if size >= 0 && validate_digest(digest).is_ok() => {
                    Some(row.id)
                }
                _ => None,
            }
        }));
    }
    Ok(found)
}

// Managed copies are reverified by the verifier and user files by the scanner;
// downloaders also verify the full digest before attaching received bytes.
pub async fn local_audio_path(
    db: &DatabaseConnection,
    fsio: &FsIo,
    root: &Path,
    id: Uuid,
    blob: &BlobRef,
) -> Result<Option<PathBuf>> {
    validate_digest(&blob.digest)?;
    let Some(file) = media_files::Entity::find()
        .filter(media_files::Column::SourceUuid.eq(id.to_string()))
        .one(db)
        .await?
    else {
        return Ok(None);
    };
    if file.content_hash.as_deref() != Some(&blob.digest)
        || file.content_size != Some(i64::try_from(blob.size)?)
    {
        return Ok(None);
    }
    let Some(path) = materialized_path(db, fsio, root, file.id).await? else {
        return Ok(None);
    };
    if fsio
        .canonicalize(&path)
        .is_ok_and(|node| node.is_file && node.size == blob.size)
    {
        Ok(Some(path))
    } else {
        Ok(None)
    }
}

pub async fn cached_blob_path(
    db: &DatabaseConnection,
    fsio: &FsIo,
    root: &Path,
    digest: &str,
) -> Result<Option<PathBuf>> {
    validate_digest(digest)?;
    for file in media_files::Entity::find()
        .filter(media_files::Column::ContentHash.eq(digest))
        .filter(media_files::Column::LocalAvailable.eq(true))
        .all(db)
        .await?
    {
        let Some(size) = file.content_size else {
            continue;
        };
        let blob = BlobRef {
            digest: digest.to_owned(),
            size: u64::try_from(size)?,
        };
        if let Some(path) =
            local_audio_path(db, fsio, root, file.source_uuid.parse()?, &blob).await?
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub async fn attach_download(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    fsio: &FsIo,
    root: &Path,
    track_id: Uuid,
    blob: &BlobRef,
    path: &Path,
) -> Result<()> {
    #[cfg(not(target_os = "android"))]
    let (canonical_root, canonical) = (
        canonical_download_path(fsio, root)?,
        canonical_download_path(fsio, path)?,
    );
    #[cfg(not(target_os = "android"))]
    let relative = canonical
        .strip_prefix(&canonical_root)
        .context("download escapes library root")?;
    #[cfg(target_os = "android")]
    let relative = path.strip_prefix(root)?;
    let expected = blob.clone();
    let reader = fsio.clone();
    let download = path.to_owned();
    let cache = root.join(MANAGED_AUDIO_DIRECTORY);
    let resolved = task::spawn_blocking(move || -> Result<_> {
        ensure!(
            hash_file(&reader, &download)? == expected,
            "download digest or size mismatch"
        );
        let metadata = reader
            .canonicalize(&download)
            .map_err(anyhow::Error::from)
            .and_then(|node| metadata::resolve::read_managed_audio(&reader, &node, &cache));
        match metadata {
            Ok(metadata) if metadata.audio.sample_rate.is_some() => Ok(Some(metadata)),
            Ok(_) => Ok(None),
            Err(error) if fsio::is_document_provider_error(&error) => Err(error),
            Err(error) => {
                log::warn!("Cannot read metadata for downloaded track {track_id}: {error:#}");
                Ok(None)
            }
        }
    })
    .await
    .context("download verification task failed")??;
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "invalid download path"
    );
    let directory = relative
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .to_string_lossy()
        .into_owned();
    let name = relative
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("missing filename"))?
        .to_string_lossy()
        .into_owned();
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    store.identity_on(&tx).await?;
    let row = media_files::Entity::find()
        .filter(media_files::Column::SourceUuid.eq(track_id.to_string()))
        .one(&tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("downloaded file no longer exists"))?;
    ensure!(
        row.content_hash.as_deref() == Some(&blob.digest)
            && row.content_size == Some(i64::try_from(blob.size)?),
        "downloaded file changed during transfer"
    );
    let job = sync_download_jobs::Entity::find()
        .filter(sync_download_jobs::Column::FileUuid.eq(track_id.to_string()))
        .filter(sync_download_jobs::Column::Digest.eq(&blob.digest))
        .one(&tx)
        .await?;
    if let Some(job) = &job {
        ensure!(
            job.directory == directory
                && job.file_name == name
                && job.size == i64::try_from(blob.size)?,
            "download job mismatch"
        );
        media_files::Entity::update_many()
            .col_expr(media_files::Column::Directory, Expr::value(directory))
            .col_expr(media_files::Column::FileName, Expr::value(name))
            .col_expr(media_files::Column::LocalAvailable, Expr::value(true))
            .filter(media_files::Column::Id.eq(row.id))
            .exec(&tx)
            .await?;
    } else {
        ensure!(
            row.local_available
                && Path::new(&row.directory) == Path::new(&directory)
                && row.file_name == name,
            "missing download job"
        );
    }

    // A verified download keeps the catalog track's identity and uses the scanner's index writer.
    if let Some(resolved) = resolved {
        resolved_metadata::store_download(&tx, &row, &resolved).await?;
    }
    if let Some(job) = job {
        sync_download_jobs::Entity::delete_by_id(job.id)
            .exec(&tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Backfill an already attached cache file when its current bytes have no rich index.
pub(in crate::actions) async fn index_cached_download(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    fsio: &FsIo,
    description: &metadata::describe::FileDescription,
) -> Result<()> {
    let Some(root) = description.lib_path.as_deref() else {
        return Ok(());
    };
    // Download records use filesystem separators, while scan descriptions use slashes.
    let native_directory = description
        .rel_path
        .parent()
        .and_then(Path::to_str)
        .unwrap_or_default();
    use crate::entities::music_metadata::audio as indexed;
    use media_files::Column as C;
    let existing = Query::select()
        .column(indexed::Column::FileId)
        .from(verified_audio())
        .and_where(
            Expr::col(indexed::Column::FileId.as_column_ref()).eq(Expr::col(C::Id.as_column_ref())),
        )
        .to_owned();
    let row = media_files::Entity::find()
        .select_only()
        .columns([C::SourceUuid, C::ContentHash, C::ContentSize])
        .filter(C::Directory.is_in([native_directory, description.directory.as_str()]))
        .filter(C::FileName.eq(&description.file_name))
        .filter(C::LocalAvailable.eq(true))
        .filter(C::ContentHash.is_not_null())
        .filter(C::ContentSize.is_not_null())
        .filter(Expr::not_exists(existing))
        .into_tuple::<(String, String, i64)>()
        .one(db)
        .await?;
    let Some((track, digest, size)) = row else {
        return Ok(());
    };
    let blob = BlobRef {
        digest,
        size: u64::try_from(size)?,
    };
    attach_download(
        db,
        store,
        fsio,
        root,
        track.parse()?,
        &blob,
        &description.raw_node.path,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{Database, Set};

    #[tokio::test]
    async fn portable_identity_is_independent_of_local_availability() -> Result<()> {
        let _ = migration::initialize_node_id("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let digest = "a".repeat(64);
        for (id, local, hash, size) in [
            (1, true, Some(digest.clone()), Some(7)),
            (2, false, Some(digest.clone()), Some(7)),
            (3, false, Some("invalid".to_string()), Some(7)),
            (4, false, Some(digest.clone()), Some(-1)),
            (5, false, None, None),
        ] {
            media_files::Entity::insert(media_files::ActiveModel {
                id: Set(id),
                file_name: Set(format!("{id}.ogg")),
                directory: Set(String::new()),
                extension: Set("ogg".into()),
                file_hash: Set(String::new()),
                last_modified: Set(String::new()),
                sample_rate: Set(1),
                duration: Set(1.into()),
                source_uuid: Set(Uuid::new_v4().to_string()),
                local_available: Set(local),
                content_hash: Set(hash),
                content_size: Set(size),
                ..Default::default()
            })
            .exec(&db)
            .await?;
        }
        assert!(catalog_track(&db, 1).await?.is_some());
        assert!(catalog_track(&db, 2).await?.is_some());
        assert!(catalog_track(&db, 3).await.is_err());
        assert!(catalog_track(&db, 4).await.is_err());
        assert!(catalog_track(&db, 5).await?.is_none());
        assert_eq!(
            remote_content_ids(&db, &[1, 2, 3, 4, 5, 99]).await?,
            std::collections::HashSet::from([1, 2])
        );
        Ok(())
    }

    #[test]
    fn run_with_verified_content_guards_unchanged_and_modified_files() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let path = temp_dir.path().join("sample.bin");
        std::fs::write(&path, b"original-audio-bytes")?;
        let fsio = FsIo::new();
        let expected = hash_file(&fsio, &path)?;

        // Unchanged file succeeds and returns work output.
        let unchanged = run_with_verified_content(&fsio, &path, &expected, || Ok(42usize))?;
        assert_eq!(unchanged, Some(42));

        // Mismatched pre-hash short-circuits without running work.
        let wrong_expected = BlobRef {
            digest: "0".repeat(64),
            size: expected.size,
        };
        let mut ran = false;
        let pre_mismatch = run_with_verified_content(&fsio, &path, &wrong_expected, || {
            ran = true;
            Ok(99usize)
        })?;
        assert_eq!(pre_mismatch, None);
        assert!(!ran);

        // File modified during work is discarded via post-verification fallback.
        let mid_flight_modified = run_with_verified_content(&fsio, &path, &expected, || {
            std::fs::write(&path, b"different-audio-bytes-after-start")?;
            Ok(7usize)
        })?;
        assert_eq!(mid_flight_modified, None);

        Ok(())
    }

    #[test]
    fn read_and_hash_file_bounded_covers_fast_path_and_fallbacks() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let path = temp_dir.path().join("bounded.bin");
        // Larger than one 64 KiB read chunk so mid-read cap overflow is exercised.
        let payload: Vec<u8> = (0..(150 * 1024usize)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &payload)?;
        let fsio = FsIo::new();
        let expected = hash_file(&fsio, &path)?;

        // Fast path: size fits within cap -> exact digest and exact bytes returned.
        let (blob, bytes) =
            read_and_hash_file_bounded(&fsio, &path, 256 * 1024, Some(payload.len() as u64))?;
        assert_eq!(blob, expected);
        assert_eq!(bytes.as_deref(), Some(payload.as_slice()));

        // Fallback: size hint exceeds cap -> no buffer allocated, exact digest returned.
        let (blob, bytes) =
            read_and_hash_file_bounded(&fsio, &path, 64 * 1024, Some(payload.len() as u64))?;
        assert_eq!(blob, expected);
        assert!(bytes.is_none());

        // Fallback: file grows past cap mid-read -> buffer dropped, exact digest returned.
        let (blob, bytes) = read_and_hash_file_bounded(&fsio, &path, 100 * 1024, Some(1024))?;
        assert_eq!(blob, expected);
        assert!(bytes.is_none());

        // Fallback: unknown size hint -> streaming digest only.
        let (blob, bytes) = read_and_hash_file_bounded(&fsio, &path, 256 * 1024, None)?;
        assert_eq!(blob, expected);
        assert!(bytes.is_none());

        Ok(())
    }

    #[test]
    fn run_with_verified_content_bytes_passes_exact_bytes_and_guards_drift() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let path = temp_dir.path().join("verified_bytes.bin");
        let payload = b"single-read-blake3-payload-with-trailing-bytes".to_vec();
        std::fs::write(&path, &payload)?;
        let fsio = FsIo::new();
        let expected = hash_file(&fsio, &path)?;

        let unchanged = run_with_verified_content_bytes(&fsio, &path, &expected, |bytes| {
            assert_eq!(bytes.as_deref(), Some(payload.as_slice()));
            Ok(bytes.map(|b| b.len()))
        })?;
        assert_eq!(unchanged, Some(Some(payload.len())));

        let wrong_expected = BlobRef {
            digest: "0".repeat(64),
            size: expected.size,
        };
        let mut ran = false;
        let pre_mismatch =
            run_with_verified_content_bytes(&fsio, &path, &wrong_expected, |_bytes| {
                ran = true;
                Ok(1usize)
            })?;
        assert_eq!(pre_mismatch, None);
        assert!(!ran);

        let mid_flight_modified =
            run_with_verified_content_bytes(&fsio, &path, &expected, |bytes| {
                assert_eq!(bytes.as_deref(), Some(payload.as_slice()));
                std::fs::write(&path, b"mutated-during-decode-with-different-length")?;
                Ok(2usize)
            })?;
        assert_eq!(mid_flight_modified, None);

        Ok(())
    }
}
