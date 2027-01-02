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
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    fmt,
    io::Read,
    path::{Path, PathBuf},
};
use tokio::task;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Error returned when a streaming file read or BLAKE3 hash is cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileReadCancelled;

impl fmt::Display for FileReadCancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("file read cancelled")
    }
}

impl std::error::Error for FileReadCancelled {}

fn is_read_cancelled(cancel_token: Option<&CancellationToken>) -> bool {
    cancel_token.is_some_and(CancellationToken::is_cancelled)
}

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
    hash_file_cancellable(fsio, path, None)
}

/// Compute a full digest without loading the file into memory, aborting promptly
/// with [`FileReadCancelled`] when `cancel_token` is cancelled.
pub fn hash_file_cancellable(
    fsio: &FsIo,
    path: &Path,
    cancel_token: Option<&CancellationToken>,
) -> Result<BlobRef> {
    if is_read_cancelled(cancel_token) {
        return Err(FileReadCancelled.into());
    }
    let mut input = fsio.open(path, OpenMode::Read)?;
    let mut hasher = Hasher::new();
    let mut size = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if is_read_cancelled(cancel_token) {
            return Err(FileReadCancelled.into());
        }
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
#[cfg(test)]
pub(crate) fn run_with_verified_content<T>(
    fsio: &FsIo,
    path: &Path,
    expected: &BlobRef,
    work: impl FnOnce() -> Result<T>,
) -> Result<Option<T>> {
    run_with_captured_content(fsio, path, Some(expected), work)
        .map(|result| result.map(|(_, output)| output))
}

/// Maximum audio file size buffered in memory for single-read hash + decode.
/// Tightened on mobile platforms to reduce concurrent OOM risk; larger files
/// fall back to streaming BLAKE3 verification followed by path-based decoding.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) const MAX_SINGLE_READ_BYTES: u64 = 16 * 1024 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const MAX_SINGLE_READ_BYTES: u64 = 64 * 1024 * 1024;

/// Shared process-wide memory budget for concurrent single-read audio buffers.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) const MAX_SHARED_SINGLE_READ_BYTES: u64 = 32 * 1024 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const MAX_SHARED_SINGLE_READ_BYTES: u64 = 256 * 1024 * 1024;

static SHARED_SINGLE_READ_BYTES_USED: AtomicU64 = AtomicU64::new(0);

/// Captured file bytes paired with the active [`ByteBudgetGuard`] reservation
/// so `SHARED_SINGLE_READ_BYTES_USED` remains accounted for until decode completes.
#[derive(Debug)]
pub(crate) struct CapturedContentBytes {
    pub(crate) bytes: Vec<u8>,
    pub(crate) guard: ByteBudgetGuard,
}

/// RAII reservation against [`MAX_SHARED_SINGLE_READ_BYTES`].
#[derive(Debug)]
pub(crate) struct ByteBudgetGuard {
    counter: &'static AtomicU64,
    limit: u64,
    bytes: u64,
}

impl ByteBudgetGuard {
    fn try_reserve(bytes: u64) -> Option<Self> {
        Self::try_reserve_from(
            &SHARED_SINGLE_READ_BYTES_USED,
            MAX_SHARED_SINGLE_READ_BYTES,
            bytes,
        )
    }

    fn try_reserve_from(counter: &'static AtomicU64, limit: u64, bytes: u64) -> Option<Self> {
        if bytes == 0 {
            return Some(Self {
                counter,
                limit,
                bytes: 0,
            });
        }
        let mut current = counter.load(Ordering::Acquire);
        loop {
            let next = current.checked_add(bytes)?;
            if next > limit {
                return None;
            }
            match counter.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    return Some(Self {
                        counter,
                        limit,
                        bytes,
                    });
                }
                Err(actual) => current = actual,
            }
        }
    }

    /// Reconcile the reserved byte count with the actual captured buffer length
    /// if the file shrunk or grew after `size_hint` was sampled.
    ///
    /// Returns `false` if the buffer grew and the extra delta cannot fit within
    /// the shared byte budget limit, leaving `self.bytes` unchanged so dropping
    /// the guard releases the original reservation cleanly without overshooting.
    fn reconcile(&mut self, actual_bytes: u64) -> bool {
        if actual_bytes == self.bytes {
            return true;
        }
        if actual_bytes < self.bytes {
            self.counter
                .fetch_sub(self.bytes - actual_bytes, Ordering::Release);
            self.bytes = actual_bytes;
            return true;
        }
        let delta = actual_bytes - self.bytes;
        let mut current = self.counter.load(Ordering::Acquire);
        loop {
            let Some(next) = current.checked_add(delta) else {
                return false;
            };
            if next > self.limit {
                return false;
            }
            match self.counter.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.bytes = actual_bytes;
                    return true;
                }
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for ByteBudgetGuard {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.counter.fetch_sub(self.bytes, Ordering::Release);
        }
    }
}

/// Compute the full BLAKE3 digest of `path` in a single read pass. When `size_hint`
/// is present and does not exceed `max_bytes`, also retains the exact file bytes in
/// memory along with its active [`ByteBudgetGuard`] reservation for callers that
/// immediately decode the file. If the file grows past `max_bytes`, the shared byte
/// budget is exhausted, or memory reservation fails, drops the buffer immediately
/// and finishes streaming the full digest without failing.
/// Aborts promptly with [`FileReadCancelled`] when `cancel_token` is cancelled.
pub(crate) fn read_and_hash_file_bounded(
    fsio: &FsIo,
    path: &Path,
    max_bytes: u64,
    size_hint: Option<u64>,
    cancel_token: Option<&CancellationToken>,
) -> Result<(BlobRef, Option<CapturedContentBytes>)> {
    if is_read_cancelled(cancel_token) {
        return Err(FileReadCancelled.into());
    }
    let mut input = fsio.open(path, OpenMode::Read)?;
    let mut hasher = Hasher::new();
    let mut size = 0u64;
    let mut chunk = [0u8; 64 * 1024];

    let mut budget_guard = None;
    let mut buffer = size_hint
        .filter(|&hint| hint <= max_bytes)
        .and_then(|hint| {
            let guard = ByteBudgetGuard::try_reserve(hint)?;
            let cap = usize::try_from(hint).ok()?;
            let mut vec = Vec::new();
            vec.try_reserve_exact(cap).ok()?;
            budget_guard = Some(guard);
            Some(vec)
        });

    loop {
        if is_read_cancelled(cancel_token) {
            return Err(FileReadCancelled.into());
        }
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
                budget_guard = None;
            }
        }
    }

    let captured = match (buffer, budget_guard) {
        (Some(bytes), Some(mut guard)) => {
            if guard.reconcile(bytes.len() as u64) {
                Some(CapturedContentBytes { bytes, guard })
            } else {
                drop(bytes);
                drop(guard);
                None
            }
        }
        _ => None,
    };
    Ok((
        BlobRef {
            digest: hasher.finalize().to_hex().to_string(),
            size,
        },
        captured,
    ))
}

/// Execute `work` only while `path` matches `expected`, passing the verified file bytes
/// when the file fits within [`MAX_SINGLE_READ_BYTES`] and the shared byte budget.
pub(crate) fn run_with_verified_content_bytes<T>(
    fsio: &FsIo,
    path: &Path,
    expected: &BlobRef,
    cancel_token: Option<&CancellationToken>,
    work: impl FnOnce(Option<Vec<u8>>) -> Result<T>,
) -> Result<Option<T>> {
    run_with_captured_content_bytes(fsio, path, Some(expected), cancel_token, work)
        .map(|result| result.map(|(_, output)| output))
}

/// Execute `work` and capture the file's verified content identity.
///
/// For files whose pre-work snapshot reports a size at or below
/// [`MAX_SINGLE_READ_BYTES`], reads and BLAKE3-hashes the entire file in a single pass
/// and passes the exact bytes to `work(Some(bytes))` so downstream decoders do not
/// reopen or re-read the file. Larger files, exhausted byte budgets, or backends without
/// snapshot metadata fall back cleanly to streaming `hash_file_cancellable` and `work(None)`.
/// The [`ByteBudgetGuard`] reservation remains held for the entire duration of `work(bytes)`.
/// Returns `Ok(None)` immediately when `cancel_token` is cancelled.
pub(crate) fn run_with_captured_content_bytes<T>(
    fsio: &FsIo,
    path: &Path,
    expected: Option<&BlobRef>,
    cancel_token: Option<&CancellationToken>,
    work: impl FnOnce(Option<Vec<u8>>) -> Result<T>,
) -> Result<Option<(BlobRef, T)>> {
    if is_read_cancelled(cancel_token) {
        return Ok(None);
    }
    let before = file_version_snapshot(fsio, path);
    let read_res = match before {
        Some((size, _)) if size <= MAX_SINGLE_READ_BYTES => {
            read_and_hash_file_bounded(fsio, path, MAX_SINGLE_READ_BYTES, Some(size), cancel_token)
        }
        _ => hash_file_cancellable(fsio, path, cancel_token).map(|blob| (blob, None)),
    };
    let (computed, captured) = match read_res {
        Ok(pair) => pair,
        Err(err) if err.downcast_ref::<FileReadCancelled>().is_some() => return Ok(None),
        Err(err) => return Err(err),
    };
    if let Some(expected) = expected
        && computed != *expected
    {
        return Ok(None);
    }
    if is_read_cancelled(cancel_token) {
        return Ok(None);
    }
    let output = {
        let (bytes, _budget_guard) = match captured {
            Some(captured) => (Some(captured.bytes), Some(captured.guard)),
            None => (None, None),
        };
        work(bytes)?
    };
    let unchanged = before.is_some() && file_version_snapshot(fsio, path) == before;
    if !unchanged {
        match hash_file_cancellable(fsio, path, cancel_token) {
            Ok(rehashed) if rehashed == computed => {}
            Ok(_) => return Ok(None),
            Err(err) if err.downcast_ref::<FileReadCancelled>().is_some() => return Ok(None),
            Err(err) => return Err(err),
        }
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
#[cfg(test)]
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
        let (blob, captured) =
            read_and_hash_file_bounded(&fsio, &path, 256 * 1024, Some(payload.len() as u64), None)?;
        assert_eq!(blob, expected);
        assert_eq!(
            captured.as_ref().map(|c| c.bytes.as_slice()),
            Some(payload.as_slice())
        );
        drop(captured);

        // Fallback: size hint exceeds cap -> no buffer allocated, exact digest returned.
        let (blob, captured) =
            read_and_hash_file_bounded(&fsio, &path, 64 * 1024, Some(payload.len() as u64), None)?;
        assert_eq!(blob, expected);
        assert!(captured.is_none());

        // Fallback: file grows past cap mid-read -> buffer dropped, exact digest returned.
        let (blob, captured) =
            read_and_hash_file_bounded(&fsio, &path, 100 * 1024, Some(1024), None)?;
        assert_eq!(blob, expected);
        assert!(captured.is_none());

        // Fallback: unknown size hint -> streaming digest only.
        let (blob, captured) = read_and_hash_file_bounded(&fsio, &path, 256 * 1024, None, None)?;
        assert_eq!(blob, expected);
        assert!(captured.is_none());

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

        let unchanged = run_with_verified_content_bytes(&fsio, &path, &expected, None, |bytes| {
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
            run_with_verified_content_bytes(&fsio, &path, &wrong_expected, None, |_bytes| {
                ran = true;
                Ok(1usize)
            })?;
        assert_eq!(pre_mismatch, None);
        assert!(!ran);

        let mid_flight_modified =
            run_with_verified_content_bytes(&fsio, &path, &expected, None, |bytes| {
                assert_eq!(bytes.as_deref(), Some(payload.as_slice()));
                std::fs::write(&path, b"mutated-during-decode-with-different-length")?;
                Ok(2usize)
            })?;
        assert_eq!(mid_flight_modified, None);

        Ok(())
    }

    #[test]
    fn cancellation_token_aborts_hash_and_bounded_reads() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let path = temp_dir.path().join("cancel.bin");
        let payload = vec![42u8; 128 * 1024];
        std::fs::write(&path, &payload)?;
        let fsio = FsIo::new();
        let expected = hash_file(&fsio, &path)?;

        let cancelled = CancellationToken::new();
        cancelled.cancel();

        let hash_err = hash_file_cancellable(&fsio, &path, Some(&cancelled)).unwrap_err();
        assert!(hash_err.downcast_ref::<FileReadCancelled>().is_some());

        let bounded_err = read_and_hash_file_bounded(
            &fsio,
            &path,
            256 * 1024,
            Some(payload.len() as u64),
            Some(&cancelled),
        )
        .unwrap_err();
        assert!(bounded_err.downcast_ref::<FileReadCancelled>().is_some());

        let mut work_ran = false;
        let captured = run_with_captured_content_bytes(
            &fsio,
            &path,
            Some(&expected),
            Some(&cancelled),
            |_| {
                work_ran = true;
                Ok(1usize)
            },
        )?;
        assert_eq!(captured, None);
        assert!(!work_ran);

        Ok(())
    }

    #[test]
    fn shared_byte_budget_enforces_limit_and_releases_on_drop() {
        static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
        let first = ByteBudgetGuard::try_reserve_from(&TEST_COUNTER, 1024, 700);
        assert!(first.is_some());
        assert!(ByteBudgetGuard::try_reserve_from(&TEST_COUNTER, 1024, 400).is_none());
        let second = ByteBudgetGuard::try_reserve_from(&TEST_COUNTER, 1024, 324);
        assert!(second.is_some());
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 1024);
        drop(first);
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 324);
        assert!(ByteBudgetGuard::try_reserve_from(&TEST_COUNTER, 1024, 700).is_some());
        drop(second);
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 0);
    }

    #[test]
    fn shared_byte_budget_stays_reserved_during_work_callback_and_releases_after() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let path = temp_dir.path().join("budget_lifetime.bin");
        let payload = vec![7u8; 64 * 1024];
        std::fs::write(&path, &payload)?;
        let fsio = FsIo::new();
        let expected_len = payload.len() as u64;

        let mut observed_during = 0u64;
        let result = run_with_captured_content_bytes(&fsio, &path, None, None, |bytes| {
            let received = bytes.expect("expected captured bytes");
            assert_eq!(received.len() as u64, expected_len);
            observed_during = SHARED_SINGLE_READ_BYTES_USED.load(Ordering::Acquire);
            Ok(received.len())
        })?;

        assert_eq!(result.map(|(_, len)| len), Some(payload.len()));
        assert!(
            observed_during >= expected_len,
            "expected shared byte budget >= {expected_len} during work callback, got {observed_during}"
        );
        assert_eq!(
            SHARED_SINGLE_READ_BYTES_USED.load(Ordering::Acquire),
            0,
            "shared byte budget must return to 0 after work callback completes"
        );
        Ok(())
    }

    #[test]
    fn byte_budget_guard_reconcile_is_bounded_and_releases_cleanly() {
        static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
        // Reserve 400 out of 1000.
        let mut guard = ByteBudgetGuard::try_reserve_from(&TEST_COUNTER, 1000, 400)
            .expect("initial reserve succeeds");
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 400);

        // Shrinking releases excess immediately.
        assert!(guard.reconcile(300));
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 300);

        // Growing within limit reserves delta atomically.
        assert!(guard.reconcile(600));
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 600);

        // Another holder occupies 300 bytes -> 900/1000 used.
        let other = ByteBudgetGuard::try_reserve_from(&TEST_COUNTER, 1000, 300)
            .expect("other reserve succeeds");
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 900);

        // Growing from 600 to 800 needs +200 (would be 1100 > 1000) -> rejected without overshoot.
        assert!(!guard.reconcile(800));
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 900);

        // Dropping releases the original 600-byte reservation cleanly without leaking.
        drop(guard);
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 300);
        drop(other);
        assert_eq!(TEST_COUNTER.load(Ordering::Acquire), 0);
    }
}
