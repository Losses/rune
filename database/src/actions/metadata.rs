use crate::actions::{
    file::{
        MANAGED_AUDIO_DIRECTORY, get_file_ids_by_descriptions, is_managed_directory, remove_track,
        remove_track_without_reconcile,
    },
    logging::{LogLevel, insert_log},
    utils::begin_immediate,
};
use crate::connection::RUNE_INDEX_DIRECTORY;
use crate::entities::music_metadata::{
    audio as catalog_audio, credits as catalog_credits, values as catalog_values,
};
use crate::entities::{
    media_analysis, media_analysis_failures, media_analysis_semantic_tone, media_files,
    portable_albums, portable_artists, source_tags, sync_download_jobs, sync_download_jobs::Column,
};
use crate::error::ExpectedError;
use crate::sync::model as sync_model;
use sea_orm::sqlx::Error;
use sea_orm::{ExprTrait, sea_query::Query};
use std::collections::HashSet;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use log::{debug, error, info, warn};
use once_cell::sync::Lazy;
use regex::Regex;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use sea_orm::{
    ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QuerySelect, TransactionTrait, entity::prelude::*,
};
use tokio_util::sync::CancellationToken;

use ::fsio::{
    FsIo, FsNode, StorageLocation, is_document_provider_error, is_document_scan_interrupted,
};
use ::metadata::{
    describe::{FileDescription, describe_file},
    reader::get_metadata,
    resolve::read_local,
    scanner::AudioScanner,
};

use super::resolved_metadata;
use blake3::Hasher;
use futures::stream::{self, StreamExt};
use metadata::resolve::LocalMetadata;
use sea_orm::Condition;
use sea_orm::DbErr;
use sea_orm::RuntimeErr;
use std::collections;
use tokio::task;

/// Number of file descriptions committed per write transaction during a scan.
/// Exposed so regression tests can stage a full committed batch before a failure.
pub const WRITE_BATCH_SIZE: usize = 256;

/// Cumulative raw tag byte budget per write transaction, paired with
/// `WRITE_BATCH_SIZE` so huge-tag libraries split early and keep peak RAM bounded
/// while normal libraries still commit full `WRITE_BATCH_SIZE` batches.
#[cfg(any(target_os = "ios", target_os = "android"))]
const WRITE_BATCH_MAX_TAG_BYTES: usize = 2 * 1024 * 1024;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
const WRITE_BATCH_MAX_TAG_BYTES: usize = 4 * 1024 * 1024;

fn estimated_tag_bytes(metadata: &Option<(FileMetadata, LocalMetadata)>) -> usize {
    metadata.as_ref().map_or(0, |(file_meta, _)| {
        file_meta
            .metadata
            .iter()
            .map(|(k, v)| k.len() + v.len())
            .sum()
    })
}

fn scan_worker_concurrency(fsio: &FsIo) -> usize {
    fsio.io_profile().scan_worker_concurrency
}

fn scan_read_batch_size(fsio: &FsIo) -> usize {
    fsio.io_profile().scan_read_batch_size
}

#[derive(Debug, Clone)]
pub struct FileMetadata {
    pub path: PathBuf,
    pub metadata: Vec<(String, String)>,
}

pub fn read_metadata(fsio: &FsIo, fs_node: &FsNode) -> Result<FileMetadata> {
    match get_metadata(fsio, fs_node, None)
        .with_context(|| format!("Unable to read metadata: {:#?}", fs_node.path))
    {
        Ok(metadata) => Ok(FileMetadata {
            path: fs_node.path.clone(),
            metadata,
        }),
        Err(e) => Err(e),
    }
}

/// Batch query to check which files have been modified since last database entry
/// Returns a map of (directory, file_name) -> change token for files that exist in database
pub async fn get_existing_files_modified(
    main_db: &DatabaseConnection,
    file_keys: Vec<(String, String)>, // (directory, file_name)
    require_content_digest: bool,
) -> Result<collections::HashMap<(String, String), Option<String>>> {
    if file_keys.is_empty() {
        return Ok(HashMap::new());
    }

    let requested: HashSet<(String, String)> = file_keys.into_iter().collect();
    let unique_dirs: Vec<String> = requested
        .iter()
        .map(|(dir, _)| dir.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    // Split into chunks to avoid SQL query size limits
    let chunk_size = 500;
    let mut result = HashMap::with_capacity(requested.len());

    for dir_chunk in unique_dirs.chunks(chunk_size) {
        let mut query = media_files::Entity::find()
            .select_only()
            .columns([
                media_files::Column::Directory,
                media_files::Column::FileName,
                media_files::Column::ChangeToken,
            ])
            .filter(media_files::Column::LocalAvailable.eq(true))
            .filter(media_files::Column::Directory.is_in(dir_chunk.iter().cloned()))
            .filter(Expr::exists(
                Query::select()
                    .column(catalog_audio::Column::FileId)
                    .from(catalog_audio::Entity)
                    .and_where(
                        Expr::col(catalog_audio::Column::FileId.as_column_ref())
                            .eq(Expr::col(media_files::Column::Id.as_column_ref())),
                    )
                    .to_owned(),
            ));
        if require_content_digest {
            query = query
                .filter(media_files::Column::ContentHash.is_not_null())
                .filter(media_files::Column::ContentSize.is_not_null());
        }
        let existing_files = query
            .into_tuple::<(String, String, Option<String>)>()
            .all(main_db)
            .await
            .with_context(|| "Failed to query existing files")?;

        for (directory, file_name, change_token) in existing_files {
            let key = (directory, file_name);
            if requested.contains(&key) {
                result.insert(key, change_token);
            }
        }
    }

    Ok(result)
}

/// Filter out files whose change token has not changed.
/// Returns (files_to_process, skipped_count)
pub fn filter_modified_files(
    descriptions: Vec<Option<FileDescription>>,
    existing_change_tokens: &collections::HashMap<(String, String), Option<String>>,
) -> (Vec<Option<FileDescription>>, usize) {
    let mut filtered = Vec::new();
    let mut skipped_count = 0;

    for description in descriptions {
        match description {
            Some(desc) => {
                let key = (desc.directory.clone(), desc.file_name.clone());

                if let Some(stored_change_token) = existing_change_tokens.get(&key) {
                    // File exists in database, check if it's been modified
                    if change_token_is_current(
                        stored_change_token.as_deref(),
                        desc.change_token.as_deref(),
                    ) {
                        // File hasn't been modified, skip it
                        skipped_count += 1;
                        continue;
                    }
                }

                // Either file doesn't exist in database or has been modified
                filtered.push(Some(desc));
            }
            None => filtered.push(None),
        }
    }

    (filtered, skipped_count)
}

fn change_token_is_current(stored: Option<&str>, scanned: Option<&str>) -> bool {
    stored
        .zip(scanned)
        .is_some_and(|(stored, scanned)| stored == scanned)
}

// SQLite constraint failures and explicit row validation reject one record. Connection,
// query, and I/O failures are fatal even if they occur inside a savepoint.
pub(crate) fn is_fatal_scan_error(error: &anyhow::Error) -> bool {
    use std::ops::Deref;
    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<sea_orm::DbErr>())
        .any(|db| match db {
            DbErr::Custom(_) => false,
            DbErr::Exec(RuntimeErr::SqlxError(error))
            | DbErr::Query(RuntimeErr::SqlxError(error)) => match error.deref() {
                Error::Database(error) => !error
                    .code()
                    .and_then(|code| code.parse::<i32>().ok())
                    .is_some_and(|code| code & 0xff == 19),
                _ => true,
            },
            _ => true,
        })
}

pub async fn sync_file_descriptions(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    node_id: &str,
    descriptions: &mut [Option<FileDescription>],
    force: bool,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<()> {
    let mut work = descriptions.to_vec();
    let mut scan = ScanPass {
        force,
        ..Default::default()
    };
    let outcome =
        sync_file_descriptions_inner(fsio, main_db, node_id, &mut work, &mut scan, store).await?;
    resolved_metadata::reconcile_releases(main_db, store, None).await?;
    for (original, result) in descriptions.iter_mut().zip(work) {
        if result.is_some() {
            *original = result;
        }
    }
    if outcome.failed > 0 {
        anyhow::bail!("Failed to save metadata for {} files", outcome.failed);
    }
    Ok(())
}

#[derive(Default)]
struct ScanOutcome {
    saved: usize,
    failed: usize,
}

#[derive(Default)]
struct ScanPass<'a> {
    options: Option<&'a ScanOptions>,
    force: bool,
    incomplete_walk: bool,
    unreadable: HashSet<PathBuf>,
    resource_cache: Arc<metadata::resolve::DirectoryResourceCache>,
}

impl ScanPass<'_> {
    // A file that could not be read must not be removed or mistaken for a move.
    fn note_read_failure(&mut self, path: &Path, error: &anyhow::Error) {
        if is_document_provider_error(error) {
            self.unreadable.insert(path.to_path_buf());
        }
    }

    fn known_missing(&self, fsio: &FsIo, path: &Path) -> Result<bool> {
        if self.incomplete_walk || self.unreadable.contains(path) {
            return Ok(false);
        }
        known_missing(fsio, path)
    }
}

async fn reserved_download_paths<C: ConnectionTrait>(
    db: &C,
    batch_dirs: &[String],
) -> Result<HashSet<(String, String)>> {
    use sea_orm::QuerySelect;
    if batch_dirs.is_empty() {
        return Ok(HashSet::new());
    }
    let mut reserved = HashSet::new();
    for chunk in batch_dirs.chunks(500) {
        let rows = sync_download_jobs::Entity::find()
            .select_only()
            .column(Column::Directory)
            .column(Column::FileName)
            .filter(Column::Directory.is_in(chunk.iter().cloned()))
            .into_tuple::<(String, String)>()
            .all(db)
            .await?;
        reserved.extend(rows);
    }
    Ok(reserved)
}

async fn attach_embedded_cover(
    tx: &sea_orm::DatabaseTransaction,
    cover_inspection: (Option<(::metadata::cover_art::CoverArt, String)>, bool),
    attached_artworks: &mut HashSet<Uuid>,
    authors: &mut Vec<sync_model::PendingAuthor>,
) -> Result<(Option<String>, Option<String>)> {
    let (embedded_cover, checked) = cover_inspection;
    let Some((art, digest)) = embedded_cover else {
        let checked_at = checked.then(|| chrono::Utc::now().to_rfc3339());
        return Ok((None, checked_at));
    };
    let id = migration::catalog_identity::artwork(&digest);
    let size = art.data.len() as u64;
    if !attached_artworks.contains(&id) {
        super::cover_art::attach_body(tx, id, &digest, size, art.data, Some(art.primary_color))
            .await?;
        attached_artworks.insert(id);
        authors.push(sync_model::PendingAuthor::Source(sync_model::ObjectKey {
            collection: sync_model::Collection::Artworks,
            id,
        }));
    }
    Ok((Some(id.to_string()), Some(chrono::Utc::now().to_rfc3339())))
}

async fn reconcile_recordings_if_needed(
    main_db: &DatabaseConnection,
    any_committed: bool,
) -> Result<()> {
    if !any_committed {
        return Ok(());
    }
    let txn = begin_immediate(main_db).await?;
    resolved_metadata::reconcile_recordings(&txn).await?;
    txn.commit().await?;
    Ok(())
}

async fn sync_file_descriptions_inner(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    _node_id: &str,
    descriptions: &mut [Option<FileDescription>],
    pass: &mut ScanPass<'_>,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<ScanOutcome> {
    let force = pass.force;
    let scan = pass.options;
    let profile = fsio.io_profile();
    let concurrency = profile.scan_worker_concurrency;
    // Read file contents before taking the write lock. Savepoints isolate bad files.
    let mut outcome = ScanOutcome::default();
    let mut rejected = HashSet::new();
    let resource_cache = Arc::clone(&pass.resource_cache);
    let external_cover_cache = Arc::clone(resource_cache.cover_cache());
    use sea_orm::QuerySelect;
    for batch in descriptions.chunks_mut(WRITE_BATCH_SIZE) {
        let batch_dirs: Vec<String> = batch
            .iter()
            .filter_map(|slot| slot.as_ref().map(|d| d.directory.clone()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let reserved_before = reserved_download_paths(main_db, &batch_dirs).await?;
        let mut existing_by_path: HashMap<(String, String), media_files::Model> = HashMap::new();
        for chunk in batch_dirs.chunks(500) {
            let rows = media_files::Entity::find()
                .filter(media_files::Column::Directory.is_in(chunk.iter().cloned()))
                .all(main_db)
                .await?;
            for row in rows {
                existing_by_path.insert((row.directory.clone(), row.file_name.clone()), row);
            }
        }
        let existing_ids: Vec<i32> = existing_by_path.values().map(|file| file.id).collect();
        let resolved_ids = resolved_metadata::batch_contains(main_db, &existing_ids).await?;
        let mut to_prepare = Vec::new();
        for (idx, slot) in batch.iter_mut().enumerate() {
            let Some(description) = slot.as_mut() else {
                continue;
            };
            // Managed copies are verified by file actions and attached after download.
            // Unreferenced old versions must never become newly authored files.
            if Path::new(&description.directory).starts_with(MANAGED_AUDIO_DIRECTORY) {
                if let Err(error) =
                    super::file::index_cached_download(main_db, store, fsio, description).await
                {
                    if is_document_scan_interrupted(&error) {
                        return Err(error);
                    }
                    pass.note_read_failure(&description.raw_node.path, &error);
                    warn!(
                        "Cannot index cached download {}: {error:#}",
                        description.file_name
                    );
                }
                rejected.insert((description.directory.clone(), description.file_name.clone()));
                continue;
            }
            // The download queue reserves destinations until attachment completes.
            if reserved_before
                .contains(&(description.directory.clone(), description.file_name.clone()))
            {
                rejected.insert((description.directory.clone(), description.file_name.clone()));
                continue;
            }
            let existing = existing_by_path
                .remove(&(description.directory.clone(), description.file_name.clone()));
            let resolved = existing
                .as_ref()
                .is_some_and(|file| resolved_ids.contains(&file.id));
            if !force
                && resolved
                && existing.as_ref().is_some_and(|file| {
                    let has_required_digest = !profile.eager_content_hash
                        || (file.content_hash.is_some() && file.content_size.is_some());
                    file.local_available
                        && has_required_digest
                        && change_token_is_current(
                            file.change_token.as_deref(),
                            description.change_token.as_deref(),
                        )
                })
            {
                // Keep the accepted description so a single-file scan can revisit its CUE.
                continue;
            }

            to_prepare.push((idx, description.clone(), existing, resolved));
        }

        let prepared_items = stream::iter(to_prepare)
            .map(|(idx, mut prepared, existing, resolved)| {
                let fs = fsio.clone();
                let fs_disc = fsio.clone();
                let resource_cache = Arc::clone(&resource_cache);
                let external_cover_cache = Arc::clone(&external_cover_cache);
                let old_hash = existing.as_ref().and_then(|file| file.content_hash.clone());
                let eager_content_hash = profile.eager_content_hash;
                async move {
                    let result = task::spawn_blocking(move || -> Result<_> {
                        let (digest, size) = if eager_content_hash {
                            let mut hasher = Hasher::new();
                            let size = prepared.compute_crc_streaming(&fs, |chunk| {
                                hasher.update(chunk);
                            })?;
                            let size =
                                i64::try_from(size).context("File size exceeds supported range")?;
                            (Some(hasher.finalize().to_hex().to_string()), Some(size))
                        } else {
                            (None, None)
                        };
                        let (metadata, embedded_cover) = if !force
                            && resolved
                            && digest.is_some()
                            && old_hash == digest
                        {
                            (None, (None, false))
                        } else {
                            let root = prepared
                                .lib_path
                                .as_deref()
                                .unwrap_or_else(|| Path::new(""));
                            let mut resolved = read_local(&fs, &prepared.raw_node, root)?;
                            let embedded_cover =
                                resolved.embedded_picture.take().and_then(|bytes| {
                                    match ::metadata::cover_art::cover_from_bytes(bytes) {
                                        Ok(art) => {
                                            let digest =
                                                blake3::hash(&art.data).to_hex().to_string();
                                            Some((art, digest))
                                        }
                                        Err(error) => {
                                            warn!(
                                                "Cannot decode embedded artwork for {}: {error:#}",
                                                prepared.file_name
                                            );
                                            None
                                        }
                                    }
                                });
                            let cover_inspection = if embedded_cover.is_some() {
                                (embedded_cover, true)
                            } else if !eager_content_hash
                                && let Some(lib_root) = prepared.lib_path.as_deref()
                            {
                                match ::metadata::cover_art::fallback_to_external_cover_with_cache(
                                    &fs,
                                    &prepared.raw_node.path,
                                    lib_root,
                                    &external_cover_cache,
                                ) {
                                    Ok(Some(art)) => {
                                        let digest = blake3::hash(&art.data).to_hex().to_string();
                                        (Some((art, digest)), true)
                                    }
                                    Ok(None) => (None, true),
                                    Err(error) => {
                                        warn!(
                                            "Cannot inspect external artwork for {}: {error:#}",
                                            prepared.file_name
                                        );
                                        (None, false)
                                    }
                                }
                            } else {
                                (None, false)
                            };
                            let mut metadata =
                                metadata::reader::legacy_tags(&resolved.diagnostics.raw_tags, None);
                            if let Some(title) = filename_title(&resolved) {
                                insert_filename_title(&mut metadata, title);
                            }
                            prepared.set_codec_information(
                                resolved
                                    .audio
                                    .sample_rate
                                    .context("Audio stream has no sample rate")?,
                                resolved.audio.base.duration_ms.unwrap_or_default() as f64 / 1000.0,
                            );
                            (
                                Some((
                                    FileMetadata {
                                        path: prepared.raw_node.path.clone(),
                                        metadata,
                                    },
                                    resolved,
                                )),
                                cover_inspection,
                            )
                        };
                        Ok((prepared, metadata, embedded_cover, digest, size))
                    })
                    .await
                    .context("Metadata worker failed");
                    let result = match result {
                        Ok(Ok((prepared, mut metadata, embedded_cover, digest, size))) => {
                            if let Some((_, resolved)) = &mut metadata {
                                resolved
                                    .discover_resources_with_cache(&fs_disc, &resource_cache)
                                    .await;
                            }
                            Ok(Ok((prepared, metadata, embedded_cover, digest, size)))
                        }
                        other => other,
                    };
                    (idx, existing, result)
                }
            })
            .buffered(concurrency)
            .collect::<Vec<_>>()
            .await;

        let mut unpacked = Vec::with_capacity(prepared_items.len());
        let mut new_digests = HashSet::new();
        for (idx, existing, joined) in prepared_items {
            let description = batch[idx]
                .as_mut()
                .expect("prepared index points to Some description");
            let prepared = joined?;
            let (prepared, metadata, embedded_cover, digest, size) = match prepared {
                Ok(value) => value,
                Err(e) if is_document_scan_interrupted(&e) => return Err(e),
                Err(e) => {
                    pass.note_read_failure(&description.raw_node.path, &e);
                    error!("Failed to prepare {}: {e:#}", description.file_name);
                    outcome.failed += 1;
                    rejected.insert((description.directory.clone(), description.file_name.clone()));
                    continue;
                }
            };
            if existing.is_none()
                && prepared.lib_path.is_some()
                && let Some(digest_value) = &digest
            {
                new_digests.insert(digest_value.clone());
            }
            unpacked.push((
                idx,
                existing,
                prepared,
                metadata,
                embedded_cover,
                digest,
                size,
            ));
        }
        let mut moved_hashes: HashSet<String> = HashSet::new();
        if !new_digests.is_empty() {
            let digest_vec: Vec<String> = new_digests.into_iter().collect();
            for chunk in digest_vec.chunks(64) {
                let rows = media_files::Entity::find()
                    .select_only()
                    .column(media_files::Column::ContentHash)
                    .filter(media_files::Column::ContentHash.is_in(chunk.iter().cloned()))
                    .into_tuple::<Option<String>>()
                    .all(main_db)
                    .await?;
                moved_hashes.extend(rows.into_iter().flatten());
            }
        }

        let mut ready_indices = Vec::new();
        for (idx, mut existing, prepared, metadata, embedded_cover, digest, size) in unpacked {
            let description = batch[idx]
                .as_mut()
                .expect("prepared index points to Some description");
            if existing.as_ref().is_some_and(|file| {
                !file.local_available
                    && digest.as_deref().is_some_and(|digest_value| {
                        file.content_hash
                            .as_deref()
                            .is_some_and(|expected| expected != digest_value)
                    })
            }) {
                error!(
                    "Local content does not match the catalog reference: {}",
                    description.file_name
                );
                outcome.failed += 1;
                rejected.insert((description.directory.clone(), description.file_name.clone()));
                continue;
            }
            let mut moved_from = None;
            let release_track = metadata.as_ref().and_then(|(_, resolved)| {
                resolved_metadata::external_uuid(&resolved.audio.base, "musicbrainz:release-track")
            });
            let has_moved_hash = digest
                .as_deref()
                .is_some_and(|digest_value| moved_hashes.contains(digest_value));
            if existing.is_none()
                && (has_moved_hash || release_track.is_some())
                && let Some((moved, previous_album)) = find_moved_file(
                    pass,
                    fsio,
                    main_db,
                    &prepared,
                    digest.as_deref(),
                    size,
                    release_track,
                )
                .await?
            {
                existing = Some(moved);
                moved_from = previous_album;
            }
            *description = prepared;

            ready_indices.push((
                idx,
                existing,
                metadata,
                embedded_cover,
                digest,
                size,
                moved_from,
            ));
        }
        if ready_indices.is_empty() {
            continue;
        }
        // Split by raw tag byte budget so huge-tag tracks cannot spike peak RAM.
        let mut sub_batches: Vec<Vec<_>> = Vec::new();
        let mut current_sub = Vec::new();
        let mut current_bytes = 0usize;
        for item in ready_indices {
            let item_bytes = estimated_tag_bytes(&item.2);
            if !current_sub.is_empty() && current_bytes + item_bytes > WRITE_BATCH_MAX_TAG_BYTES {
                sub_batches.push(current_sub);
                current_sub = Vec::new();
                current_bytes = 0;
            }
            current_bytes += item_bytes;
            current_sub.push(item);
        }
        if !current_sub.is_empty() {
            sub_batches.push(current_sub);
        }
        let sub_count = sub_batches.len();
        let mut any_sub_batch_committed = false;
        for (sub_idx, ready_indices) in sub_batches.into_iter().enumerate() {
            let is_last_sub = sub_idx + 1 == sub_count;
            let batch_txn = main_db.begin().await?;
            store.lock(&batch_txn).await?;
            let reserved_in_txn = reserved_download_paths(&batch_txn, &batch_dirs).await?;
            let mut current_by_path: HashMap<(String, String), media_files::Model> = HashMap::new();
            for chunk in batch_dirs.chunks(500) {
                let rows = media_files::Entity::find()
                    .filter(media_files::Column::Directory.is_in(chunk.iter().cloned()))
                    .all(&batch_txn)
                    .await?;
                for row in rows {
                    current_by_path.insert((row.directory.clone(), row.file_name.clone()), row);
                }
            }
            let mut authored_parents = collections::BTreeSet::new();
            let mut parent_cache = resolved_metadata::portable::ParentCache::new();
            let mut store_cache = resolved_metadata::StoreBatchCache::default();
            let mut attached_artworks: HashSet<Uuid> = HashSet::new();
            let mut batch_authors = Vec::new();
            let all_fresh_batch = scan.is_some()
                && ready_indices.len() >= 2
                && ready_indices
                    .iter()
                    .all(|(idx, existing, metadata, _, _, _, _)| {
                        if existing.is_some() || metadata.is_none() {
                            return false;
                        }
                        let description = batch[*idx]
                            .as_ref()
                            .expect("ready index points to Some description");
                        let path_key =
                            (description.directory.clone(), description.file_name.clone());
                        !reserved_in_txn.contains(&path_key)
                            && !current_by_path.contains_key(&path_key)
                    });
            let mut handled_by_fresh_batch = false;
            if all_fresh_batch && let Some(options) = scan {
                let fresh_sp = batch_txn.begin().await?;
                let mut fresh_authored_parents = authored_parents.clone();
                let mut fresh_parent_cache = parent_cache.clone();
                let mut fresh_store_cache = store_cache.clone();
                let mut fresh_attached_artworks = attached_artworks.clone();
                let mut fresh_cover_authors = Vec::new();
                let mut fresh_authors = Vec::new();
                let fresh_result: Result<usize> = async {
                    let mut active_files = Vec::with_capacity(ready_indices.len());
                    let mut pending_models = Vec::with_capacity(ready_indices.len());
                    let mut source_uuids = Vec::with_capacity(ready_indices.len());
                    for (idx, _, _, embedded_cover, digest, size, _) in &ready_indices {
                        let description = batch[*idx]
                            .as_mut()
                            .expect("ready index points to Some description");
                        let (sample_rate, duration_in_seconds) =
                            description.get_codec_information(fsio)?;
                        let new_hash = if profile.eager_content_hash {
                            description
                                .get_crc(fsio)
                                .with_context(|| {
                                    format!("Failed to get CRC: {}", description.file_name)
                                })?
                                .clone()
                        } else {
                            String::new()
                        };
                        let sample_rate: i32 = sample_rate.try_into()?;
                        let duration = Decimal::from_f64(duration_in_seconds)
                            .expect("Unable to convert track duration");
                        let source_uuid = Uuid::new_v4().to_string();
                        source_uuids.push(source_uuid.clone());
                        let (cover_art_uuid, cover_art_checked_at) = attach_embedded_cover(
                            &fresh_sp,
                            embedded_cover.clone(),
                            &mut fresh_attached_artworks,
                            &mut fresh_cover_authors,
                        )
                        .await?;
                        active_files.push(media_files::ActiveModel {
                            file_name: ActiveValue::Set(description.file_name.to_string()),
                            directory: ActiveValue::Set(description.directory.clone()),
                            extension: ActiveValue::Set(description.extension.clone()),
                            file_hash: ActiveValue::Set(new_hash.clone()),
                            sample_rate: ActiveValue::Set(sample_rate),
                            duration: ActiveValue::Set(duration),
                            last_modified: ActiveValue::Set(description.last_modified.clone()),
                            change_token: ActiveValue::Set(description.change_token.clone()),
                            cover_art_uuid: ActiveValue::Set(cover_art_uuid.clone()),
                            cover_art_checked_at: ActiveValue::Set(cover_art_checked_at.clone()),
                            source_uuid: ActiveValue::Set(source_uuid.clone()),
                            local_available: ActiveValue::Set(true),
                            content_hash: ActiveValue::Set(digest.clone()),
                            content_size: ActiveValue::Set(*size),
                            ..Default::default()
                        });
                        pending_models.push(media_files::Model {
                            id: 0,
                            file_name: description.file_name.to_string(),
                            directory: description.directory.clone(),
                            extension: description.extension.clone(),
                            file_hash: new_hash,
                            last_modified: description.last_modified.clone(),
                            change_token: description.change_token.clone(),
                            cover_art_uuid,
                            cover_art_checked_at,
                            sample_rate,
                            duration,
                            source_uuid,
                            local_available: true,
                            content_hash: digest.clone(),
                            content_size: *size,
                        });
                    }
                    for chunk in active_files.chunks(64) {
                        media_files::Entity::insert_many(chunk.iter().cloned())
                            .exec_without_returning(&fresh_sp)
                            .await?;
                    }
                    let mut id_by_uuid: HashMap<String, i32> =
                        HashMap::with_capacity(source_uuids.len());
                    for chunk in source_uuids.chunks(64) {
                        let rows = media_files::Entity::find()
                            .select_only()
                            .columns([media_files::Column::Id, media_files::Column::SourceUuid])
                            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().cloned()))
                            .into_tuple::<(i32, String)>()
                            .all(&fresh_sp)
                            .await?;
                        for (id, uuid) in rows {
                            id_by_uuid.insert(uuid, id);
                        }
                    }
                    let mut all_tag_models = Vec::new();
                    for (model, (_, _, metadata, _, _, _, _)) in
                        pending_models.iter_mut().zip(ready_indices.iter())
                    {
                        let file_id = *id_by_uuid
                            .get(&model.source_uuid)
                            .context("inserted batch file disappeared")?;
                        model.id = file_id;
                        let (file_meta, _) =
                            metadata.as_ref().expect("fresh batch requires metadata");
                        collect_fresh_tag_models(
                            file_id,
                            &file_meta.metadata,
                            &mut all_tag_models,
                        )?;
                    }
                    for chunk in all_tag_models.chunks(64) {
                        source_tags::Entity::insert_many(chunk.iter().cloned())
                            .exec_without_returning(&fresh_sp)
                            .await?;
                    }
                    let fresh_pairs: Vec<(&media_files::Model, &LocalMetadata)> = pending_models
                        .iter()
                        .zip(ready_indices.iter())
                        .map(|(model, (_, _, metadata, _, _, _, _))| {
                            let (_, resolved) =
                                metadata.as_ref().expect("fresh batch requires metadata");
                            (model, resolved)
                        })
                        .collect();
                    resolved_metadata::store_fresh_batch(
                        &fresh_sp,
                        &fresh_pairs,
                        &mut fresh_store_cache,
                    )
                    .await?;
                    resolved_metadata::portable::publish_fresh_batch(
                        &fresh_sp,
                        &fresh_pairs,
                        options.cancel_token.as_ref(),
                        &mut fresh_authored_parents,
                        &mut fresh_parent_cache,
                        &mut fresh_authors,
                    )
                    .await?;
                    Ok(pending_models.len())
                }
                .await;
                match fresh_result {
                    Ok(saved) => {
                        fresh_sp.commit().await?;
                        authored_parents = fresh_authored_parents;
                        parent_cache = fresh_parent_cache;
                        store_cache = fresh_store_cache;
                        attached_artworks = fresh_attached_artworks;
                        batch_authors.extend(fresh_cover_authors);
                        batch_authors.extend(fresh_authors);
                        outcome.saved += saved;
                        handled_by_fresh_batch = true;
                    }
                    Err(e) => {
                        fresh_sp.rollback().await.with_context(|| {
                            format!("Failed to roll back fresh metadata batch after {e:#}")
                        })?;
                        if options
                            .cancel_token
                            .as_ref()
                            .is_some_and(CancellationToken::is_cancelled)
                        {
                            batch_txn
                                .rollback()
                                .await
                                .context("Failed to roll back cancelled metadata batch")?;
                            reconcile_recordings_if_needed(main_db, any_sub_batch_committed)
                                .await?;
                            return Ok(outcome);
                        }
                        if is_fatal_scan_error(&e) || is_document_scan_interrupted(&e) {
                            batch_txn.rollback().await.with_context(|| {
                                format!("Failed to roll back metadata batch after {e:#}")
                            })?;
                            return Err(e);
                        }
                        // Fall back to per-file savepoints so one failing file does not
                        // roll back its healthy neighbors in the same batch.
                    }
                }
            }
            if handled_by_fresh_batch {
                // Release parsed LocalMetadata before sync authoring allocates its buffers.
                drop(ready_indices);
            } else {
                for (idx, existing, metadata, embedded_cover, digest, size, moved_from) in
                    ready_indices
                {
                    let description = batch[idx]
                        .as_mut()
                        .expect("ready index points to Some description");
                    if reserved_in_txn
                        .contains(&(description.directory.clone(), description.file_name.clone()))
                    {
                        rejected
                            .insert((description.directory.clone(), description.file_name.clone()));
                        continue;
                    }
                    let mut current = current_by_path
                        .remove(&(description.directory.clone(), description.file_name.clone()));
                    if current.is_none()
                        && let Some(old) = &existing
                        && (old.directory != description.directory
                            || old.file_name != description.file_name)
                    {
                        // A detached remote row has no former location to check.
                        let detached = !old.local_available
                            && old.directory.is_empty()
                            && old.file_name.is_empty();
                        let still_absent = match description.lib_path.as_deref() {
                            Some(root) => pass.known_missing(
                                fsio,
                                &root.join(&old.directory).join(&old.file_name),
                            )?,
                            None => false,
                        };
                        if detached || still_absent {
                            current = media_files::Entity::find_by_id(old.id)
                                .one(&batch_txn)
                                .await?;
                        }
                    }
                    if current != existing {
                        error!(
                            "File changed during metadata scan: {}",
                            description.file_name
                        );
                        outcome.failed += 1;
                        rejected
                            .insert((description.directory.clone(), description.file_name.clone()));
                        continue;
                    }
                    let txn = batch_txn.begin().await?;
                    let is_new_file = existing.is_none();
                    let mut newly_authored_parents = Vec::new();
                    let mut new_parent_cache = Vec::new();
                    let mut file_store_cache = store_cache.clone();
                    let mut file_attached_artworks = attached_artworks.clone();
                    let mut file_cover_authors = Vec::new();
                    let mut file_authors = Vec::new();
                    let result: Result<()> = async {
                        let content_changed = existing.as_ref().is_some_and(|file| {
                            if profile.eager_content_hash {
                                digest.as_deref().is_some_and(|digest_value| {
                                    file.content_hash
                                        .as_deref()
                                        .is_some_and(|old_hash| old_hash != digest_value)
                                }) || size.is_some_and(|size_value| {
                                    file.content_size
                                        .is_some_and(|old_size| old_size != size_value)
                                })
                            } else {
                                let token_changed = match (
                                    file.change_token.as_deref(),
                                    description.change_token.as_deref(),
                                ) {
                                    (Some(old), Some(new)) => old != new,
                                    _ => false,
                                };
                                token_changed || file.last_modified != description.last_modified
                            }
                        });
                        let file = match (&existing, &metadata) {
                            (Some(file), Some((metadata, _))) => {
                                let (sample_rate, duration_in_seconds) = description
                                    .get_codec_information(fsio)
                                    .with_context(|| "Failed to get codec information")?;
                                let sample_rate: i32 = sample_rate
                                    .try_into()
                                    .with_context(|| "Failed to convert sample rate")?;
                                let (crc, next_content_hash, next_content_size) =
                                    if profile.eager_content_hash {
                                        (
                                            description
                                                .get_crc(fsio)
                                                .with_context(|| "Failed to get CRC")?,
                                            digest,
                                            size,
                                        )
                                    } else if content_changed {
                                        (String::new(), None, None)
                                    } else {
                                        (
                                            file.file_hash.clone(),
                                            file.content_hash.clone(),
                                            file.content_size,
                                        )
                                    };
                                let (cover_art_uuid, cover_art_checked_at) = attach_embedded_cover(
                                    &txn,
                                    embedded_cover,
                                    &mut file_attached_artworks,
                                    &mut file_cover_authors,
                                )
                                .await?;
                                let mut active_model: media_files::ActiveModel =
                                    file.clone().into();
                                active_model.directory =
                                    ActiveValue::Set(description.directory.clone());
                                active_model.file_name =
                                    ActiveValue::Set(description.file_name.clone());
                                active_model.extension =
                                    ActiveValue::Set(description.extension.clone());
                                active_model.last_modified =
                                    ActiveValue::Set(description.last_modified.clone());
                                active_model.change_token =
                                    ActiveValue::Set(description.change_token.clone());
                                active_model.file_hash = ActiveValue::Set(crc);
                                active_model.sample_rate = ActiveValue::Set(sample_rate);
                                active_model.duration = ActiveValue::Set(
                                    Decimal::from_f64(duration_in_seconds)
                                        .expect("Unable to convert track duration"),
                                );
                                active_model.cover_art_uuid = ActiveValue::Set(cover_art_uuid);
                                active_model.cover_art_checked_at =
                                    ActiveValue::Set(cover_art_checked_at);
                                active_model.local_available = ActiveValue::Set(true);
                                active_model.content_hash = ActiveValue::Set(next_content_hash);
                                active_model.content_size = ActiveValue::Set(next_content_size);
                                let updated = active_model
                                    .update(&txn)
                                    .await
                                    .with_context(|| "Failed to update active model")?;
                                replace_metadata_on(&txn, updated.id, &metadata.metadata).await?;
                                updated
                            }
                            (Some(file), None) => {
                                let mut active_model: media_files::ActiveModel =
                                    file.clone().into();
                                active_model.directory =
                                    ActiveValue::Set(description.directory.clone());
                                active_model.file_name =
                                    ActiveValue::Set(description.file_name.clone());
                                active_model.last_modified =
                                    ActiveValue::Set(description.last_modified.clone());
                                active_model.change_token =
                                    ActiveValue::Set(description.change_token.clone());
                                active_model.local_available = ActiveValue::Set(true);
                                if profile.eager_content_hash {
                                    active_model.content_hash = ActiveValue::Set(digest);
                                    active_model.content_size = ActiveValue::Set(size);
                                } else if content_changed {
                                    active_model.file_hash = ActiveValue::Set(String::new());
                                    active_model.content_hash = ActiveValue::Set(None);
                                    active_model.content_size = ActiveValue::Set(None);
                                }
                                active_model
                                    .update(&txn)
                                    .await
                                    .with_context(|| "Failed to update file metadata status")?
                            }
                            (None, Some((metadata, _))) => {
                                let inserted = insert_new_file(
                                    fsio,
                                    &txn,
                                    metadata,
                                    description,
                                    digest,
                                    size,
                                    profile.eager_content_hash,
                                )
                                .await?;
                                let (cover_art_uuid, cover_art_checked_at) = attach_embedded_cover(
                                    &txn,
                                    embedded_cover,
                                    &mut file_attached_artworks,
                                    &mut file_cover_authors,
                                )
                                .await?;
                                if cover_art_uuid.is_some() || cover_art_checked_at.is_some() {
                                    let mut active_model: media_files::ActiveModel =
                                        inserted.into();
                                    active_model.cover_art_uuid = ActiveValue::Set(cover_art_uuid);
                                    active_model.cover_art_checked_at =
                                        ActiveValue::Set(cover_art_checked_at);
                                    active_model.update(&txn).await?
                                } else {
                                    inserted
                                }
                            }
                            (None, None) => unreachable!("New files always have metadata"),
                        };
                        let id = file.id;
                        // When scan options are present, publish_track authors the track row once
                        // after indexing artists/albums/genres; skip the duplicate pre-authoring pass.
                        if scan.is_none() {
                            author_track_row(&txn, store, file.clone()).await?;
                        }
                        if let Some((_, resolved)) = &metadata {
                            resolved_metadata::store_in_batch(
                                &txn,
                                &file,
                                resolved,
                                moved_from.as_deref(),
                                is_new_file,
                                &mut file_store_cache,
                            )
                            .await?;
                        }

                        // Analysis describes the bytes it read, so a changed source
                        // invalidates it (along with semantic tone and prior failure records)
                        // before the next analysis run.
                        if content_changed {
                            media_analysis::Entity::delete_many()
                                .filter(media_analysis::Column::FileId.eq(id))
                                .exec(&txn)
                                .await?;
                            media_analysis_semantic_tone::Entity::delete_many()
                                .filter(media_analysis_semantic_tone::Column::FileId.eq(id))
                                .exec(&txn)
                                .await?;
                            media_analysis_failures::Entity::delete_many()
                                .filter(media_analysis_failures::Column::FileId.eq(id))
                                .exec(&txn)
                                .await?;
                        }

                        if let Some(options) = scan {
                            anyhow::ensure!(
                                resolved_metadata::portable::publish_track_in_batch(
                                    &txn,
                                    id,
                                    Some(&file),
                                    is_new_file,
                                    options.cancel_token.as_ref(),
                                    metadata.as_ref().map(|(_, resolved)| resolved),
                                    &authored_parents,
                                    &mut newly_authored_parents,
                                    &parent_cache,
                                    &mut new_parent_cache,
                                    &mut file_authors,
                                )
                                .await
                                .context("Unable to index file")?,
                                "Missing metadata summary for file {id}"
                            );
                        }
                        Ok(())
                    }
                    .await;
                    match result {
                        Ok(()) => {
                            txn.commit().await?;
                            authored_parents.extend(newly_authored_parents);
                            parent_cache.extend(new_parent_cache);
                            store_cache = file_store_cache;
                            attached_artworks = file_attached_artworks;
                            batch_authors.extend(file_cover_authors);
                            batch_authors.extend(file_authors);
                            outcome.saved += 1;
                        }
                        Err(e) => {
                            txn.rollback().await.with_context(|| {
                                format!("Failed to roll back {} after {e:#}", description.file_name)
                            })?;
                            if scan
                                .and_then(|options| options.cancel_token.as_ref())
                                .is_some_and(|token| token.is_cancelled())
                            {
                                batch_txn
                                    .rollback()
                                    .await
                                    .context("Failed to roll back cancelled metadata batch")?;
                                reconcile_recordings_if_needed(main_db, any_sub_batch_committed)
                                    .await?;
                                return Ok(outcome);
                            }
                            error!("Failed to save {}: {e:#}", description.file_name);
                            if is_fatal_scan_error(&e) || is_document_scan_interrupted(&e) {
                                batch_txn.rollback().await.with_context(|| {
                                    format!("Failed to roll back metadata batch after {e:#}")
                                })?;
                                return Err(e);
                            }
                            pass.note_read_failure(&description.raw_node.path, &e);
                            outcome.failed += 1;
                            rejected.insert((
                                description.directory.clone(),
                                description.file_name.clone(),
                            ));
                        }
                    }
                }
            }
            use crate::sync::model::author_sources_on;
            author_sources_on(&batch_txn, store, &batch_authors).await?;
            if is_last_sub {
                resolved_metadata::reconcile_recordings(&batch_txn).await?;
            }
            batch_txn
                .commit()
                .await
                .context("Failed to commit metadata batch")?;
            any_sub_batch_committed = true;
        }
    }
    for description in descriptions.iter_mut() {
        if description
            .as_ref()
            .is_some_and(|d| rejected.contains(&(d.directory.clone(), d.file_name.clone())))
        {
            *description = None;
        }
    }
    Ok(outcome)
}

async fn find_moved_file(
    pass: &ScanPass<'_>,
    fsio: &FsIo,
    db: &DatabaseConnection,
    description: &FileDescription,
    digest: Option<&str>,
    size: Option<i64>,
    release_track: Option<Uuid>,
) -> Result<Option<(media_files::Model, Option<String>)>> {
    use sea_orm::QuerySelect;

    let Some(root) = description.lib_path.as_deref() else {
        return Ok(None);
    };
    let mut candidates = if let (Some(digest), Some(size)) = (digest, size) {
        media_files::Entity::find()
            .filter(media_files::Column::ContentHash.eq(digest))
            .filter(media_files::Column::ContentSize.eq(size))
            .filter(
                Condition::any()
                    .add(media_files::Column::LocalAvailable.eq(true))
                    .add(
                        Condition::all()
                            .add(media_files::Column::Directory.eq(""))
                            .add(media_files::Column::FileName.eq("")),
                    ),
            )
            .limit(2)
            .all(db)
            .await?
    } else {
        Vec::new()
    };

    // An exact edition-track identifier can follow the file through a tag rewrite.
    if candidates.is_empty()
        && let Some(id) = release_track
    {
        let tagged_files = Query::select()
            .column(catalog_audio::Column::FileId)
            .from(catalog_audio::Entity)
            .and_where(catalog_audio::Column::ReleaseTrackMbid.eq(id.to_string()))
            .to_owned();
        candidates = media_files::Entity::find()
            .filter(Expr::col(media_files::Column::Id.as_column_ref()).in_subquery(tagged_files))
            .filter(media_files::Column::LocalAvailable.eq(true))
            .limit(2)
            .all(db)
            .await?;
    }
    let [old] = candidates.as_slice() else {
        return Ok(None);
    };

    // A unique exact match can attach a local copy to a synced track with no assigned path.
    if !old.local_available && old.directory.is_empty() && old.file_name.is_empty() {
        return Ok(Some((old.clone(), None)));
    }
    // A live original makes the new file a copy. Check the old location outside the transaction.
    if is_managed_directory(&old.directory) || Path::new(&old.directory).is_absolute() {
        return Ok(None);
    }
    let old_path = root.join(&old.directory).join(&old.file_name);
    if pass.incomplete_walk || pass.unreadable.contains(&old_path) {
        return Ok(None);
    }
    let album_dir = resolved_metadata::track_album_directory(db, old.id)
        .await?
        .filter(|path| Path::new(path).starts_with(root));
    let fsio = fsio.clone();
    let (absent, absent_album) = task::spawn_blocking(move || {
        let absent = known_missing(&fsio, &old_path)?;
        let absent_album = match album_dir {
            Some(path) if absent && known_missing(&fsio, Path::new(&path))? => Some(path),
            _ => None,
        };
        Ok::<_, anyhow::Error>((absent, absent_album))
    })
    .await??;
    Ok(absent.then(|| (old.clone(), absent_album)))
}

pub async fn author_track_row(
    txn: &sea_orm::DatabaseTransaction,
    store: &crate::sync::SeaOrmSyncStore,
    file: media_files::Model,
) -> Result<()> {
    use crate::sync::model::{Collection, ObjectKey, author_source_on};
    author_source_on(
        txn,
        store,
        ObjectKey {
            collection: Collection::Tracks,
            id: file.source_uuid.parse()?,
        },
    )
    .await
}

pub async fn author_indexed_track_row(
    txn: &sea_orm::DatabaseTransaction,
    store: &crate::sync::SeaOrmSyncStore,
    file: media_files::Model,
) -> Result<()> {
    author_track_row(txn, store, file).await
}

pub async fn process_files(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    node_id: &str,
    descriptions: &mut [Option<FileDescription>],
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<()> {
    sync_file_descriptions(fsio, main_db, node_id, descriptions, false, store).await
}

async fn insert_new_file(
    fsio: &FsIo,
    main_db: &sea_orm::DatabaseTransaction,
    metadata: &FileMetadata,
    description: &mut FileDescription,
    digest: Option<String>,
    size: Option<i64>,
    eager_content_hash: bool,
) -> Result<media_files::Model> {
    let (sample_rate, duration_in_seconds) = description.get_codec_information(fsio)?;

    let new_hash = if eager_content_hash {
        description
            .get_crc(fsio)
            .with_context(|| format!("Failed to get CRC: {}", description.file_name))?
            .clone()
    } else {
        String::new()
    };

    let sample_rate: i32 = sample_rate.try_into()?;
    let duration =
        Decimal::from_f64(duration_in_seconds).expect("Unable to convert track duration");
    let source_uuid = Uuid::new_v4().to_string();
    let new_file = media_files::ActiveModel {
        file_name: ActiveValue::Set(description.file_name.to_string()),
        directory: ActiveValue::Set(description.directory.clone()),
        extension: ActiveValue::Set(description.extension.clone()),
        file_hash: ActiveValue::Set(new_hash.clone()),
        sample_rate: ActiveValue::Set(sample_rate),
        duration: ActiveValue::Set(duration),
        last_modified: ActiveValue::Set(description.last_modified.clone()),
        change_token: ActiveValue::Set(description.change_token.clone()),
        source_uuid: ActiveValue::Set(source_uuid.clone()),
        local_available: ActiveValue::Set(true),
        content_hash: ActiveValue::Set(digest.clone()),
        content_size: ActiveValue::Set(size),
        ..Default::default()
    };
    let inserted_file = media_files::Entity::insert(new_file).exec(main_db).await?;

    let file_id = inserted_file.last_insert_id;

    // Insert metadata directly for a brand-new row (no previous tags to read or diff).
    insert_fresh_metadata_on(main_db, file_id, &metadata.metadata).await?;

    Ok(media_files::Model {
        id: file_id,
        file_name: description.file_name.to_string(),
        directory: description.directory.clone(),
        extension: description.extension.clone(),
        file_hash: new_hash,
        last_modified: description.last_modified.clone(),
        change_token: description.change_token.clone(),
        cover_art_uuid: None,
        cover_art_checked_at: None,
        sample_rate,
        duration,
        source_uuid,
        local_available: true,
        content_hash: digest,
        content_size: size,
    })
}

/// The title the catalog took from the file name because the file has no title tag.
///
/// Synced devices read a track's title from its tags only, since they never see its file
/// name, so the scan stores this title among the tags for them to show the same title.
fn filename_title(resolved: &LocalMetadata) -> Option<&str> {
    resolved
        .audio
        .base
        .provenance
        .as_ref()?
        .get("title")?
        .iter()
        .any(|source| source.kind == ::metadata::model::MetadataSourceKind::Filename)
        .then_some(resolved.audio.title.as_str())
}

/// Puts the file-name title first, so the 128-tag cap keeps it in the group of kept tags.
///
/// Every existing `track_title` tag is dropped: the resolver found no usable title, so none of
/// them is what the library shows, and synced devices read the last one, which would override
/// the file-name title.
fn insert_filename_title(metadata: &mut Vec<(String, String)>, title: &str) {
    metadata.retain(|(key, _)| key != "track_title");
    metadata.insert(0, ("track_title".to_owned(), title.to_owned()));
}

fn collect_fresh_tag_models(
    file_id: i32,
    tags: &[(String, String)],
    out: &mut Vec<source_tags::ActiveModel>,
) -> Result<()> {
    let mut compatible: Vec<_> = tags
        .iter()
        .filter(|(key, value)| key.len() <= 256 && value.len() <= 16384)
        .collect();
    if compatible.len() > 128 {
        compatible.sort_by_key(|(key, _)| {
            !matches!(
                key.as_str(),
                "track_title"
                    | "album"
                    | "artist"
                    | "album_artist"
                    | "genre"
                    | "track_number"
                    | "disc_number"
            )
        });
        compatible.truncate(128);
    }
    for (position, (key, value)) in compatible.into_iter().enumerate() {
        out.push(source_tags::ActiveModel {
            id: ActiveValue::NotSet,
            file_id: ActiveValue::Set(file_id),
            position: ActiveValue::Set(i32::try_from(position)?),
            meta_key: ActiveValue::Set(key.clone()),
            meta_value: ActiveValue::Set(value.clone()),
            source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
        });
    }
    Ok(())
}

async fn insert_fresh_metadata_on(
    tx: &sea_orm::DatabaseTransaction,
    file_id: i32,
    tags: &[(String, String)],
) -> Result<()> {
    let mut models = Vec::new();
    collect_fresh_tag_models(file_id, tags, &mut models)?;
    for chunk in models.chunks(64) {
        source_tags::Entity::insert_many(chunk.iter().cloned())
            .exec_without_returning(tx)
            .await?;
    }
    Ok(())
}

async fn replace_metadata_on(
    tx: &sea_orm::DatabaseTransaction,
    file_id: i32,
    tags: &[(String, String)],
) -> Result<()> {
    use crate::sync::model::{MetadataMap, MetadataTag};
    use sync_orm::owned_list::{ListBudget, OwnedListPolicy};
    type Tags = OwnedListPolicy<source_tags::Entity, MetadataMap>;
    let owner = [file_id.into()];
    let previous = Tags::read_on(tx, &owner, Tags::read_ceiling()).await?;
    let mut used = HashSet::new();
    let mut compatible: Vec<_> = tags
        .iter()
        .filter(|(key, value)| key.len() <= 256 && value.len() <= 16384)
        .collect();
    if compatible.len() > 128 {
        // The rich catalog keeps additional fields beyond the sync list budget.
        compatible.sort_by_key(|(key, _)| {
            !matches!(
                key.as_str(),
                "track_title"
                    | "album"
                    | "artist"
                    | "album_artist"
                    | "genre"
                    | "track_number"
                    | "disc_number"
            )
        });
        compatible.truncate(128);
    }
    let incoming = compatible
        .into_iter()
        .enumerate()
        .map(|(position, (key, value))| {
            let retained = previous
                .iter()
                .find(|tag| !used.contains(&tag.id) && tag.key == *key && tag.value == *value)
                .or_else(|| {
                    previous
                        .iter()
                        .find(|tag| !used.contains(&tag.id) && tag.key == *key)
                });
            let id = retained.map_or_else(Uuid::new_v4, |tag| tag.id);
            used.insert(id);
            Ok(MetadataTag {
                id,
                position: i32::try_from(position)?,
                key: key.clone(),
                value: value.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Tags::prepare_on(
        tx,
        &owner,
        &incoming,
        ListBudget {
            max_reads: 129,
            max_mutations: 384,
        },
    )
    .await?
    .apply_on(tx)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum MissingHostFilePolicy {
    #[default]
    RemoveEverywhere,
    KeepAsRemote,
}

#[derive(Debug, thiserror::Error)]
#[error(
    "The library folder appears empty. Missing tracks were kept. Reconnect the folder and scan again."
)]
pub struct EmptyLibraryCleanupDeferred;

pub struct EmptyLibraryCleanupPreview {
    pub count: usize,
    pub fingerprint: String,
}

fn root_has_only_index_entries(entries: &[FsNode]) -> bool {
    entries
        .iter()
        .all(|entry| entry.is_dir && entry.filename == RUNE_INDEX_DIRECTORY)
}

async fn empty_local_root(fsio: &FsIo, root_path: &Path) -> bool {
    fsio.storage() == StorageLocation::Local
        && fsio
            .read_dir(root_path)
            .await
            .is_ok_and(|entries| root_has_only_index_entries(&entries))
}

async fn empty_library_cleanup_candidates(
    fsio: &FsIo,
    db: &impl ConnectionTrait,
    root_path: &Path,
) -> Result<Option<Vec<media_files::Model>>> {
    if !empty_local_root(fsio, root_path).await {
        return Ok(None);
    }
    let mut tracks = media_files::Entity::find()
        .filter(media_files::Column::LocalAvailable.eq(true))
        .all(db)
        .await?;
    tracks.retain(|track| !is_managed_directory(&track.directory));
    tracks.sort_unstable_by_key(|track| track.id);
    let fsio = fsio.clone();
    let root_path = root_path.to_path_buf();
    task::spawn_blocking(move || {
        let missing = tracks.iter().all(|track| {
            matches!(
                fsio.exists(&root_path.join(&track.directory).join(&track.file_name)),
                Ok(false)
            )
        });
        Ok((missing && !tracks.is_empty()).then_some(tracks))
    })
    .await?
}

fn empty_library_cleanup_fingerprint(tracks: &[media_files::Model]) -> String {
    let mut hasher = Hasher::new();
    for track in tracks {
        hasher.update(&track.id.to_le_bytes());
        for value in [&track.source_uuid, &track.directory, &track.file_name] {
            hasher.update(&(value.len() as u64).to_le_bytes());
            hasher.update(value.as_bytes());
        }
    }
    hasher.finalize().to_hex().to_string()
}

pub async fn preview_empty_library_cleanup(
    fsio: &FsIo,
    db: &DatabaseConnection,
    root_path: &Path,
) -> Result<Option<EmptyLibraryCleanupPreview>> {
    Ok(empty_library_cleanup_candidates(fsio, db, root_path)
        .await?
        .map(|tracks| EmptyLibraryCleanupPreview {
            count: tracks.len(),
            fingerprint: empty_library_cleanup_fingerprint(&tracks),
        }))
}

pub async fn confirm_empty_library_cleanup(
    fsio: &FsIo,
    db: &DatabaseConnection,
    root_path: &Path,
    store: &crate::sync::SeaOrmSyncStore,
    fingerprint: &str,
    still_current: impl Fn() -> bool,
    begin_commit: impl FnOnce() -> bool,
) -> Result<bool> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let Some(tracks) = empty_library_cleanup_candidates(fsio, &tx, root_path).await? else {
        tx.rollback().await?;
        return Ok(false);
    };
    if empty_library_cleanup_fingerprint(&tracks) != fingerprint || !still_current() {
        tx.rollback().await?;
        return Ok(false);
    }
    let had_tracks = !tracks.is_empty();
    for track in tracks {
        remove_track_without_reconcile(&tx, store, track.id).await?;
    }
    if had_tracks {
        resolved_metadata::reconcile_recordings(&tx).await?;
    }
    if !empty_local_root(fsio, root_path).await || !still_current() || !begin_commit() {
        tx.rollback().await?;
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

// Move detection and cleanup require positive evidence of absence. A failed
// query for one item cannot establish its absence. A failed listing or a lost
// root makes even the remaining queries unreliable.
fn known_missing(fsio: &FsIo, path: &Path) -> Result<bool> {
    match fsio.exists(path) {
        Ok(exists) => Ok(!exists),
        Err(error) => {
            let error = anyhow::Error::new(error);
            if is_document_scan_interrupted(&error) {
                return Err(error);
            }
            Ok(false)
        }
    }
}

async fn clean_up_database(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    root_path: &Path,
    policy: MissingHostFilePolicy,
    store: &crate::sync::SeaOrmSyncStore,
    cancel_token: Option<&CancellationToken>,
    unreadable: HashSet<PathBuf>,
) -> Result<()> {
    let files = media_files::Entity::find()
        .filter(media_files::Column::LocalAvailable.eq(true))
        .all(main_db)
        .await?;
    let host_total = files
        .iter()
        .filter(|file| !is_managed_directory(&file.directory))
        .count();
    let fsio_for_missing = fsio.clone();
    let root_for_missing = root_path.to_path_buf();
    let cancel_missing = cancel_token.cloned();
    let missing = task::spawn_blocking(move || {
        let mut missing = Vec::new();
        for file in files {
            if cancel_missing
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                break;
            }
            let path = root_for_missing.join(&file.directory).join(&file.file_name);
            if !unreadable.contains(&path) && known_missing(&fsio_for_missing, &path)? {
                missing.push(file);
            }
        }
        Ok::<_, anyhow::Error>(missing)
    })
    .await??;
    if cancel_token.is_some_and(CancellationToken::is_cancelled) {
        return Ok(());
    }
    let host_missing = missing
        .iter()
        .filter(|file| !is_managed_directory(&file.directory))
        .count();
    let mass_missing = host_missing > 5 && host_missing * 2 > host_total;
    if mass_missing {
        log::warn!("Skipping missing host file removals because the library looks unmounted");
    }
    let root_listing = fsio.read_dir(root_path).await;
    let root_listable = root_listing.is_ok();
    let empty_root = root_listing.is_ok_and(|entries| root_has_only_index_entries(&entries));
    let defer_host_cleanup = empty_root
        && fsio.storage() == StorageLocation::Local
        && host_missing > 0
        && policy == MissingHostFilePolicy::RemoveEverywhere;
    const CLEANUP_BATCH_SIZE: usize = 64;
    let mut to_remove = Vec::new();
    let mut to_mark_unavailable = Vec::new();
    for file in missing {
        let managed = is_managed_directory(&file.directory);
        if defer_host_cleanup && !managed {
            continue;
        }
        if !managed
            && policy == MissingHostFilePolicy::RemoveEverywhere
            && root_listable
            && !mass_missing
        {
            to_remove.push(file);
        } else {
            to_mark_unavailable.push(file);
        }
    }

    for chunk in to_remove.chunks(CLEANUP_BATCH_SIZE) {
        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            break;
        }
        let mut confirmed_ids: Vec<i32> = Vec::new();
        let result: Result<()> = async {
            let tx = main_db.begin().await?;
            let removal: Result<bool> = async {
                store.lock(&tx).await?;
                if cancel_token.is_some_and(CancellationToken::is_cancelled) {
                    return Ok(false);
                }
                let ids: Vec<i32> = chunk.iter().map(|file| file.id).collect();
                let current_by_id: HashMap<i32, media_files::Model> = media_files::Entity::find()
                    .filter(media_files::Column::Id.is_in(ids))
                    .all(&tx)
                    .await?
                    .into_iter()
                    .map(|row| (row.id, row))
                    .collect();

                let candidates: Vec<(i32, PathBuf)> = chunk
                    .iter()
                    .filter(|file| {
                        current_by_id.get(&file.id).is_some_and(|row| {
                            row.local_available
                                && row.directory == file.directory
                                && row.file_name == file.file_name
                        })
                    })
                    .map(|file| {
                        (
                            file.id,
                            root_path.join(&file.directory).join(&file.file_name),
                        )
                    })
                    .collect();

                if candidates.is_empty() {
                    return Ok(false);
                }

                // A file can return while cleanup waits for the database. Confirm
                // absence before committing. Cancellation stops at the next row,
                // keeping the already-removed prefix.
                let fsio = fsio.clone();
                let confirmed_missing_ids: Vec<i32> = task::spawn_blocking(move || {
                    candidates
                        .into_iter()
                        .filter_map(|(id, path)| {
                            matches!(fsio.exists(&path), Ok(false)).then_some(id)
                        })
                        .collect()
                })
                .await
                .context("Unable to recheck missing files")?;

                if confirmed_missing_ids.is_empty()
                    || cancel_token.is_some_and(CancellationToken::is_cancelled)
                {
                    return Ok(false);
                }

                confirmed_ids = confirmed_missing_ids;
                let mut removed_any = false;
                for &file_id in &confirmed_ids {
                    if cancel_token.is_some_and(CancellationToken::is_cancelled) {
                        break;
                    }
                    remove_track_without_reconcile(&tx, store, file_id).await?;
                    removed_any = true;
                }
                if removed_any {
                    resolved_metadata::reconcile_recordings(&tx).await?;
                }
                Ok(true)
            }
            .await;
            match removal {
                Ok(true) => tx.commit().await?,
                Ok(false) => tx.rollback().await?,
                Err(error) => {
                    if let Err(rollback_error) = tx.rollback().await {
                        return Err(error.context(format!(
                            "Failed to roll back cleanup batch: {rollback_error:#}"
                        )));
                    }
                    // One rejected row must not block the rest of the batch:
                    // retry each confirmed removal in its own transaction and
                    // report failures per file. Errors before any removal was
                    // confirmed stay batch-level.
                    if confirmed_ids.is_empty() {
                        return Err(error);
                    }
                    for &file_id in &confirmed_ids {
                        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
                            break;
                        }
                        let row_result: Result<()> = async {
                            let tx = main_db.begin().await?;
                            store.lock(&tx).await?;
                            remove_track(&tx, store, file_id).await?;
                            tx.commit().await?;
                            Ok(())
                        }
                        .await;
                        if let Err(row_error) = row_result {
                            let detail =
                                format!("Failed to clean up missing file {file_id}: {row_error:#}");
                            error!("{detail}");
                            if let Err(log_error) = insert_log(
                                main_db,
                                LogLevel::Warning,
                                "actions::metadata::clean_up_database".to_string(),
                                detail,
                            )
                            .await
                            {
                                error!("Failed to log cleanup failure: {log_error:#}");
                            }
                        }
                    }
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            let detail = format!("Failed to clean up missing file batch: {error:#}");
            error!("{detail}");
            if let Err(log_error) = insert_log(
                main_db,
                LogLevel::Warning,
                "actions::metadata::clean_up_database".to_string(),
                detail,
            )
            .await
            {
                error!("Failed to log cleanup batch failure: {log_error:#}");
            }
        }
    }

    for chunk in to_mark_unavailable.chunks(CLEANUP_BATCH_SIZE) {
        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            break;
        }
        let result: Result<()> = async {
            let tx = main_db.begin().await?;
            let update: Result<()> = async {
                let mut matches = sea_orm::Condition::any();
                for file in chunk {
                    matches = matches.add(
                        sea_orm::Condition::all()
                            .add(media_files::Column::Id.eq(file.id))
                            .add(media_files::Column::Directory.eq(&file.directory))
                            .add(media_files::Column::FileName.eq(&file.file_name)),
                    );
                }
                media_files::Entity::update_many()
                    .col_expr(media_files::Column::LocalAvailable, Expr::value(false))
                    .filter(matches)
                    .filter(media_files::Column::LocalAvailable.eq(true))
                    .exec(&tx)
                    .await?;
                Ok(())
            }
            .await;
            match update {
                Ok(()) => tx.commit().await?,
                Err(error) => {
                    if let Err(rollback_error) = tx.rollback().await {
                        return Err(error.context(format!(
                            "Failed to roll back unavailable batch: {rollback_error:#}"
                        )));
                    }
                    return Err(error);
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            let detail = format!("Failed to mark missing file batch unavailable: {error:#}");
            error!("{detail}");
            if let Err(log_error) = insert_log(
                main_db,
                LogLevel::Warning,
                "actions::metadata::clean_up_database".to_string(),
                detail,
            )
            .await
            {
                error!("Failed to log unavailable batch failure: {log_error:#}");
            }
        }
    }
    if defer_host_cleanup && !cancel_token.is_some_and(CancellationToken::is_cancelled) {
        return Err(EmptyLibraryCleanupDeferred.into());
    }
    Ok(())
}

pub fn empty_progress_callback(_processed: usize, _total: usize) {}

/// Index one verified audio file without walking unrelated library directories.
pub async fn scan_audio_file(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    node_id: &str,
    lib_path: &Path,
    path: &Path,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<i32> {
    let fsio_for_describe = fsio.clone();
    let path_for_describe = path.to_path_buf();
    let root_for_describe = lib_path.to_path_buf();
    let description = task::spawn_blocking(move || {
        let node = fsio_for_describe.canonicalize(&path_for_describe)?;
        // A local file may have been reached through another spelling of the
        // root (for example an 8.3 path). Keep already-matching backend paths.
        let root_for_describe = if node.path.starts_with(&root_for_describe) {
            root_for_describe
        } else {
            fsio_for_describe.canonicalize_path(&root_for_describe)?
        };
        let description = describe_file(&fsio_for_describe, &node, &Some(root_for_describe))?;
        Ok::<_, anyhow::Error>(description)
    })
    .await??;
    let mut descriptions = vec![Some(description)];
    // Single-file scans publish the same catalog records inside the scan transaction.
    let options = ScanOptions {
        cleanup: false,
        force: false,
        missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
        cancel_token: None,
    };
    sync_file_descriptions_inner(
        fsio,
        main_db,
        node_id,
        &mut descriptions,
        &mut ScanPass {
            options: Some(&options),
            ..Default::default()
        },
        store,
    )
    .await?;
    let ids = get_file_ids_by_descriptions(main_db, &descriptions).await?;
    let id = *ids.first().context("Audio file was not indexed")?;
    if let Some(description) = descriptions.first().and_then(Option::as_ref) {
        let root = description.lib_path.as_deref().unwrap_or(lib_path);
        let directory = &description.directory;
        let layouts = async {
            let paths = fsio
                .read_dir(&root.join(directory))
                .await?
                .into_iter()
                .filter(::metadata::scanner::is_cue_file)
                .map(|node| node.path)
                .collect();
            resolved_metadata::cue::reconcile_directory(fsio, main_db, store, directory, paths)
                .await
        };
        if let Err(error) = layouts.await {
            warn!("Cannot index CUE layouts in {directory:?}: {error:#}");
        }
    }
    resolved_metadata::reconcile_releases(main_db, store, None).await?;
    Ok(id)
}

pub struct ScanOptions {
    pub cleanup: bool,
    pub force: bool,
    pub missing_host_file: MissingHostFilePolicy,
    pub cancel_token: Option<CancellationToken>,
}

pub async fn scan_audio_library<F>(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    node_id: &str,
    lib_path: &Path,
    options: ScanOptions,
    progress_callback: F,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<usize>
where
    F: Fn(usize, usize) + Send + Sync,
{
    scan_audio_library_with_reconcile_callback(
        fsio,
        main_db,
        node_id,
        lib_path,
        options,
        progress_callback,
        |_| {},
        store,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn scan_audio_library_with_reconcile_callback<F, R>(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    node_id: &str,
    lib_path: &Path,
    options: ScanOptions,
    progress_callback: F,
    reconcile_callback: R,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<usize>
where
    F: Fn(usize, usize) + Send + Sync,
    R: Fn(usize) + Send + Sync,
{
    let ScanOptions {
        cleanup,
        force,
        missing_host_file: policy,
        ref cancel_token,
    } = options;
    let fsio_for_scan = fsio.clone();
    let root_for_scan = lib_path.to_path_buf();
    let walk_token = cancel_token.clone();
    // A failed walk reports none of the paths it skipped, so cleanup waits for a
    // later scan, as it does when the walk skips paths.
    let mut scanner = match task::spawn_blocking(move || {
        AudioScanner::new(&fsio_for_scan, &root_for_scan, walk_token.as_ref())
    })
    .await?
    {
        Ok(scanner) => scanner,
        Err(fsio::FileIoError::Cancelled) => {
            info!("Scan cancelled.");
            return Ok(0);
        }
        Err(error) => return Err(error.into()),
    };
    if cancel_token
        .as_ref()
        .is_some_and(|token| token.is_cancelled())
    {
        info!("Scan cancelled.");
        return Ok(0);
    }

    for path in scanner.skipped() {
        let detail = format!("Skipped {path:?}: its path is not valid Unicode");
        warn!("{detail}");
        if let Err(error) = insert_log(
            main_db,
            LogLevel::Warning,
            "actions::metadata::scan_audio_library".to_string(),
            detail,
        )
        .await
        {
            error!("Failed to log a skipped path: {error:#}");
        }
    }
    // Cleanup cannot tell a track under a skipped path from a deleted one, so it
    // waits for a walk that skips nothing and leaves the rows as they are until
    // then. Marking them unavailable instead would hide them from later
    // cleanups, which only check available tracks.
    let walk_complete = scanner.skipped().is_empty();
    let mut pass = ScanPass {
        options: Some(&options),
        force,
        incomplete_walk: !walk_complete,
        ..Default::default()
    };
    if cleanup && !walk_complete {
        warn!("Leaving cleanup for a scan that can read every path");
    }

    info!("Starting audio library scan with last-modified pre-filtering");

    let mut processed_files = 0;
    let mut total_files_scanned = 0;
    let mut skipped_files = 0;
    let mut scanned_directories = HashSet::new();
    // The walk enumerated every audio file, so the total is known up front.
    let total_files = scanner.total();
    progress_callback(0, total_files);

    // Read audio files in bounded batches: 64 locally for throughput, 4 on remote
    // storage so progress updates promptly over slow links like WebDAV.
    let batch_size = scan_read_batch_size(fsio);
    let concurrency = scan_worker_concurrency(fsio);

    while !scanner.has_ended() {
        // Check if the cancellation token has been triggered
        if let Some(token) = cancel_token
            && token.is_cancelled()
        {
            info!("Scan cancelled.");
            return Ok(processed_files);
        }

        debug!("Reading metadata for the next {} files", batch_size);
        let files = scanner.read_files(batch_size);
        total_files_scanned += files.len();

        if files.is_empty() {
            continue;
        }

        let described = stream::iter(files)
            .map(|file| {
                let fsio_for_describe = fsio.clone();
                let root_for_describe = lib_path.to_path_buf();
                let path_for_error = file.path.clone();
                async move {
                    let result = task::spawn_blocking(move || {
                        describe_file(&fsio_for_describe, &file, &Some(root_for_describe))
                    })
                    .await;
                    (path_for_error, result)
                }
            })
            .buffered(concurrency)
            .collect::<Vec<_>>()
            .await;

        let mut descriptions: Vec<Option<FileDescription>> = Vec::with_capacity(described.len());
        for (node_path, joined) in described {
            let description = joined?;
            match description {
                Ok(value) => {
                    scanned_directories.insert(value.directory.clone());
                    descriptions.push(Some(value));
                }
                Err(error) if is_document_scan_interrupted(&error) => return Err(error),
                Err(error) => {
                    pass.note_read_failure(&node_path, &error);
                    error!("Failed to describe audio file: {error:#}");
                    descriptions.push(None);
                }
            }
        }

        // Pre-filtering: Skip files that haven't been modified
        if !force {
            // Collect file keys for batch database query
            let file_keys: Vec<(String, String)> = descriptions
                .iter()
                .filter_map(|desc| {
                    desc.as_ref()
                        .map(|d| (d.directory.clone(), d.file_name.clone()))
                })
                .collect();

            // Batch query the stored change tokens of existing files
            match get_existing_files_modified(
                main_db,
                file_keys,
                fsio.io_profile().eager_content_hash,
            )
            .await
            {
                Ok(existing_change_tokens) => {
                    // Filter out unchanged files
                    let (filtered_descriptions, skipped_count) =
                        filter_modified_files(descriptions, &existing_change_tokens);

                    skipped_files += skipped_count;
                    descriptions = filtered_descriptions;

                    if skipped_count > 0 {
                        debug!("Skipped {} unchanged files in this batch", skipped_count);
                    }
                }
                Err(e) => {
                    error!("Failed to query existing files for pre-filtering: {e:#?}");
                    // Continue with all files if pre-filtering fails
                }
            }
        }

        // Process only the files that need updating
        if !descriptions.iter().any(|d| d.is_some()) {
            debug!("All files in batch were unchanged, skipping");
            progress_callback(total_files_scanned, total_files);
            continue;
        }

        let outcome = sync_file_descriptions_inner(
            fsio,
            main_db,
            node_id,
            &mut descriptions,
            &mut pass,
            store,
        )
        .await
        .context("Unable to describe files")?;
        if outcome.failed > 0 {
            info!("Failed to scan {} files in this batch", outcome.failed);
        }
        debug!("Finished one batch with {} saved files", outcome.saved);

        if cancel_token
            .as_ref()
            .is_some_and(|token| token.is_cancelled())
        {
            return Ok(processed_files);
        }
        // Update the number of processed files
        processed_files += outcome.saved;

        // Call the progress callback with total files scanned
        progress_callback(total_files_scanned, total_files);
    }

    if skipped_files > 0 {
        info!("Pre-filtering skipped {} unchanged files", skipped_files);
    }

    reconcile_callback(total_files_scanned);

    if cleanup
        && walk_complete
        && !cancel_token
            .as_ref()
            .is_some_and(|token| token.is_cancelled())
    {
        info!("Starting cleanup process.");
        match clean_up_database(
            fsio,
            main_db,
            lib_path,
            policy,
            store,
            cancel_token.as_ref(),
            pass.unreadable,
        )
        .await
        .with_context(|| "Unable to cleanup database")
        {
            Ok(_) => info!("Cleanup completed successfully."),
            Err(e) if e.is::<EmptyLibraryCleanupDeferred>() || is_document_scan_interrupted(&e) => {
                return Err(e);
            }
            Err(e) => error!("{e:#?}"),
        }
    }

    // Revisit sidecars even if only the CUE changed and every audio file was unchanged.
    if walk_complete {
        resolved_metadata::cue::reconcile_scan(
            fsio,
            main_db,
            store,
            lib_path,
            &scanned_directories,
            scanner.take_cue_files(),
            cancel_token.as_ref(),
        )
        .await?;
    }
    // Local sidecars can change while audio remains unchanged. Remote normal scans
    // keep the audio-based skip; a Force Scan refreshes their covers on demand.
    if walk_complete && !force && fsio.storage() == StorageLocation::Local {
        super::cover_art::refresh_checked_external_artwork(
            fsio,
            main_db,
            store,
            lib_path,
            scanned_directories,
            scanner.take_external_cover_directories(),
            cancel_token.as_ref(),
            super::cover_art::EXTERNAL_REFRESH_BYTE_BUDGET,
        )
        .await?;
    }
    // Reconcile even when a previous scan was interrupted after committing its files.
    resolved_metadata::reconcile_releases(main_db, store, cancel_token.as_ref()).await?;
    info!("Audio library scan completed.");

    Ok(processed_files)
}

static RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\d+").unwrap());

pub fn extract_number(s: &str) -> Option<i32> {
    RE.find(s).and_then(|mat| mat.as_str().parse::<i32>().ok())
}

#[derive(Debug, Clone, Default)]
pub struct MetadataSummary {
    pub id: i32,
    pub directory: String,
    pub file_name: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub title: String,
    pub track_number: Option<i32>,
    pub duration: f64,
    pub cover_art_id: Option<i32>,
    pub file_hash: String,
    pub file_uuid: String,
}

const METADATA_QUERY_CHUNK_SIZE: usize = 500;

pub async fn get_metadata_summary_by_files<C: sea_orm::ConnectionTrait>(
    db: &C,
    files: &[media_files::Model],
) -> Result<Vec<MetadataSummary>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    // Extract file IDs from the provided file entries
    let file_ids: Vec<i32> = files.iter().map(|file| file.id).collect();
    use crate::entities::media_cover_art;
    use sea_orm::{QueryOrder, QuerySelect};
    let artwork_uuids: Vec<String> = files
        .iter()
        .filter_map(|file| file.cover_art_uuid.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut artwork_ids: HashMap<String, i32> = HashMap::with_capacity(artwork_uuids.len());
    for chunk in artwork_uuids.chunks(METADATA_QUERY_CHUNK_SIZE) {
        let rows = media_cover_art::Entity::find()
            .select_only()
            .columns([
                media_cover_art::Column::SourceUuid,
                media_cover_art::Column::Id,
            ])
            .filter(media_cover_art::Column::SourceUuid.is_in(chunk.iter().cloned()))
            .into_tuple::<(String, i32)>()
            .all(db)
            .await?;
        artwork_ids.extend(rows);
    }

    // Join summaries by the catalog file identity instead of reading the source-tag projection.
    use catalog_audio::Column as Audio;
    let mut order: HashMap<i32, (Option<i32>, Option<i32>)> =
        HashMap::with_capacity(file_ids.len());
    for chunk in file_ids.chunks(METADATA_QUERY_CHUNK_SIZE) {
        let rows = catalog_audio::Entity::find()
            .select_only()
            .columns([Audio::FileId, Audio::DiscNumber, Audio::TrackNumber])
            .filter(Audio::FileId.is_in(chunk.iter().copied()))
            .into_tuple::<(i32, Option<i32>, Option<i32>)>()
            .all(db)
            .await?;
        order.extend(
            rows.into_iter()
                .map(|(file, disc, track)| (file, (disc, track))),
        );
    }
    let titles = resolved_metadata::summary::track_titles(db, &file_ids).await?;

    // Display the original primary credit spellings and the resolved list of genres.
    use catalog_credits::Column as Credit;
    let mut artist_rows: Vec<(i32, String)> = Vec::new();
    for chunk in file_ids.chunks(METADATA_QUERY_CHUNK_SIZE) {
        let mut rows = catalog_credits::Entity::find()
            .select_only()
            .columns([Credit::FileId, Credit::CreditedAs])
            .filter(Credit::FileId.is_in(chunk.iter().copied()))
            .filter(Credit::Scope.eq(resolved_metadata::CreditScope::Audio as i32))
            .filter(Credit::Role.eq("Primary Artist"))
            .order_by_asc(Credit::Position)
            .into_tuple::<(i32, String)>()
            .all(db)
            .await?;
        artist_rows.append(&mut rows);
    }
    let artist_names = names_by_file(artist_rows);

    use catalog_values::Column as Value;
    let mut genre_rows: Vec<(i32, String)> = Vec::new();
    for chunk in file_ids.chunks(METADATA_QUERY_CHUNK_SIZE) {
        let mut rows = catalog_values::Entity::find()
            .select_only()
            .columns([Value::FileId, Value::Value])
            .filter(Value::FileId.is_in(chunk.iter().copied()))
            .filter(Value::Scope.eq(resolved_metadata::CreditScope::Audio as i32))
            .filter(Value::Field.eq("genres"))
            .order_by_asc(Value::Position)
            .into_tuple::<(i32, String)>()
            .all(db)
            .await?;
        genre_rows.append(&mut rows);
    }
    let genres = names_by_file(genre_rows);

    // Keep file paths, identity and download state on their owning file rows.
    let mut results = Vec::with_capacity(files.len());
    for file in files {
        let file_id = file.id;
        let (title, album) = titles
            .get(&file_id)
            .map(|(title, album)| (Some(title), album.as_ref()))
            .unwrap_or_default();
        let (disc, track) = order.get(&file_id).copied().unwrap_or_default();
        let track_number =
            track.and_then(|track| disc.unwrap_or(0).checked_mul(1000)?.checked_add(track));

        let cover_art_id = file
            .cover_art_uuid
            .as_ref()
            .and_then(|id| artwork_ids.get(id))
            .copied();

        let summary = MetadataSummary {
            id: file_id,
            directory: file.directory.clone(),
            file_name: file.file_name.clone(),
            artist: artist_names
                .get(&file_id)
                .map_or_else(String::new, |names| names.join(", ")),
            album: album.cloned().unwrap_or_default(),
            genre: genres
                .get(&file_id)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .join("\\\\")
                .to_uppercase(),
            title: title
                .filter(|title| !title.is_empty())
                .cloned()
                .unwrap_or_else(|| file.file_name.clone()),
            track_number,
            duration: file
                .duration
                .to_f64()
                .expect("Unable to convert track duration"),
            cover_art_id,
            file_hash: file.file_hash.clone(),
            file_uuid: file.source_uuid.clone(),
        };

        results.push(summary);
    }

    Ok(results)
}

fn names_by_file(rows: Vec<(i32, String)>) -> HashMap<i32, Vec<String>> {
    let mut names = HashMap::<_, Vec<_>>::new();
    for (file, name) in rows {
        let names_for_file = names.entry(file).or_default();
        if !names_for_file.contains(&name) {
            names_for_file.push(name);
        }
    }
    names
}

pub async fn get_metadata_summary_by_file_ids<C: sea_orm::ConnectionTrait>(
    db: &C,
    file_ids: Vec<i32>,
) -> Result<Vec<MetadataSummary>> {
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }
    // Fetch all file entries for the given file IDs in safe SQLite chunks
    let mut file_entries: Vec<media_files::Model> = Vec::with_capacity(file_ids.len());
    for chunk in file_ids.chunks(METADATA_QUERY_CHUNK_SIZE) {
        let mut batch = media_files::Entity::find()
            .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
            .all(db)
            .await?;
        file_entries.append(&mut batch);
    }

    // Sort file_entries based on the order in file_ids
    let position_by_id: HashMap<i32, usize> = file_ids
        .iter()
        .enumerate()
        .map(|(idx, &id)| (id, idx))
        .collect();
    file_entries.sort_by_key(|entry| position_by_id.get(&entry.id).copied().unwrap_or(usize::MAX));

    // Use the get_metadata_summary_by_files function to get the metadata summaries
    get_metadata_summary_by_files(db, &file_entries).await
}

pub async fn get_metadata_summary_by_file_id<C: sea_orm::ConnectionTrait>(
    db: &C,
    file_id: i32,
) -> anyhow::Result<MetadataSummary> {
    let results = get_metadata_summary_by_file_ids(db, vec![file_id])
        .await
        .context("Database query failed")?;

    results
        .into_iter()
        .next()
        .ok_or(ExpectedError::NotFound {
            what: "metadata summary",
        })
        .with_context(|| format!("Metadata summary not found for file ID: {file_id}"))
}

pub async fn get_parsed_file_by_id(
    db: &DatabaseConnection,
    file_id: i32,
) -> Result<(
    MetadataSummary,
    Vec<portable_artists::Model>,
    Option<portable_albums::Model>,
)> {
    let file = get_metadata_summary_by_file_id(db, file_id).await?;

    // Credits preserve tag spellings while artist navigation follows confirmed identities.
    use crate::entities::audio_artists as links;
    let targets = Query::select()
        .column(links::Column::ArtistUuid)
        .from(links::Entity)
        .and_where(links::Column::TrackUuid.eq(&file.file_uuid))
        .to_owned();
    let artists = portable_artists::Entity::find()
        .filter(
            Expr::col(portable_artists::Column::SourceUuid.as_column_ref()).in_subquery(targets),
        )
        .all(db)
        .await?;

    let album = super::browse::album_for_file(db, &file.file_uuid).await?;
    Ok((file, artists, album))
}

#[cfg(test)]
mod filename_title_tests {
    use super::insert_filename_title;

    #[test]
    fn existing_track_titles_do_not_shadow_the_filename_title() {
        let mut tags = vec![
            ("track_title".to_owned(), "  ".to_owned()),
            ("artist".to_owned(), "A".to_owned()),
            ("track_title".to_owned(), "Unused".to_owned()),
            ("track_title".to_owned(), String::new()),
        ];
        insert_filename_title(&mut tags, "song");
        assert_eq!(
            tags,
            vec![
                ("track_title".to_owned(), "song".to_owned()),
                ("artist".to_owned(), "A".to_owned()),
            ]
        );
    }
}

#[cfg(test)]
mod change_token_tests {
    use super::change_token_is_current;

    #[test]
    fn missing_change_tokens_never_mark_a_file_unchanged() {
        assert!(!change_token_is_current(None, None));
        assert!(!change_token_is_current(Some("etag"), None));
        assert!(!change_token_is_current(None, Some("etag")));
        assert!(change_token_is_current(Some("etag"), Some("etag")));
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    use crate::entities::music_metadata::track_assets;
    use crate::test_fixtures::fixtures::{memory_database, open_library};
    use sea_orm::{ActiveModelTrait, PaginatorTrait, Set};

    #[tokio::test]
    async fn clean_up_database_reconciles_recordings_after_batch_removal() -> Result<()> {
        let actor = Uuid::new_v4();
        let db = memory_database(actor).await?;
        let library = open_library(db.clone(), actor, None).await?;
        let store = library.record_store();

        let temp_dir = std::env::temp_dir().join(format!("rune-cleanup-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir)?;
        let fsio = FsIo::new();

        // Keep one existing file on disk so MissingHostFilePolicy::PurgeMissing
        // does not treat the entire library as empty.
        let kept_path = temp_dir.join("kept.flac");
        std::fs::write(&kept_path, b"kept")?;

        let kept_uuid = Uuid::new_v4().to_string();
        media_files::ActiveModel {
            file_name: Set("kept.flac".to_owned()),
            directory: Set(String::new()),
            extension: Set("flac".to_owned()),
            file_hash: Set("hash-kept".to_owned()),
            last_modified: Set("0".to_owned()),
            change_token: Set(None),
            cover_art_uuid: Set(None),
            cover_art_checked_at: Set(None),
            sample_rate: Set(44_100),
            duration: Set(sea_orm::prelude::Decimal::from(10)),
            local_available: Set(true),
            content_hash: Set(None),
            content_size: Set(None),
            source_uuid: Set(kept_uuid),
            ..Default::default()
        }
        .insert(&db)
        .await?;

        let missing_uuid = Uuid::new_v4().to_string();
        let missing = media_files::ActiveModel {
            file_name: Set("missing.flac".to_owned()),
            directory: Set(String::new()),
            extension: Set("flac".to_owned()),
            file_hash: Set("hash-missing".to_owned()),
            last_modified: Set("0".to_owned()),
            change_token: Set(None),
            cover_art_uuid: Set(None),
            cover_art_checked_at: Set(None),
            sample_rate: Set(44_100),
            duration: Set(sea_orm::prelude::Decimal::from(10)),
            local_available: Set(true),
            content_hash: Set(None),
            content_size: Set(None),
            source_uuid: Set(missing_uuid),
            ..Default::default()
        }
        .insert(&db)
        .await?;

        let tx = db.begin().await?;
        let missing_meta = ::metadata::resolve::LocalMetadata {
            album: ::metadata::model::AlbumMetadata {
                base: Default::default(),
                title: "Cleanup Album".to_owned(),
                needs_review: false,
                source: ::metadata::model::AlbumSource::Local {
                    directory_path: String::new(),
                },
                extra_resources: None,
                barcode: None,
                catalog_number: None,
                labels: None,
                release_country: None,
                release_type: None,
                release_secondary_types: Default::default(),
                release_status: None,
                disc_count: None,
                total_tracks: None,
                declared_track_count: None,
                replaygain_album_gain_db: None,
                replaygain_album_peak: None,
                replaygain_reference_lufs: None,
            },
            disc: ::metadata::model::DiscMetadata {
                disc_number: 1,
                ..Default::default()
            },
            audio: ::metadata::model::AudioMetadata {
                title: "Missing Track".to_owned(),
                track_number: Some(1),
                disc_number: Some(1),
                ..Default::default()
            },
            diagnostics: Default::default(),
            embedded_picture: None,
        };
        resolved_metadata::store(&tx, &missing, &missing_meta, None).await?;
        resolved_metadata::reconcile_recordings(&tx).await?;
        tx.commit().await?;

        assert_eq!(
            track_assets::Entity::find()
                .filter(track_assets::Column::FileId.eq(missing.id))
                .count(&db)
                .await?,
            1
        );

        clean_up_database(
            &fsio,
            &db,
            &temp_dir,
            MissingHostFilePolicy::RemoveEverywhere,
            &store,
            None,
            HashSet::new(),
        )
        .await?;

        assert!(
            media_files::Entity::find_by_id(missing.id)
                .one(&db)
                .await?
                .is_none()
        );
        assert_eq!(
            track_assets::Entity::find()
                .filter(track_assets::Column::FileId.eq(missing.id))
                .count(&db)
                .await?,
            0
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
        db.close().await?;
        Ok(())
    }
}

#[cfg(test)]
mod remote_profile_tests {
    use super::*;
    use crate::test_fixtures::fixtures::{memory_database, open_library, write_tagged_flac};
    use async_trait::async_trait;
    use fsio::counting_read::counting_reads;
    use fsio::{DirWalk, FileIo, FileIoError, FileStream, FsIo, FsNode, OpenMode, StorageLocation};

    struct RemoteProfileIo {
        inner: FsIo,
        token: Arc<std::sync::Mutex<String>>,
    }

    impl RemoteProfileIo {
        fn new(inner: FsIo, token: &str) -> Self {
            Self {
                inner,
                token: Arc::new(std::sync::Mutex::new(token.to_owned())),
            }
        }
    }

    #[async_trait]
    impl FileIo for RemoteProfileIo {
        fn name(&self) -> &'static str {
            "remote-profile-wrapper"
        }

        fn storage(&self) -> StorageLocation {
            StorageLocation::Remote
        }

        fn open(
            &self,
            path: &Path,
            open_mode: OpenMode,
        ) -> Result<Box<dyn FileStream>, FileIoError> {
            self.inner.open(path, open_mode)
        }

        async fn open_async(
            &self,
            path: &Path,
            open_mode: OpenMode,
        ) -> Result<Box<dyn FileStream>, FileIoError> {
            self.inner.open_async(path, open_mode).await
        }

        fn read(&self, path: &Path) -> Result<Vec<u8>, FileIoError> {
            self.inner.read(path)
        }

        fn read_to_string(&self, path: &Path) -> Result<String, FileIoError> {
            self.inner.read_to_string(path)
        }

        async fn write(&self, path: &Path, contents: &[u8]) -> Result<(), FileIoError> {
            self.inner.write(path, contents).await
        }

        async fn write_string(&self, path: &Path, contents: &str) -> Result<(), FileIoError> {
            self.inner.write_string(path, contents).await
        }

        async fn create_dir(&self, parent: &Path, name: &str) -> Result<PathBuf, FileIoError> {
            self.inner.create_dir(parent, name).await
        }

        fn create_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
            self.inner.create_dir_all(path)
        }

        async fn read_dir(&self, path: &Path) -> Result<Vec<FsNode>, FileIoError> {
            self.inner.read_dir(path).await
        }

        async fn remove_file(&self, path: &Path) -> Result<(), FileIoError> {
            self.inner.remove_file(path).await
        }

        async fn remove_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
            self.inner.remove_dir_all(path).await
        }

        fn walk_dir(
            &self,
            path: &Path,
            follow_links: bool,
            cancel: Option<&CancellationToken>,
        ) -> Result<DirWalk, FileIoError> {
            let mut walk = self.inner.walk_dir(path, follow_links, cancel)?;
            let token = self.token.lock().unwrap().clone();
            for node in &mut walk.nodes {
                // Mirror remote backends that return ETags/change tokens in listing metadata.
                node.change_token = Some(token.clone());
            }
            Ok(walk)
        }

        fn exists(&self, path: &Path) -> Result<bool, FileIoError> {
            self.inner.exists(path)
        }

        async fn is_file(&self, path: &Path) -> Result<bool, FileIoError> {
            self.inner.is_file(path).await
        }

        async fn is_dir(&self, path: &Path) -> Result<bool, FileIoError> {
            self.inner.is_dir(path).await
        }

        fn canonicalize_path(&self, path: &Path) -> Result<PathBuf, FileIoError> {
            self.inner.canonicalize_path(path)
        }

        fn canonicalize_path_str(&self, path: &str) -> Result<PathBuf, FileIoError> {
            self.inner.canonicalize_path_str(path)
        }

        fn canonicalize(&self, path: &Path) -> Result<FsNode, FileIoError> {
            self.inner.canonicalize(path)
        }

        fn canonicalize_str(&self, path: &str) -> Result<FsNode, FileIoError> {
            self.inner.canonicalize_str(path)
        }

        fn modified_time(&self, path: &Path) -> Result<u64, FileIoError> {
            self.inner.modified_time(path)
        }

        fn change_token(&self, path: &Path) -> Result<Option<String>, FileIoError> {
            // Return a deterministic token so the second scan can exercise the fast path
            // without waiting for filesystem timestamp granularity.
            let _ = path;
            Ok(Some(self.token.lock().unwrap().clone()))
        }

        async fn ensure_file(&self, path: &Path) -> Result<FsNode, FileIoError> {
            self.inner.ensure_file(path).await
        }

        async fn ensure_directory(&self, path: &Path) -> Result<FsNode, FileIoError> {
            self.inner.ensure_directory(path).await
        }
    }

    #[tokio::test]
    async fn remote_profile_defers_full_file_hash_and_skips_unchanged_rescan() -> Result<()> {
        let temp_dir = std::env::temp_dir().join(format!("rune-remote-scan-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir)?;
        let track_path = temp_dir.join("remote-track.flac");
        write_tagged_flac(
            &track_path,
            2,
            &[("TITLE", "Remote Track"), ("ARTIST", "Remote Artist")],
        )?;

        let actor = Uuid::new_v4();
        let db = memory_database(actor).await?;
        let library = open_library(db.clone(), actor, None).await?;
        let store = library.record_store();
        let (counting_fs, counter) = counting_reads();
        let remote_fs = FsIo::from_inner(Arc::new(RemoteProfileIo::new(counting_fs, "etag-v1")));

        assert!(!remote_fs.io_profile().eager_content_hash);
        assert_eq!(remote_fs.io_profile().scan_worker_concurrency, 2);
        assert_eq!(remote_fs.io_profile().scan_read_batch_size, 4);

        // Initial scan reads metadata with deferred hashing.
        scan_audio_library(
            &remote_fs,
            &db,
            "node-remote",
            &temp_dir,
            ScanOptions {
                cleanup: false,
                force: false,
                missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                cancel_token: None,
            },
            |_, _| {},
            &store,
        )
        .await?;

        let files = media_files::Entity::find().all(&db).await?;
        assert_eq!(files.len(), 1);
        let file = &files[0];
        assert!(file.file_hash.is_empty());
        assert_eq!(file.content_hash, None);
        assert_eq!(file.content_size, None);
        assert_eq!(file.change_token.as_deref(), Some("etag-v1"));
        assert!(
            resolved_metadata::batch_contains(&db, &[file.id])
                .await?
                .contains(&file.id)
        );

        let bytes_after_first = counter.bytes_read(&track_path);

        // Second scan must hit incremental fast-path skip without re-reading the file.
        scan_audio_library(
            &remote_fs,
            &db,
            "node-remote",
            &temp_dir,
            ScanOptions {
                cleanup: false,
                force: false,
                missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                cancel_token: None,
            },
            |_, _| {},
            &store,
        )
        .await?;
        assert_eq!(counter.bytes_read(&track_path), bytes_after_first);

        let _ = std::fs::remove_dir_all(&temp_dir);
        db.close().await?;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn remote_track_without_embedded_cover_sets_checked_at_and_avoids_reopen() -> Result<()> {
        let temp_dir = std::env::temp_dir().join(format!("rune-remote-cover-{}", Uuid::new_v4()));
        let bare_dir = temp_dir.join("bare");
        let external_dir = temp_dir.join("with_external");
        std::fs::create_dir_all(&bare_dir)?;
        std::fs::create_dir_all(&external_dir)?;

        let bare_track = bare_dir.join("bare.flac");
        write_tagged_flac(
            &bare_track,
            2,
            &[("TITLE", "Bare Track"), ("ARTIST", "Artist")],
        )?;

        let ext_track = external_dir.join("ext.flac");
        write_tagged_flac(
            &ext_track,
            2,
            &[("TITLE", "External Track"), ("ARTIST", "Artist")],
        )?;
        // Minimal valid 2x2 PNG as external album cover.
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([12, 34, 56])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
        std::fs::write(external_dir.join("cover.png"), png)?;

        let actor = Uuid::new_v4();
        let db = memory_database(actor).await?;
        let library = open_library(db.clone(), actor, None).await?;
        let store = library.record_store();
        let (counting_fs, counter) = counting_reads();
        let remote_fs = FsIo::from_inner(Arc::new(RemoteProfileIo::new(counting_fs, "etag-v1")));

        scan_audio_library(
            &remote_fs,
            &db,
            "node-remote",
            &temp_dir,
            ScanOptions {
                cleanup: false,
                force: false,
                missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                cancel_token: None,
            },
            |_, _| {},
            &store,
        )
        .await?;

        let files = media_files::Entity::find().all(&db).await?;
        assert_eq!(files.len(), 2);
        let bare = files
            .iter()
            .find(|f| f.file_name == "bare.flac")
            .expect("bare.flac indexed");
        let ext = files
            .iter()
            .find(|f| f.file_name == "ext.flac")
            .expect("ext.flac indexed");

        assert!(bare.cover_art_checked_at.is_some());
        assert_eq!(bare.cover_art_uuid, None);
        assert!(ext.cover_art_checked_at.is_some());
        assert!(ext.cover_art_uuid.is_some());

        let bare_bytes_before = counter.bytes_read(&bare_track);
        let ext_bytes_before = counter.bytes_read(&ext_track);

        // scan_cover_arts must treat both tracks as already current and never re-open them.
        use crate::actions::cover_art::scan_cover_arts;
        scan_cover_arts(
            Arc::new(remote_fs),
            &db,
            &temp_dir,
            8,
            |_, _| {},
            None,
            &store,
        )
        .await?;

        assert_eq!(counter.bytes_read(&bare_track), bare_bytes_before);
        assert_eq!(counter.bytes_read(&ext_track), ext_bytes_before);

        let _ = std::fs::remove_dir_all(&temp_dir);
        db.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn remote_change_token_invalidates_analysis_and_unchanged_force_preserves_digests()
    -> Result<()> {
        let temp_dir = std::env::temp_dir().join(format!("rune-remote-inv-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir)?;
        let track_path = temp_dir.join("track.flac");
        write_tagged_flac(&track_path, 2, &[("TITLE", "Track"), ("ARTIST", "Artist")])?;

        let actor = Uuid::new_v4();
        let db = memory_database(actor).await?;
        let library = open_library(db.clone(), actor, None).await?;
        let store = library.record_store();
        let (counting_fs, _) = counting_reads();
        let wrapper = Arc::new(RemoteProfileIo::new(counting_fs, "etag-v1"));
        let token = Arc::clone(&wrapper.token);
        let remote_fs = FsIo::from_inner(wrapper);

        scan_audio_library(
            &remote_fs,
            &db,
            "node-remote",
            &temp_dir,
            ScanOptions {
                cleanup: false,
                force: false,
                missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                cancel_token: None,
            },
            |_, _| {},
            &store,
        )
        .await?;

        let file = media_files::Entity::find()
            .one(&db)
            .await?
            .expect("indexed file");
        let fake_digest = blake3::hash(b"remote-fixture").to_hex().to_string();
        let mut active: media_files::ActiveModel = file.clone().into();
        active.file_hash = ActiveValue::Set("deadbeef".to_owned());
        active.content_hash = ActiveValue::Set(Some(fake_digest.clone()));
        active.content_size = ActiveValue::Set(Some(42));
        active.update(&db).await?;

        media_analysis::Entity::insert(media_analysis::ActiveModel {
            file_id: ActiveValue::Set(file.id),
            analysis_version: ActiveValue::Set(1),
            source_hash: ActiveValue::Set(Some(fake_digest.clone())),
            source_size: ActiveValue::Set(Some(42)),
            ..Default::default()
        })
        .exec(&db)
        .await?;

        media_analysis_semantic_tone::Entity::insert(media_analysis_semantic_tone::ActiveModel {
            file_id: ActiveValue::Set(file.id),
            analysis_version: ActiveValue::Set(4),
            source_hash: ActiveValue::Set(fake_digest.clone()),
            source_size: ActiveValue::Set(42),
            source_uuid: ActiveValue::Set(file.source_uuid.clone()),
            model_sha256: ActiveValue::Set("m".repeat(64)),
            bpm: ActiveValue::Set(120.0),
            bpm_confidence: ActiveValue::Set(0.9),
            feel_hz: ActiveValue::Set(2.0),
            key_id: ActiveValue::Set(0),
            tones_json: ActiveValue::Set("{}".to_owned()),
            channels_json: ActiveValue::Set("{}".to_owned()),
            tags_json: ActiveValue::Set("{}".to_owned()),
            embedding_dim: ActiveValue::Set(0),
            embedding_blob: ActiveValue::Set(Vec::new()),
            updated_at: ActiveValue::Set("2027-01-02T00:00:00Z".to_owned()),
            extraction_mode: ActiveValue::Set("full_285d".to_owned()),
            vocab_version: ActiveValue::Set("v1".to_owned()),
            ..Default::default()
        })
        .exec(&db)
        .await?;

        media_analysis_failures::Entity::insert(media_analysis_failures::ActiveModel {
            file_id: ActiveValue::Set(file.id),
            source_hash: ActiveValue::Set(fake_digest.clone()),
            source_size: ActiveValue::Set(42),
            analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
            error_kind: ActiveValue::Set("decode_error".to_owned()),
            failed_at: ActiveValue::Set("2027-01-02T00:00:00Z".to_owned()),
            ..Default::default()
        })
        .exec(&db)
        .await?;

        // Forced re-scan with unchanged change_token & last_modified must preserve digests and analysis.
        scan_audio_library(
            &remote_fs,
            &db,
            "node-remote",
            &temp_dir,
            ScanOptions {
                cleanup: false,
                force: true,
                missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                cancel_token: None,
            },
            |_, _| {},
            &store,
        )
        .await?;

        let after_force = media_files::Entity::find_by_id(file.id)
            .one(&db)
            .await?
            .expect("file after forced rescan");
        assert_eq!(after_force.file_hash, "deadbeef");
        assert_eq!(
            after_force.content_hash.as_deref(),
            Some(fake_digest.as_str())
        );
        assert_eq!(after_force.content_size, Some(42));
        assert!(
            media_analysis::Entity::find()
                .filter(media_analysis::Column::FileId.eq(file.id))
                .one(&db)
                .await?
                .is_some()
        );
        assert!(
            media_analysis_semantic_tone::Entity::find()
                .filter(media_analysis_semantic_tone::Column::FileId.eq(file.id))
                .one(&db)
                .await?
                .is_some()
        );
        assert!(
            media_analysis_failures::Entity::find()
                .filter(media_analysis_failures::Column::FileId.eq(file.id))
                .one(&db)
                .await?
                .is_some()
        );

        // Changing change_token must invalidate media_analysis, semantic tone, and failure rows.
        *token.lock().unwrap() = "etag-v2".to_owned();
        scan_audio_library(
            &remote_fs,
            &db,
            "node-remote",
            &temp_dir,
            ScanOptions {
                cleanup: false,
                force: false,
                missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                cancel_token: None,
            },
            |_, _| {},
            &store,
        )
        .await?;

        let after_change = media_files::Entity::find_by_id(file.id)
            .one(&db)
            .await?
            .expect("file after token change");
        assert_eq!(after_change.change_token.as_deref(), Some("etag-v2"));
        assert!(after_change.file_hash.is_empty());
        assert_eq!(after_change.content_hash, None);
        assert_eq!(after_change.content_size, None);
        assert!(
            media_analysis::Entity::find()
                .filter(media_analysis::Column::FileId.eq(file.id))
                .one(&db)
                .await?
                .is_none()
        );
        assert!(
            media_analysis_semantic_tone::Entity::find()
                .filter(media_analysis_semantic_tone::Column::FileId.eq(file.id))
                .one(&db)
                .await?
                .is_none()
        );
        assert!(
            media_analysis_failures::Entity::find()
                .filter(media_analysis_failures::Column::FileId.eq(file.id))
                .one(&db)
                .await?
                .is_none()
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
        db.close().await?;
        Ok(())
    }
}
