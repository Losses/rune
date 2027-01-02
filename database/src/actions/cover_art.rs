use crate::actions::file::{get_files_by_ids, hash_file, run_with_verified_content_bytes};
use crate::actions::utils::background_compute_concurrency;
use crate::error::ExpectedError;
use crate::sync::SeaOrmSyncStore;
use crate::sync::accepted as crate_sync_accepted;
use crate::sync::model::{Artwork, BlobRef, Collection, ObjectKey, RuneModel, author_source_on};
use http_request::reqwest;
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use once_cell::sync::Lazy;
use sea_orm::{
    ActiveValue, ColumnTrait, DatabaseConnection, EntityTrait, FromQueryResult, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect,
};
use tokio_util::sync::CancellationToken;

use ::fsio::FsIo;
use ::metadata::cover_art::{CoverArt, extract_cover_art_binary, get_primary_color};
use uuid::Uuid;

use crate::entities::music_metadata::{details as metadata_details, native_audio};
use crate::entities::{media_cover_art, media_files};
use chrono::DateTime;
use chrono::Utc;
use http_request::sync as http_request_sync;
use metadata::cover_art;
use migration::catalog_identity;
use sea_orm::{
    ExprTrait,
    sea_query::{Expr, Query},
};
use std::collections;
use sync_orm::causal_store;
use tokio::task;
use tokio::time as tokio_time;

pub async fn get_magic_cover_art(
    main_db: &DatabaseConnection,
) -> Result<Option<media_cover_art::Model>, sea_orm::DbErr> {
    media_cover_art::Entity::find()
        .filter(media_cover_art::Column::FileHash.eq(String::new()))
        .one(main_db)
        .await
}

pub async fn get_magic_cover_art_id(main_db: &DatabaseConnection) -> Option<i32> {
    let magic_cover_art = get_magic_cover_art(main_db);

    magic_cover_art.await.ok().flatten().map(|s| s.id)
}

pub async fn ensure_magic_cover_art(
    main_db: &DatabaseConnection,
) -> Result<media_cover_art::Model> {
    if let Some(magic_cover_art) = get_magic_cover_art(main_db).await? {
        Ok(magic_cover_art)
    } else {
        // This local placeholder has no portable artwork identity or body.
        let new_magic_cover_art = media_cover_art::ActiveModel {
            id: ActiveValue::NotSet,
            file_hash: ActiveValue::Set(String::new()),
            binary: ActiveValue::Set(Vec::new()),
            primary_color: ActiveValue::Set(Some(0)),
            content_hash: ActiveValue::Set(None),
            content_size: ActiveValue::Set(None),
            local_available: ActiveValue::Set(false),
            source_uuid: ActiveValue::Set("00000000-0000-0000-0000-000000000000".to_owned()),
        };

        let insert_result = media_cover_art::Entity::insert(new_magic_cover_art)
            .exec(main_db)
            .await
            .with_context(|| "Failed to insert the magic cover art")?;

        let inserted_magic_cover_art =
            media_cover_art::Entity::find_by_id(insert_result.last_insert_id)
                .one(main_db)
                .await?
                .with_context(|| "Inserted magic cover art not found")?;

        Ok(inserted_magic_cover_art)
    }
}

pub async fn ensure_magic_cover_art_id(main_db: &DatabaseConnection) -> Result<i32> {
    let magic_cover_art = ensure_magic_cover_art(main_db).await?;
    Ok(magic_cover_art.id)
}

pub static COVER_TEMP_DIR: Lazy<PathBuf> =
    Lazy::new(|| env::temp_dir().join("rune").join("cover_arts"));

/// Minimum interval between `scan_cover_arts` progress callbacks.
const SCAN_PROGRESS_THROTTLE: std::time::Duration = std::time::Duration::from_millis(200);

async fn bake_cover_art_by_cover_arts(
    _fsio: &FsIo,
    cover_arts: Vec<media_cover_art::Model>,
) -> Result<HashMap<i32, String>> {
    // BLAKE3 hashing and disk I/O are blocking; keep them off the Tokio worker.
    task::spawn_blocking(move || bake_cover_arts_to_temp_dir(cover_arts)).await?
}

/// Synchronously bake verified cover art bodies into the temp dir.
/// The file name is the BLAKE3 digest of the bytes, so an existing file whose
/// size matches the body is already baked and never needs to be re-read.
fn bake_cover_arts_to_temp_dir(
    cover_arts: Vec<media_cover_art::Model>,
) -> Result<HashMap<i32, String>> {
    let mut cover_art_id_to_path: HashMap<i32, String> = HashMap::new();

    fs::create_dir_all(&*COVER_TEMP_DIR)?;

    for cover_art in cover_arts.iter() {
        let id: i32 = cover_art.id;
        if !cover_art.local_available || cover_art.binary.is_empty() {
            continue;
        }
        let digest = blake3::hash(&cover_art.binary).to_hex().to_string();
        if catalog_identity::artwork(&digest).to_string() != cover_art.source_uuid
            || cover_art.content_hash.as_deref() != Some(digest.as_str())
            || cover_art.content_size != Some(cover_art.binary.len() as i64)
        {
            continue;
        }
        let path: PathBuf = COVER_TEMP_DIR.join(&digest);
        let expected_len = cover_art.binary.len() as u64;

        let already_baked = fs::metadata(&path)
            .ok()
            .is_some_and(|meta| meta.is_file() && meta.len() > 0 && meta.len() == expected_len);
        if !already_baked {
            write_file_atomically(&path, &cover_art.binary)?;
        }

        cover_art_id_to_path.insert(id, path.to_str().unwrap_or_default().to_string());
    }

    Ok(cover_art_id_to_path)
}

/// Write `bytes` via a unique temp file in the same directory and rename it
/// into place, so concurrent readers never observe a half-written cover file.
pub(crate) fn write_file_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp_path = path.with_file_name(format!(
        "{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("cover"),
        Uuid::new_v4()
    ));
    fs::write(&temp_path, bytes)?;
    match fs::rename(&temp_path, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            // Some platforms refuse to replace an existing destination; a
            // concurrent bake may already have landed the same
            // content-addressed file, which is fine.
            if fs::metadata(path).ok().is_some_and(|meta| {
                meta.is_file() && meta.len() > 0 && meta.len() == bytes.len() as u64
            }) {
                Ok(())
            } else {
                Err(error.into())
            }
        }
    }
}

#[derive(FromQueryResult)]
struct CoverArtBakeMeta {
    id: i32,
    source_uuid: String,
    content_hash: Option<String>,
    content_size: Option<i64>,
    local_available: bool,
}

/// Resolve cached temp-dir paths from lightweight metadata without loading the
/// `binary` BLOB, then fall back to loading `binary` + BLAKE3 verification only
/// for cache-miss rows.
async fn bake_cover_art_by_metadata(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    rows: Vec<CoverArtBakeMeta>,
) -> Result<HashMap<i32, String>> {
    if rows.is_empty() {
        return Ok(HashMap::new());
    }

    let (mut baked, miss_ids) = task::spawn_blocking(move || -> Result<_> {
        fs::create_dir_all(&*COVER_TEMP_DIR)?;
        let mut hits: HashMap<i32, String> = HashMap::new();
        let mut misses: Vec<i32> = Vec::new();

        for row in rows {
            if !row.local_available {
                continue;
            }
            let Some(digest) = row.content_hash.as_deref().filter(|h| !h.is_empty()) else {
                continue;
            };
            let Some(expected_size) = row.content_size.filter(|&size| size > 0) else {
                continue;
            };
            if catalog_identity::artwork(digest).to_string() != row.source_uuid {
                continue;
            }

            let path = COVER_TEMP_DIR.join(digest);
            let already_baked = fs::metadata(&path)
                .ok()
                .is_some_and(|meta| meta.is_file() && meta.len() == expected_size as u64);
            if already_baked {
                hits.insert(row.id, path.to_str().unwrap_or_default().to_string());
            } else {
                misses.push(row.id);
            }
        }

        Ok((hits, misses))
    })
    .await??;

    for chunk in miss_ids.chunks(4) {
        let cover_arts: Vec<media_cover_art::Model> = media_cover_art::Entity::find()
            .filter(media_cover_art::Column::Id.is_in(chunk.iter().copied()))
            .all(main_db)
            .await?;
        let chunk_baked = bake_cover_art_by_cover_arts(fsio, cover_arts).await?;
        baked.extend(chunk_baked);
    }

    Ok(baked)
}

pub async fn bake_cover_art_by_cover_art_ids(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    cover_art_ids: Vec<i32>,
) -> Result<HashMap<i32, String>> {
    if cover_art_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut rows: Vec<CoverArtBakeMeta> = Vec::new();
    for chunk in cover_art_ids.chunks(500) {
        let mut chunk_rows: Vec<CoverArtBakeMeta> = media_cover_art::Entity::find()
            .select_only()
            .columns([
                media_cover_art::Column::Id,
                media_cover_art::Column::SourceUuid,
                media_cover_art::Column::ContentHash,
                media_cover_art::Column::ContentSize,
                media_cover_art::Column::LocalAvailable,
            ])
            .filter(media_cover_art::Column::Id.is_in(chunk.iter().copied()))
            .filter(media_cover_art::Column::LocalAvailable.eq(true))
            .into_model::<CoverArtBakeMeta>()
            .all(main_db)
            .await?;
        rows.append(&mut chunk_rows);
    }

    bake_cover_art_by_metadata(fsio, main_db, rows).await
}

pub async fn bake_cover_art_by_media_files(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    files: &[media_files::Model],
) -> Result<HashMap<i32, String>> {
    let ids: collections::BTreeSet<_> = files
        .iter()
        .filter_map(|file| file.cover_art_uuid.as_deref())
        .collect();
    let mut rows: Vec<CoverArtBakeMeta> = Vec::new();
    for ids in ids.into_iter().collect::<Vec<_>>().chunks(500) {
        let mut chunk_rows: Vec<CoverArtBakeMeta> = media_cover_art::Entity::find()
            .select_only()
            .columns([
                media_cover_art::Column::Id,
                media_cover_art::Column::SourceUuid,
                media_cover_art::Column::ContentHash,
                media_cover_art::Column::ContentSize,
                media_cover_art::Column::LocalAvailable,
            ])
            .filter(media_cover_art::Column::SourceUuid.is_in(ids.iter().copied()))
            .filter(media_cover_art::Column::LocalAvailable.eq(true))
            .into_model::<CoverArtBakeMeta>()
            .all(main_db)
            .await?;
        rows.append(&mut chunk_rows);
    }
    let identity: Vec<_> = rows
        .iter()
        .map(|row| (row.id, row.source_uuid.clone()))
        .collect();
    let baked = bake_cover_art_by_metadata(fsio, main_db, rows).await?;
    let mut paths = HashMap::new();
    for (id, uuid) in identity {
        if let Some(path) = baked.get(&id) {
            paths.insert(uuid, path.clone());
        }
    }
    Ok(files
        .iter()
        .map(|file| {
            let path = file
                .cover_art_uuid
                .as_ref()
                .and_then(|id| paths.get(id))
                .cloned()
                .unwrap_or_default();
            (file.id, path)
        })
        .collect())
}

pub async fn bake_cover_art_by_file_ids(
    fsio: &FsIo,
    main_db: &DatabaseConnection,
    file_ids: Vec<i32>,
) -> Result<HashMap<i32, String>> {
    let files = get_files_by_ids(main_db, &file_ids).await?;

    bake_cover_art_by_media_files(fsio, main_db, &files).await
}

pub fn extract_cover_art_by_file_id(
    fsio: &FsIo,
    lib_path: &Path,
    file: &media_files::Model,
) -> Option<CoverArt> {
    let file_path = Path::new(lib_path)
        .join(file.directory.clone())
        .join(file.file_name.clone());

    // Check if the file actually exists and get its modification time
    if !fsio.exists(&file_path).ok()? {
        return None;
    }

    // If cover_art_id is empty, it means the file has not been checked before
    extract_cover_art_binary(fsio, Some(lib_path), &file_path)
}

/// Batch query to get files with cover art and their update times
/// Inspect local artwork and author only confirmed results in the source transaction.
pub async fn scan_cover_arts<F>(
    fsio: Arc<FsIo>,
    db: &DatabaseConnection,
    root: &Path,
    batch_size: usize,
    progress: F,
    cancel: Option<CancellationToken>,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<usize>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    use sea_orm::QueryOrder;
    anyhow::ensure!(batch_size > 0, "batch size must be positive");
    let total = media_files::Entity::find()
        .filter(media_files::Column::LocalAvailable.eq(true))
        .count(db)
        .await? as usize;
    use futures::{StreamExt, stream};
    let mut cursor = 0;
    let mut processed = 0;
    let mut last_progress_at: Option<std::time::Instant> = None;
    let external_cache = Arc::new(cover_art::ExternalCoverCache::new());
    progress(0, total);
    loop {
        let rows = media_files::Entity::find()
            .filter(media_files::Column::Id.gt(cursor))
            .filter(media_files::Column::LocalAvailable.eq(true))
            .order_by_asc(media_files::Column::Id)
            .limit(batch_size as u64)
            .all(db)
            .await?;
        if rows.is_empty() {
            break;
        }
        cursor = rows.last().unwrap().id;
        let mut work = stream::iter(rows.into_iter().map(|file| {
            let fs = fsio.clone();
            let root = root.to_path_buf();
            let token = cancel.clone();
            let external_cache = Arc::clone(&external_cache);
            async move {
                if token.as_ref().is_some_and(|c| c.is_cancelled()) {
                    return Ok((file, None));
                }
                if artwork_inspection_is_current(&file) {
                    return Ok((file, None));
                }
                let path = root.join(&file.directory).join(&file.file_name);
                let expected = file_reference(&file);
                let inspected = task::spawn_blocking(move || {
                    if let Some(expected) = &expected {
                        run_with_verified_content_bytes(
                            &fs,
                            &path,
                            expected,
                            token.as_ref(),
                            |bytes| {
                                if let Some(bytes) = bytes {
                                    Ok(cover_art::extract_cover_art_from_bytes_checked_with_cache(
                                        &fs,
                                        Some(&root),
                                        &path,
                                        bytes,
                                        &external_cache,
                                    ))
                                } else {
                                    Ok(cover_art::extract_cover_art_binary_checked_with_cache(
                                        &fs,
                                        Some(&root),
                                        &path,
                                        &external_cache,
                                    ))
                                }
                            },
                        )
                        .ok()
                        .flatten()
                    } else {
                        Some(cover_art::extract_cover_art_binary_checked_with_cache(
                            &fs,
                            Some(&root),
                            &path,
                            &external_cache,
                        ))
                    }
                })
                .await?;
                Ok::<_, anyhow::Error>((file, inspected))
            }
        }))
        .buffer_unordered(batch_size.min(background_compute_concurrency()));
        let mut inspected = Vec::new();
        while let Some(result) = work.next().await {
            let (file, inspection) = result?;
            if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                break;
            }
            match inspection {
                Some(Ok(art)) => inspected.push((file, art)),
                Some(Err(error)) => {
                    log::warn!("artwork inspection for {} failed: {error:#}", file.id)
                }
                None => {}
            }
            processed += 1;
            // Throttle progress to at most one callback per interval, but always
            // report the first and the final item.
            let now = std::time::Instant::now();
            if processed == 1
                || processed == total
                || last_progress_at
                    .is_none_or(|last| now.duration_since(last) >= SCAN_PROGRESS_THROTTLE)
            {
                progress(processed, total);
                last_progress_at = Some(now);
            }
        }
        // Cancellation stops further inspection, not the work already confirmed.
        for (id, error) in assign_inspected_batch(db, store, inspected).await? {
            if super::metadata::is_fatal_scan_error(&error) {
                return Err(error);
            }
            log::warn!("artwork assignment for {id} failed: {error:#}");
        }
        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Ok(processed);
        }
    }
    Ok(processed)
}

/// Audio bytes one external-artwork refresh pass may re-hash before yielding.
pub const EXTERNAL_REFRESH_BYTE_BUDGET: u64 = 256 * 1024 * 1024;

/// Revalidate checked folder artwork from the audio scan's existing local filesystem walk.
/// `byte_budget` caps how many audio bytes one pass re-hashes; tracks left over
/// stay stale and are picked up by a later pass.
#[allow(clippy::too_many_arguments)]
pub async fn refresh_checked_external_artwork(
    fsio: &FsIo,
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    root: &Path,
    scanned_directories: collections::HashSet<String>,
    possible_covers: collections::HashSet<PathBuf>,
    cancel: Option<&CancellationToken>,
    byte_budget: u64,
) -> Result<()> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Ok(());
    }
    let fs = fsio.clone();
    let scan_root = root.to_owned();
    let selection_cancel = cancel.cloned();
    // A parent cover may serve several disc directories. Keep one image in
    // memory at a time and apply it to all the directories that selected it.
    let by_cover = task::spawn_blocking(move || {
        group_external_artwork_directories(
            &fs,
            &scan_root,
            scanned_directories,
            &possible_covers,
            selection_cancel.as_ref(),
        )
    })
    .await?;

    let mut spent = 0u64;
    'group: for (path, directories) in by_cover {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            break;
        }
        let fs = fsio.clone();
        let mut body =
            match task::spawn_blocking(move || path.as_ref().map(|path| fs.read(path)).transpose())
                .await?
            {
                Ok(body) => body,
                Err(error) => {
                    log::warn!("Unable to read external artwork: {error:#}");
                    continue;
                }
            };
        let wanted = body.as_ref().map(|body| {
            catalog_identity::artwork(blake3::hash(body).to_hex().as_ref()).to_string()
        });
        let mut art = None;
        for directories in directories.chunks(48) {
            let mut candidates = Vec::new();
            for current in checked_tracks_without_embedded_artwork(db, directories).await? {
                if cancel.is_some_and(CancellationToken::is_cancelled) {
                    return Ok(());
                }
                if !artwork_inspection_is_current(&current) || current.cover_art_uuid == wanted {
                    continue;
                }
                let Some(expected) = file_reference(&current) else {
                    continue;
                };
                candidates.push((current, expected));
            }
            let mut index = 0;
            while index < candidates.len() {
                if cancel.is_some_and(CancellationToken::is_cancelled) {
                    return Ok(());
                }
                // Take a window whose audio bytes fit the remaining budget, always
                // at least one track so a single large file still progresses.
                let mut window = Vec::new();
                let mut window_bytes = 0u64;
                while index < candidates.len() {
                    let cost = candidates[index].1.size;
                    if !window.is_empty() && spent + window_bytes + cost > byte_budget {
                        break;
                    }
                    window.push(candidates[index].clone());
                    window_bytes += cost;
                    index += 1;
                }
                if window.is_empty() {
                    break;
                }
                let verify_fs = fsio.clone();
                let verify_root = root.to_owned();
                let verify_cancel = cancel.cloned();
                let verified = {
                    use futures::{StreamExt, stream};
                    stream::iter(window.into_iter().map(|(current, expected)| {
                        let fs = verify_fs.clone();
                        let path = verify_root
                            .join(&current.directory)
                            .join(&current.file_name);
                        let token = verify_cancel.clone();
                        async move {
                            if token.as_ref().is_some_and(|c| c.is_cancelled()) {
                                return None;
                            }
                            // An artwork edit may outlive the indexed audio. Verify its
                            // bytes before publishing a new assignment for this identity.
                            let matches = task::spawn_blocking(move || {
                                hash_file(&fs, &path).ok().as_ref() == Some(&expected)
                            })
                            .await
                            .ok()?;
                            matches.then_some(current)
                        }
                    }))
                    .buffer_unordered(8)
                    .filter_map(|item| async move { item })
                    .collect::<Vec<_>>()
                    .await
                };
                spent += window_bytes;
                if !verified.is_empty() {
                    if let Some(bytes) = body.take() {
                        match task::spawn_blocking(move || cover_art::cover_from_bytes(bytes))
                            .await?
                        {
                            Ok(decoded) => art = Some(decoded),
                            Err(error) => {
                                log::warn!("Unable to decode external artwork: {error:#}");
                                continue 'group;
                            }
                        }
                    }
                    let items = verified
                        .into_iter()
                        .map(|current| (current, art.clone()))
                        .collect();
                    for (id, error) in assign_inspected_batch(db, store, items).await? {
                        if super::metadata::is_fatal_scan_error(&error) {
                            return Err(error);
                        }
                        log::warn!("artwork assignment for {id} failed: {error:#}");
                    }
                }
                if spent >= byte_budget {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn group_external_artwork_directories(
    fsio: &FsIo,
    root: &Path,
    directories: collections::HashSet<String>,
    possible_covers: &collections::HashSet<PathBuf>,
    cancel: Option<&CancellationToken>,
) -> HashMap<Option<PathBuf>, Vec<String>> {
    let mut locations = HashMap::new();
    let mut groups = HashMap::<_, Vec<_>>::new();
    'directory: for directory in directories {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            break;
        }
        let track_directory = root.join(&directory);
        let mut selected = None;
        for ancestor in track_directory
            .ancestors()
            .take_while(|dir| dir.starts_with(root))
        {
            if !possible_covers.contains(ancestor) {
                continue;
            }
            match locations
                .entry(ancestor.to_owned())
                .or_insert_with(|| cover_art::find_external_cover_in_directory(fsio, ancestor))
            {
                Ok(Some(path)) => {
                    selected = Some(path.clone());
                    break;
                }
                Ok(None) => {}
                Err(error) => {
                    log::warn!("Unable to inspect external artwork in {ancestor:?}: {error:#}");
                    continue 'directory;
                }
            }
        }
        groups.entry(selected).or_default().push(directory);
    }
    groups
}

async fn checked_tracks_without_embedded_artwork(
    db: &DatabaseConnection,
    directories: &[String],
) -> Result<Vec<media_files::Model>> {
    use super::resolved_metadata::CreditScope;
    if directories.is_empty() {
        return Ok(Vec::new());
    }
    let track_id = Expr::col(media_files::Column::Id.as_column_ref());
    let known_audio = Query::select()
        .column(native_audio::Column::FileId)
        .from(native_audio::Entity)
        .and_where(Expr::col(native_audio::Column::FileId.as_column_ref()).eq(track_id.clone()))
        .to_owned();
    // The native audio scope's artwork is embedded. Album and disc details
    // can instead contain resolved sidecars.
    let embedded = Query::select()
        .column(metadata_details::Column::FileId)
        .from(metadata_details::Entity)
        .and_where(Expr::col(metadata_details::Column::FileId.as_column_ref()).eq(track_id))
        .and_where(metadata_details::Column::Scope.eq(CreditScope::Audio as i32))
        .and_where(metadata_details::Column::Artwork.is_not_null())
        .to_owned();
    let mut results = Vec::new();
    for chunk in directories.chunks(500) {
        let mut rows = media_files::Entity::find()
            .filter(media_files::Column::Directory.is_in(chunk.iter().cloned()))
            .filter(media_files::Column::LocalAvailable.eq(true))
            .filter(media_files::Column::CoverArtCheckedAt.is_not_null())
            .filter(Expr::exists(known_audio.clone()))
            .filter(Expr::not_exists(embedded.clone()))
            .all(db)
            .await?;
        results.append(&mut rows);
    }
    Ok(results)
}

fn file_reference(file: &media_files::Model) -> Option<BlobRef> {
    let (digest, size) = (file.content_hash.as_ref()?, file.content_size?);
    Some(BlobRef {
        digest: digest.clone(),
        size: size.try_into().ok()?,
    })
}

fn artwork_inspection_is_current(file: &media_files::Model) -> bool {
    inspection_timestamp_is_current(&file.last_modified, file.cover_art_checked_at.as_deref())
}

fn inspection_timestamp_is_current(modified: &str, checked: Option<&str>) -> bool {
    let Some(checked) = checked.and_then(|s| DateTime::parse_from_rfc3339(s).ok()) else {
        return false;
    };
    let modified = modified
        .parse::<i64>()
        .ok()
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
        .or_else(|| {
            DateTime::parse_from_rfc3339(modified)
                .ok()
                .map(|v| v.to_utc())
        });
    modified.is_some_and(|modified| modified <= checked.to_utc())
}

#[cfg(test)]
mod inspection_timestamp_tests {
    use super::inspection_timestamp_is_current as current;
    #[test]
    fn accepts_current_unix_and_legacy_timestamps_only() {
        let checked = Some("2024-01-01T00:00:00+00:00");
        assert!(current("1704067200", checked));
        assert!(current("2023-12-31T23:59:59Z", checked));
        assert!(!current("1704067201", checked));
        assert!(!current("invalid", checked));
        assert!(!current("9223372036854775807", checked));
        assert!(!current("1704067200", None));
        assert!(!current("1704067200", Some("invalid")));
    }

    #[test]
    fn opendal_modification_time_keeps_cover_inspection_current() {
        assert!(current("1735689600", Some("2025-01-01T00:00:00Z")));
    }
}

/// Returns a map of file_id -> (file_last_modified, cover_art_updated_at)
pub async fn get_files_with_cover_art_timestamps(
    main_db: &DatabaseConnection,
    file_ids: Vec<i32>,
) -> Result<HashMap<i32, (String, String)>> {
    let mut result = HashMap::new();
    for ids in file_ids.chunks(500) {
        let rows: Vec<(i32, String, String)> = media_files::Entity::find()
            .select_only()
            .columns([
                media_files::Column::Id,
                media_files::Column::LastModified,
                media_files::Column::CoverArtCheckedAt,
            ])
            .filter(media_files::Column::Id.is_in(ids.iter().copied()))
            .filter(media_files::Column::CoverArtCheckedAt.is_not_null())
            .into_tuple()
            .all(main_db)
            .await?;
        result.extend(
            rows.into_iter()
                .map(|(id, modified, checked)| (id, (modified, checked))),
        );
    }
    Ok(result)
}

/// Clear a track's artwork assignment and publish the source change atomically.
pub async fn remove_cover_art_by_file_id(
    main_db: &DatabaseConnection,
    store: &crate::sync::SeaOrmSyncStore,
    file_id: i32,
) -> Result<()> {
    use sea_orm::TransactionTrait;
    let tx = main_db.begin().await?;
    store.lock(&tx).await?;
    if let Some(file) = media_files::Entity::find_by_id(file_id).one(&tx).await? {
        let id = file.source_uuid.parse()?;
        let mut active: media_files::ActiveModel = file.into();
        active.cover_art_uuid = ActiveValue::Set(None);
        active.cover_art_checked_at = ActiveValue::Set(None);
        media_files::Entity::update(active).exec(&tx).await?;
        author_source_on(
            &tx,
            store,
            ObjectKey {
                collection: Collection::Tracks,
                id,
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn get_cover_art_id_by_track_id(
    main_db: &DatabaseConnection,
    file_id: i32,
) -> Result<Option<i32>> {
    use sea_orm::{JoinType, RelationTrait};

    Ok(media_cover_art::Entity::find()
        .select_only()
        .column(media_cover_art::Column::Id)
        .join(
            JoinType::InnerJoin,
            media_files::Relation::MediaCoverArt.def().rev(),
        )
        .filter(media_files::Column::Id.eq(file_id))
        .into_tuple::<i32>()
        .one(main_db)
        .await?)
}

pub async fn get_cover_art_by_id(main_db: &DatabaseConnection, id: i32) -> Result<Option<Vec<u8>>> {
    let result = media_cover_art::Entity::find()
        .filter(media_cover_art::Column::Id.eq(id))
        .filter(media_cover_art::Column::LocalAvailable.eq(true))
        .one(main_db)
        .await?;

    match result {
        Some(result) => Ok(Some(result.binary)),
        _none => Ok(None),
    }
}

pub async fn get_primary_color_by_cover_art_id(
    main_db: &DatabaseConnection,
    cover_art_id: i32,
) -> Result<i32> {
    // Step 1: Retrieve only the primary color column without fetching the artwork BLOB.
    let (_, primary_color): (i32, Option<i32>) = media_cover_art::Entity::find_by_id(cover_art_id)
        .select_only()
        .columns([
            media_cover_art::Column::Id,
            media_cover_art::Column::PrimaryColor,
        ])
        .into_tuple()
        .one(main_db)
        .await?
        .ok_or(ExpectedError::NotFound { what: "cover art" })?;

    // Step 2: Return cached primary color when present.
    if let Some(primary_color) = primary_color {
        return Ok(primary_color);
    }

    // Step 3: Fallback to fetching the binary BLOB only when primary color is missing.
    let binary: Vec<u8> = media_cover_art::Entity::find_by_id(cover_art_id)
        .select_only()
        .column(media_cover_art::Column::Binary)
        .into_tuple()
        .one(main_db)
        .await?
        .ok_or(ExpectedError::NotFound { what: "cover art" })?;

    // Reads may compute a missing value but do not author a source change.
    get_primary_color(&binary).ok_or_else(|| anyhow::anyhow!("No primary color found"))
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use crate::sync::SeaOrmSyncStore;
    use migration::catalog_identity;
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{Database, EntityTrait, Set};
    use std::fs;
    use uuid::Uuid;

    #[tokio::test]
    async fn matching_crc_does_not_merge_distinct_bodies() -> anyhow::Result<()> {
        let node = Uuid::new_v4();
        let _ = migration::initialize_node_id(node.to_string());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        for (id, name, hash, source) in [
            (1, "a", "x", "11111111-1111-4111-8111-111111111111"),
            (2, "b", "y", "22222222-2222-4222-8222-222222222222"),
        ] {
            media_files::Entity::insert(media_files::ActiveModel {
                id: Set(id),
                file_name: Set(name.into()),
                directory: Set(String::new()),
                extension: Set("ogg".into()),
                file_hash: Set(hash.into()),
                last_modified: Set("2020".into()),
                sample_rate: Set(44100),
                duration: Set(1.into()),
                source_uuid: Set(source.into()),
                local_available: Set(true),
                ..Default::default()
            })
            .exec(&db)
            .await?;
        }
        let store = SeaOrmSyncStore::create_empty(db.clone(), Uuid::new_v4(), node).await?;
        for (id, data) in [(1, vec![1, 2, 3]), (2, vec![4, 5, 6])] {
            let file = media_files::Entity::find_by_id(id).one(&db).await?.unwrap();
            assign_inspected(
                &db,
                &store,
                &file,
                Some(CoverArt {
                    crc: "collision".into(),
                    data,
                    primary_color: 0,
                }),
            )
            .await?;
        }
        let files = media_files::Entity::find().all(&db).await?;
        assert_ne!(files[0].cover_art_uuid, files[1].cover_art_uuid);
        let artwork = media_cover_art::Entity::find().all(&db).await?;
        let ids = files
            .iter()
            .map(|file| {
                artwork
                    .iter()
                    .find(|art| Some(&art.source_uuid) == file.cover_art_uuid.as_ref())
                    .unwrap()
                    .id
            })
            .collect::<Vec<_>>();
        let baked = bake_cover_art_by_cover_art_ids(&FsIo::new(), &db, ids.clone()).await?;
        assert_ne!(baked[&ids[0]], baked[&ids[1]]);
        assert_eq!(fs::read(&baked[&ids[0]])?, vec![1, 2, 3]);
        assert_eq!(fs::read(&baked[&ids[1]])?, vec![4, 5, 6]);
        for file in files {
            let art = media_cover_art::Entity::find()
                .filter(media_cover_art::Column::SourceUuid.eq(file.cover_art_uuid.unwrap()))
                .one(&db)
                .await?
                .unwrap();
            let digest = blake3::hash(&art.binary).to_hex().to_string();
            assert_eq!(
                art.source_uuid,
                catalog_identity::artwork(&digest).to_string()
            );
        }
        Ok(())
    }
}

pub const MAX_ARTWORK_BYTES: usize = 8 * 1024 * 1024;

/// Check the complete content identity before an artwork body may be stored.
pub fn verify_body(id: Uuid, digest: &str, size: u64, body: &[u8]) -> Result<()> {
    ensure!(
        size > 0 && size <= MAX_ARTWORK_BYTES as u64,
        "invalid artwork size"
    );
    ensure!(body.len() as u64 == size, "artwork size mismatch");
    ensure!(
        digest.len() == 64
            && digest
                .bytes()
                .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v)),
        "invalid artwork digest"
    );
    ensure!(
        blake3::hash(body).to_hex().as_str() == digest,
        "artwork digest mismatch"
    );
    ensure!(
        catalog_identity::artwork(digest) == id,
        "artwork identity mismatch"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use migration::catalog_identity;
    #[test]
    fn rejects_wrong_size_digest_and_identity() {
        let body = b"artwork bytes";
        let digest = blake3::hash(body).to_hex().to_string();
        let id = catalog_identity::artwork(&digest);
        assert!(verify_body(id, &digest, body.len() as u64, body).is_ok());
        assert!(verify_body(id, &digest, body.len() as u64 + 1, body).is_err());
        assert!(verify_body(id, &digest, body.len() as u64, b"corrupt data!").is_err());
        assert!(verify_body(Uuid::new_v4(), &digest, body.len() as u64, body).is_err());
        assert!(verify_body(id, &digest, MAX_ARTWORK_BYTES as u64 + 1, body).is_err());
    }

    #[test]
    fn large_body_gets_scaled_fetch_budget_capped_by_deadline() {
        let now = tokio_time::Instant::now();
        let far = now + std::time::Duration::from_secs(60);
        assert_eq!(
            fetch_limit(8 * 1024 * 1024, now, far),
            now + std::time::Duration::from_secs(8),
            "8 MiB body must get more than the small-body floor"
        );
        assert_eq!(
            fetch_limit(1024, now, far),
            now + std::time::Duration::from_secs(1),
            "small bodies keep the 1 s floor"
        );
        let near = now + std::time::Duration::from_secs(2);
        assert_eq!(
            fetch_limit(8 * 1024 * 1024, now, near),
            near,
            "pass deadline stays the outer bound"
        );
    }
}

/// Store an already-verified body in the primary artwork table within the caller transaction.
///
/// All `ensure!` checks (duplicate identity and collision detection) run before the single SQL
/// write, so any error in `batch_tx` rolls back cleanly with no orphan cover bodies.
async fn attach_verified_body_on(
    tx: &sea_orm::DatabaseTransaction,
    id: Uuid,
    digest: &str,
    size: u64,
    body: Vec<u8>,
    primary_color: Option<i32>,
) -> Result<i32> {
    use crate::entities::media_cover_art;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect, Set};
    type ArtworkMetaRow = (i32, Option<i32>, bool, Option<String>, Option<i64>);
    let rows: Vec<ArtworkMetaRow> = media_cover_art::Entity::find()
        .select_only()
        .columns([
            media_cover_art::Column::Id,
            media_cover_art::Column::PrimaryColor,
            media_cover_art::Column::LocalAvailable,
            media_cover_art::Column::ContentHash,
            media_cover_art::Column::ContentSize,
        ])
        .filter(media_cover_art::Column::SourceUuid.eq(id.to_string()))
        .into_tuple()
        .all(tx)
        .await?;
    ensure!(rows.len() <= 1, "duplicate artwork identity");
    if let Some((row_id, row_primary_color, local_available, content_hash, content_size)) =
        rows.into_iter().next()
    {
        if local_available
            && content_hash.as_deref() == Some(digest)
            && content_size == Some(size as i64)
        {
            if row_primary_color != primary_color {
                use sea_orm::sea_query::Expr;
                media_cover_art::Entity::update_many()
                    .col_expr(
                        media_cover_art::Column::PrimaryColor,
                        Expr::value(primary_color),
                    )
                    .filter(media_cover_art::Column::Id.eq(row_id))
                    .exec(tx)
                    .await?;
            }
            return Ok(row_id);
        }
        let existing_binary: Option<Vec<u8>> = media_cover_art::Entity::find_by_id(row_id)
            .select_only()
            .column(media_cover_art::Column::Binary)
            .into_tuple()
            .one(tx)
            .await?;
        let row_binary = existing_binary.unwrap_or_default();
        if row_binary != body {
            ensure!(
                verify_body(id, digest, size, &row_binary).is_err(),
                "artwork identity collision"
            );
        }
        use sea_orm::sea_query::Expr;
        media_cover_art::Entity::update_many()
            .col_expr(media_cover_art::Column::Binary, Expr::value(body))
            .col_expr(
                media_cover_art::Column::ContentHash,
                Expr::value(Some(digest.to_owned())),
            )
            .col_expr(
                media_cover_art::Column::ContentSize,
                Expr::value(Some(size as i64)),
            )
            .col_expr(media_cover_art::Column::LocalAvailable, Expr::value(true))
            .col_expr(
                media_cover_art::Column::PrimaryColor,
                Expr::value(primary_color),
            )
            .filter(media_cover_art::Column::Id.eq(row_id))
            .exec(tx)
            .await?;
        return Ok(row_id);
    }
    Ok(
        media_cover_art::Entity::insert(media_cover_art::ActiveModel {
            file_hash: Set(format!("blake3:{digest}")),
            binary: Set(body),
            content_hash: Set(Some(digest.to_owned())),
            content_size: Set(Some(size as i64)),
            local_available: Set(true),
            primary_color: Set(primary_color),
            source_uuid: Set(id.to_string()),
            ..Default::default()
        })
        .exec(tx)
        .await?
        .last_insert_id,
    )
}

/// Store a verified body in the primary artwork table within the caller transaction.
pub(crate) async fn attach_body(
    tx: &sea_orm::DatabaseTransaction,
    id: Uuid,
    digest: &str,
    size: u64,
    body: Vec<u8>,
    primary_color: Option<i32>,
) -> Result<i32> {
    verify_body(id, digest, size, &body)?;
    attach_verified_body_on(tx, id, digest, size, body, primary_color).await
}

/// Re-author the collected source rows in one batched pass, ensuring artworks
/// precede the tracks referencing them.
async fn flush_cover_authors_on(
    tx: &sea_orm::DatabaseTransaction,
    store: &crate::sync::SeaOrmSyncStore,
    pending: &[ObjectKey],
) -> Result<()> {
    use crate::sync::model::{PendingAuthor, author_sources_on};
    let items: Vec<PendingAuthor> = pending.iter().cloned().map(PendingAuthor::Source).collect();
    author_sources_on(tx, store, &items).await
}

/// Resolve the inspected file against the row fetched inside the batch transaction.
fn checked_inspection<'a>(
    current_rows: &'a HashMap<i32, media_files::Model>,
    observed: &media_files::Model,
) -> Result<(Uuid, &'a media_files::Model)> {
    let file_id: Uuid = observed.source_uuid.parse()?;
    ensure!(!file_id.is_nil(), "missing file source identity");
    let current = current_rows
        .get(&observed.id)
        .ok_or_else(|| anyhow::anyhow!("inspected file disappeared"))?;
    ensure!(
        current.source_uuid == observed.source_uuid
            && current.directory == observed.directory
            && current.file_name == observed.file_name
            && current.last_modified == observed.last_modified
            && current.content_hash == observed.content_hash
            && current.content_size == observed.content_size
            && current.local_available,
        "file changed during artwork inspection"
    );
    Ok((file_id, current))
}

/// The bound of a single `IN (...)` list used by the batch assignment.
const ASSIGNMENT_ID_CHUNK: usize = 64;

/// Commit a whole chunk of confirmed inspections in one transaction and one lock.
/// Per-file failures are reported to the caller so its error policy stays intact.
async fn assign_inspected_batch(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    items: Vec<(media_files::Model, Option<cover_art::CoverArt>)>,
) -> Result<Vec<(i32, anyhow::Error)>> {
    use sea_orm::TransactionTrait;
    let mut failures = Vec::new();
    if items.is_empty() {
        return Ok(failures);
    }
    // Precompute artwork digests and validate bodies before acquiring the SQLite/sync write lock.
    type PreparedArtwork = (Uuid, String, cover_art::CoverArt);
    let mut prepared: Vec<(media_files::Model, Option<PreparedArtwork>)> =
        Vec::with_capacity(items.len());
    for (observed, art) in items {
        let Some(art) = art else {
            prepared.push((observed, None));
            continue;
        };
        let digest = blake3::hash(&art.data).to_hex().to_string();
        let id = catalog_identity::artwork(&digest);
        let size = art.data.len() as u64;
        if let Err(error) = verify_body(id, &digest, size, &art.data) {
            failures.push((observed.id, error));
            continue;
        }
        prepared.push((observed, Some((id, digest, art))));
    }
    if prepared.is_empty() {
        return Ok(failures);
    }
    let batch_tx = db.begin().await?;
    store.lock(&batch_tx).await?;
    let ids: Vec<i32> = prepared.iter().map(|(file, _)| file.id).collect();
    let mut current_rows = HashMap::new();
    for chunk in ids.chunks(ASSIGNMENT_ID_CHUNK) {
        for row in media_files::Entity::find()
            .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
            .all(&batch_tx)
            .await?
        {
            current_rows.insert(row.id, row);
        }
    }
    let checked_at = Utc::now().to_rfc3339();
    let mut attached_artworks: collections::HashSet<Uuid> = collections::HashSet::new();
    let mut failed_artworks: collections::HashMap<Uuid, String> = collections::HashMap::new();
    let mut pending_artwork_authors: Vec<ObjectKey> = Vec::new();
    let mut pending_track_authors: Vec<ObjectKey> = Vec::new();
    let mut unchanged_none_ids: Vec<i32> = Vec::new();
    let mut cleared_none_ids: Vec<i32> = Vec::new();
    let mut updates_by_cover_uuid: HashMap<String, Vec<i32>> = HashMap::new();

    for (observed, art) in prepared {
        let (file_id, current) = match checked_inspection(&current_rows, &observed) {
            Ok(checked) => checked,
            Err(error) => {
                failures.push((observed.id, error));
                continue;
            }
        };
        // Absence that was already recorded only moves the local check timestamp.
        if art.is_none() && current.cover_art_uuid.is_none() {
            unchanged_none_ids.push(observed.id);
            continue;
        }
        let new_cover_uuid = if let Some((id, digest, art)) = art {
            if let Some(message) = failed_artworks.get(&id) {
                failures.push((observed.id, anyhow::anyhow!("{message}")));
                continue;
            }
            if !attached_artworks.contains(&id) {
                let size = art.data.len() as u64;
                if let Err(error) = attach_verified_body_on(
                    &batch_tx,
                    id,
                    &digest,
                    size,
                    art.data,
                    Some(art.primary_color),
                )
                .await
                {
                    failed_artworks.insert(id, format!("{error:#}"));
                    failures.push((observed.id, error));
                    continue;
                }
                attached_artworks.insert(id);
                pending_artwork_authors.push(ObjectKey {
                    collection: Collection::Artworks,
                    id,
                });
            }
            Some(id.to_string())
        } else {
            None
        };
        if current.cover_art_uuid != new_cover_uuid {
            pending_track_authors.push(ObjectKey {
                collection: Collection::Tracks,
                id: file_id,
            });
        }
        match new_cover_uuid {
            Some(uuid_str) => updates_by_cover_uuid
                .entry(uuid_str)
                .or_default()
                .push(current.id),
            None => cleared_none_ids.push(current.id),
        }
    }

    for (uuid_str, file_ids) in updates_by_cover_uuid {
        for chunk in file_ids.chunks(ASSIGNMENT_ID_CHUNK) {
            media_files::Entity::update_many()
                .col_expr(
                    media_files::Column::CoverArtUuid,
                    Expr::value(Some(uuid_str.clone())),
                )
                .col_expr(
                    media_files::Column::CoverArtCheckedAt,
                    Expr::value(Some(checked_at.clone())),
                )
                .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
                .exec(&batch_tx)
                .await?;
        }
    }
    for chunk in cleared_none_ids.chunks(ASSIGNMENT_ID_CHUNK) {
        media_files::Entity::update_many()
            .col_expr(
                media_files::Column::CoverArtUuid,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                media_files::Column::CoverArtCheckedAt,
                Expr::value(Some(checked_at.clone())),
            )
            .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
            .exec(&batch_tx)
            .await?;
    }
    for chunk in unchanged_none_ids.chunks(ASSIGNMENT_ID_CHUNK) {
        media_files::Entity::update_many()
            .col_expr(
                media_files::Column::CoverArtCheckedAt,
                Expr::value(Some(checked_at.clone())),
            )
            .filter(media_files::Column::Id.is_in(chunk.iter().copied()))
            .exec(&batch_tx)
            .await?;
    }
    pending_artwork_authors.extend(pending_track_authors);
    flush_cover_authors_on(&batch_tx, store, &pending_artwork_authors).await?;
    batch_tx.commit().await?;
    Ok(failures)
}

/// Commit a successful artwork inspection and its assignments together.
/// `None` must be supplied only after the caller has confirmed absence.
pub async fn assign_inspected(
    db: &sea_orm::DatabaseConnection,
    store: &crate::sync::SeaOrmSyncStore,
    observed: &media_files::Model,
    art: Option<cover_art::CoverArt>,
) -> Result<()> {
    let failures = assign_inspected_batch(db, store, vec![(observed.clone(), art)]).await?;
    match failures.into_iter().next() {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

/// Return whether the local body fails the accepted artwork's identity cheaply.
/// Only decision columns are read; full body verification is deferred to
/// [BodyIntegritySweep] so the steady state never reads or hashes stored bytes.
pub async fn artwork_body_needed(
    db: &DatabaseConnection,
    id: Uuid,
    expected: &Artwork,
) -> Result<bool> {
    let body = expected.body()?;
    let local = media_cover_art::Entity::find()
        .select_only()
        .column(media_cover_art::Column::LocalAvailable)
        .column(media_cover_art::Column::ContentHash)
        .column(media_cover_art::Column::ContentSize)
        .column_as(Expr::cust("length(\"binary\")"), "body_len")
        .filter(media_cover_art::Column::SourceUuid.eq(id.to_string()))
        .into_tuple::<(bool, Option<String>, Option<i64>, i64)>()
        .one(db)
        .await?;
    Ok(local.is_none_or(|(available, hash, size, body_len)| {
        !available
            || hash.as_deref() != Some(body.digest.as_str())
            || size != Some(body.size as i64)
            || body_len != body.size as i64
    }))
}

/// Rotating full-body artwork verification, bounded per pass by bytes read.
/// The cursor is stored in the caller's state across passes and wraps at the
/// end of the table; a restart simply begins again at the first row.
#[derive(Default)]
pub struct BodyIntegritySweep {
    after: Option<i32>,
}

/// Outcome of one bounded integrity pass.
pub struct BodyIntegrityStep {
    /// Bodies fully re-verified in this pass.
    pub verified: usize,
    /// Identities whose stored body failed verification and were marked unavailable.
    pub failed: Vec<Uuid>,
}

impl BodyIntegritySweep {
    /// Verify stored bodies in primary-key order until the byte budget is spent.
    /// At least one row is verified per pass so a single large body still progresses.
    pub async fn step(
        &mut self,
        db: &DatabaseConnection,
        byte_budget: u64,
    ) -> Result<BodyIntegrityStep> {
        let mut query = media_cover_art::Entity::find()
            .select_only()
            .column(media_cover_art::Column::Id)
            .column(media_cover_art::Column::SourceUuid)
            .column(media_cover_art::Column::ContentHash)
            .column(media_cover_art::Column::ContentSize)
            .column_as(Expr::cust("length(\"binary\")"), "body_len")
            .filter(media_cover_art::Column::LocalAvailable.eq(true))
            .filter(media_cover_art::Column::ContentHash.is_not_null())
            .order_by_asc(media_cover_art::Column::Id)
            .limit(64);
        if let Some(after) = self.after {
            query = query.filter(media_cover_art::Column::Id.gt(after));
        }
        let rows = query
            .into_tuple::<(i32, String, Option<String>, Option<i64>, i64)>()
            .all(db)
            .await?;
        let mut step = BodyIntegrityStep {
            verified: 0,
            failed: Vec::new(),
        };
        if rows.is_empty() {
            self.after = None;
            return Ok(step);
        }
        let mut spent = 0u64;
        let mut candidates = Vec::new();
        for (row_id, source_uuid, hash, size, body_len) in rows {
            if !candidates.is_empty() && spent + Ord::max(body_len, 0) as u64 > byte_budget {
                break;
            }
            self.after = Some(row_id);
            spent += Ord::max(body_len, 0) as u64;
            let Ok(id) = source_uuid.parse::<Uuid>() else {
                continue;
            };
            let (Some(hash), Some(size)) = (hash, size) else {
                continue;
            };
            candidates.push((row_id, id, hash, size));
        }

        if candidates.is_empty() {
            return Ok(step);
        }

        let candidate_ids: Vec<i32> = candidates.iter().map(|(row_id, ..)| *row_id).collect();
        let mut binaries: HashMap<i32, Vec<u8>> = media_cover_art::Entity::find()
            .select_only()
            .column(media_cover_art::Column::Id)
            .column(media_cover_art::Column::Binary)
            .filter(media_cover_art::Column::Id.is_in(candidate_ids))
            .into_tuple::<(i32, Vec<u8>)>()
            .all(db)
            .await?
            .into_iter()
            .collect();

        let to_verify: Vec<(i32, Uuid, String, i64, Vec<u8>)> = candidates
            .into_iter()
            .filter_map(|(row_id, id, hash, size)| {
                let binary = binaries.remove(&row_id)?;
                Some((row_id, id, hash, size, binary))
            })
            .collect();
        step.verified = to_verify.len();

        let failed_rows = tokio::task::spawn_blocking(move || {
            let mut failed = Vec::new();
            for (row_id, id, hash, size, binary) in to_verify {
                if verify_body(id, &hash, size as u64, &binary).is_err() {
                    failed.push((row_id, id));
                }
            }
            failed
        })
        .await
        .context("Cover art body verification worker panicked")?;

        if !failed_rows.is_empty() {
            let failed_row_ids: Vec<i32> = failed_rows.iter().map(|(row_id, _)| *row_id).collect();
            media_cover_art::Entity::update_many()
                .col_expr(media_cover_art::Column::LocalAvailable, Expr::value(false))
                .col_expr(
                    media_cover_art::Column::Binary,
                    Expr::value(Vec::<u8>::new()),
                )
                .filter(media_cover_art::Column::Id.is_in(failed_row_ids))
                .exec(db)
                .await?;
            step.failed = failed_rows.into_iter().map(|(_, id)| id).collect();
        }
        Ok(step)
    }
}

/// Attach received bytes only while the accepted assignment still matches.
/// The caller completes external I/O before entering this transaction.
pub async fn attach_received_body(
    db: &DatabaseConnection,
    store: &crate::sync::SeaOrmSyncStore,
    id: Uuid,
    expected: &Artwork,
    bytes: Vec<u8>,
) -> Result<()> {
    use crate::sync::{
        accepted::AcceptedState,
        model::{Collection, ObjectKey, Payload},
    };
    use sea_orm::TransactionTrait;
    let body = expected.body()?;
    verify_body(id, &body.digest, body.size, &bytes)?;
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let current = AcceptedState::new(&tx, store)
        .get(&ObjectKey {
            collection: Collection::Artworks,
            id,
        })
        .await?;
    ensure!(
        current
            .as_ref()
            .is_some_and(|record| record.value == Some(Payload::Artwork(expected.clone()))),
        "artwork assignment changed during fetch"
    );
    attach_verified_body_on(
        &tx,
        id,
        &body.digest,
        body.size,
        bytes,
        expected.primary_color,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Read a bounded page of accepted artwork assignments, then release the read transaction.
pub async fn artwork_candidates(
    db: &DatabaseConnection,
    store: &crate::sync::SeaOrmSyncStore,
    cursor: Option<Uuid>,
) -> Result<causal_store::ProjectedPage<RuneModel>> {
    use sea_orm::TransactionTrait;
    let tx = db.begin().await?;
    let page = crate_sync_accepted::AcceptedState::new(&tx, store)
        .page(
            Collection::Artworks,
            cursor,
            sync::PageLimits {
                max_scanned: 256,
                max_bytes: 4 * 1024 * 1024,
            },
        )
        .await?;
    tx.commit().await?;
    Ok(page)
}

#[cfg(test)]
mod received_body_tests {
    use super::*;
    use crate::sync::{
        LibrarySyncStore,
        model::{Artwork, Collection, ObjectKey, Payload},
    };
    use migration::catalog_identity;
    use sea_orm::{Database, sea_query::Expr};

    #[tokio::test]
    async fn attachment_rechecks_assignment_and_repairs_local_availability() -> Result<()> {
        let db = Database::connect("sqlite::memory:").await?;
        let actor = Uuid::new_v4();
        migration::up_with_actor(&db, Some(&actor.to_string()), None).await?;
        let library = LibrarySyncStore::open(db.clone(), actor, None).await?;
        let bytes = b"verified artwork bytes".to_vec();
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let id = catalog_identity::artwork(&digest);
        let key = ObjectKey {
            collection: Collection::Artworks,
            id,
        };
        let expected = Artwork {
            digest,
            size: bytes.len() as i64,
            primary_color: Some(1),
        };
        library
            .write_local(key.clone(), Some(Payload::Artwork(expected.clone())))
            .await?;
        let store = library.record_store();
        assert!(artwork_body_needed(&db, id, &expected).await?);
        let changed = Artwork {
            primary_color: Some(2),
            ..expected.clone()
        };
        library
            .write_local(key.clone(), Some(Payload::Artwork(changed.clone())))
            .await?;
        let head = library.head().await?;
        assert!(
            attach_received_body(&db, &store, id, &expected, bytes.clone())
                .await
                .is_err()
        );
        let row = media_cover_art::Entity::find().one(&db).await?.unwrap();
        assert!(!row.local_available);
        assert!(row.binary.is_empty());
        assert_eq!(row.primary_color, Some(2));
        attach_received_body(&db, &store, id, &changed, bytes.clone()).await?;
        assert!(!artwork_body_needed(&db, id, &changed).await?);
        media_cover_art::Entity::update_many()
            .col_expr(media_cover_art::Column::LocalAvailable, Expr::value(false))
            .filter(media_cover_art::Column::SourceUuid.eq(id.to_string()))
            .exec(&db)
            .await?;
        assert!(artwork_body_needed(&db, id, &changed).await?);
        attach_received_body(&db, &store, id, &changed, bytes).await?;
        assert!(!artwork_body_needed(&db, id, &changed).await?);
        assert_eq!(
            library.head().await?,
            head,
            "body attachment does not author metadata"
        );
        library.write_local(key, None).await?;
        assert!(
            attach_received_body(
                &db,
                &store,
                id,
                &changed,
                b"verified artwork bytes".to_vec()
            )
            .await
            .is_err()
        );
        assert!(media_cover_art::Entity::find().one(&db).await?.is_none());
        Ok(())
    }
}

async fn load_local_artwork_metadata(
    db: &DatabaseConnection,
    records: &[(Uuid, Artwork)],
) -> Result<HashMap<String, (bool, Option<String>, Option<i64>, i64)>> {
    use sea_orm::{
        ConnectionTrait,
        sea_query::{Alias, Func},
    };
    if records.is_empty() {
        return Ok(HashMap::new());
    }
    let uuids: Vec<String> = records.iter().map(|(id, _)| id.to_string()).collect();
    let query = Query::select()
        .columns(
            [
                "source_uuid",
                "local_available",
                "content_hash",
                "content_size",
            ]
            .map(Alias::new),
        )
        .expr_as(
            Func::cust(Alias::new("length")).arg(Expr::col(Alias::new("binary"))),
            Alias::new("binary_len"),
        )
        .from(Alias::new("media_cover_art"))
        .and_where(Expr::col(Alias::new("source_uuid")).is_in(uuids))
        .to_owned();
    let rows = db.query_all(&query).await?;
    let mut local_map: HashMap<String, (bool, Option<String>, Option<i64>, i64)> =
        HashMap::with_capacity(rows.len());
    for row in rows {
        let source_uuid: String = row.try_get_by_index(0)?;
        let local_available: bool = row.try_get_by_index(1)?;
        let content_hash: Option<String> = row.try_get_by_index(2)?;
        let content_size: Option<i64> = row.try_get_by_index(3)?;
        let binary_len: i64 = row.try_get_by_index(4)?;
        local_map.insert(
            source_uuid,
            (local_available, content_hash, content_size, binary_len),
        );
    }
    Ok(local_map)
}

async fn attach_verified_batch(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    batch: Vec<(Uuid, Artwork, Vec<u8>)>,
) -> Result<(usize, usize)> {
    use crate::sync::{
        accepted::AcceptedState,
        model::{Collection, ObjectKey, Payload},
    };
    use sea_orm::TransactionTrait;
    if batch.is_empty() {
        return Ok((0, 0));
    }
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let mut attached = 0usize;
    let mut pending = 0usize;
    for (id, expected, bytes) in batch {
        let body = match expected.body() {
            Ok(body) => body,
            Err(error) => {
                log::warn!("artwork {id} remains pending: {error:#}");
                pending += 1;
                continue;
            }
        };
        let current = AcceptedState::new(&tx, store)
            .get(&ObjectKey {
                collection: Collection::Artworks,
                id,
            })
            .await?;
        if !current
            .as_ref()
            .is_some_and(|record| record.value == Some(Payload::Artwork(expected.clone())))
        {
            log::warn!("artwork {id} assignment changed during fetch");
            pending += 1;
            continue;
        }
        match attach_verified_body_on(
            &tx,
            id,
            &body.digest,
            body.size,
            bytes,
            expected.primary_color,
        )
        .await
        {
            Ok(_) => attached += 1,
            Err(error) => {
                log::warn!("artwork {id} remains pending: {error:#}");
                pending += 1;
            }
        }
    }
    tx.commit().await?;
    Ok((attached, pending))
}

fn fetch_item_budget(size: i64, now: tokio_time::Instant) -> tokio_time::Instant {
    let bytes = Ord::max(size, 0) as u64;
    let secs = Ord::max(bytes.div_ceil(1024 * 1024), 1);
    now + std::time::Duration::from_secs(secs)
}

/// Per-artwork fetch budget, capped by the outer pass deadline.
/// Assumes at least 1 MiB/s from a LAN or Tailscale peer; small bodies keep a 1 s floor.
fn fetch_limit(
    size: i64,
    now: tokio_time::Instant,
    deadline: tokio_time::Instant,
) -> tokio_time::Instant {
    deadline.min(fetch_item_budget(size, now))
}

/// Fetch missing verified artwork bodies concurrently with batched commits and per-item isolation.
/// Steady-state presence is decided from identity columns and byte length alone; full-body
/// verification is handled in the background by [BodyIntegritySweep].
pub async fn fetch_missing(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    server: &str,
    client: &reqwest::Client,
    cursor: &mut http_request_sync::PageCursor,
    deadline: tokio_time::Instant,
) -> Result<(usize, usize)> {
    use crate::sync::model::Payload;
    use futures::stream::{self, StreamExt};
    use std::mem;
    use tokio::time::Instant;

    const CONCURRENCY: usize = 8;
    const COMMIT_BATCH_ITEMS: usize = 32;
    const COMMIT_BATCH_BYTES: usize = 8 * 1024 * 1024;

    let mut total_attached = 0usize;
    let mut total_pending = 0usize;
    let server_base = server.trim_end_matches('/');

    while !cursor.is_complete() && Instant::now() < deadline {
        let previous = cursor.after();
        let page = artwork_candidates(db, store, previous).await?;
        let records: Vec<(Uuid, Artwork)> = page
            .records
            .into_iter()
            .filter_map(|record| match record.value {
                Some(Payload::Artwork(artwork)) => Some((record.key.id, artwork)),
                _ => None,
            })
            .collect();
        let local_map = load_local_artwork_metadata(db, &records).await?;
        let missing: Vec<(Uuid, Artwork)> = records
            .into_iter()
            .filter(|(id, artwork)| {
                let Ok(body) = artwork.body() else {
                    return true;
                };
                !local_map.get(&id.to_string()).is_some_and(
                    |(local_available, content_hash, content_size, binary_len)| {
                        *local_available
                            && content_hash.as_deref() == Some(body.digest.as_str())
                            && *content_size == Some(body.size as i64)
                            && *binary_len == body.size as i64
                    },
                )
            })
            .collect();
        let mut stopped_early = false;

        for chunk in missing.chunks(COMMIT_BATCH_ITEMS) {
            if Instant::now() >= deadline {
                total_pending += 1;
                stopped_early = true;
                break;
            }
            let mut results = stream::iter(chunk.iter().cloned().enumerate())
                .map(|(pos, (id, artwork))| {
                    let client = client.clone();
                    let url = format!("{server_base}/sync/artworks/{id}");
                    async move {
                        let now = Instant::now();
                        if now >= deadline {
                            return (
                                pos,
                                id,
                                artwork,
                                false,
                                Err(anyhow::anyhow!("artwork deadline reached")),
                            );
                        }
                        let own_budget = fetch_item_budget(artwork.size, now);
                        let limit = fetch_limit(artwork.size, now, deadline);
                        let timed = tokio_time::timeout_at(limit, async {
                            let body = artwork.body()?;
                            let bytes =
                                http_request_sync::fetch_bounded(&client, &url, body.size, limit)
                                    .await?;
                            if bytes.len() >= 64 * 1024 {
                                let digest = body.digest.clone();
                                let size = body.size;
                                let bytes = task::spawn_blocking(move || {
                                    verify_body(id, &digest, size, &bytes)?;
                                    Ok::<_, anyhow::Error>(bytes)
                                })
                                .await
                                .map_err(|error| {
                                    anyhow::anyhow!("artwork verify task failed: {error}")
                                })??;
                                Ok::<_, anyhow::Error>(bytes)
                            } else {
                                verify_body(id, &body.digest, body.size, &bytes)?;
                                Ok::<_, anyhow::Error>(bytes)
                            }
                        })
                        .await;
                        let (attempt_completed, outcome) = match timed {
                            Ok(Ok(bytes)) => (true, Ok(bytes)),
                            Ok(Err(error)) => {
                                let cut_by_deadline =
                                    own_budget > deadline && Instant::now() >= deadline;
                                (!cut_by_deadline, Err(error))
                            }
                            Err(_) => {
                                // Items that exhausted their own per-item budget before the outer
                                // deadline are handled failures; items cut short by the outer
                                // deadline remain retryable on the next pass.
                                let cut_by_deadline = own_budget > deadline;
                                (
                                    !cut_by_deadline,
                                    Err(anyhow::anyhow!("artwork request timed out")),
                                )
                            }
                        };
                        (pos, id, artwork, attempt_completed, outcome)
                    }
                })
                .buffer_unordered(CONCURRENCY);

            let mut ready = Vec::new();
            let mut ready_bytes = 0usize;
            let mut completed = vec![false; chunk.len()];
            let mut any_incomplete = false;
            while let Some((pos, id, artwork, attempt_completed, outcome)) = results.next().await {
                if attempt_completed {
                    completed[pos] = true;
                } else {
                    any_incomplete = true;
                }
                match outcome {
                    Ok(bytes) => {
                        ready_bytes += bytes.len();
                        ready.push((id, artwork, bytes));
                        if ready.len() >= COMMIT_BATCH_ITEMS || ready_bytes >= COMMIT_BATCH_BYTES {
                            let (attached, pending) =
                                attach_verified_batch(db, store, mem::take(&mut ready)).await?;
                            total_attached += attached;
                            total_pending += pending;
                            ready_bytes = 0;
                        }
                    }
                    Err(error) => {
                        if error.chain().any(|cause| {
                            cause.downcast_ref::<reqwest::Error>().is_some_and(|error| {
                                error.status() == Some(reqwest::StatusCode::UNAUTHORIZED)
                            })
                        }) {
                            if !ready.is_empty() {
                                let _ = attach_verified_batch(db, store, ready).await?;
                            }
                            return Err(error);
                        }
                        total_pending += 1;
                        log::warn!("artwork {id} remains pending: {error:#}");
                    }
                }
            }
            if !ready.is_empty() {
                let (attached, pending) = attach_verified_batch(db, store, ready).await?;
                total_attached += attached;
                total_pending += pending;
            }
            // Checkpoint the contiguous prefix of completed attempts (including handled
            // per-item failures even when no body attached) so consistently failing early
            // items cannot stall later artwork, while keeping unstarted or deadline-cutoff
            // items retryable.
            let contiguous_done = completed.iter().take_while(|&&done| done).count();
            if contiguous_done > 0 {
                cursor.advance(Some(chunk[contiguous_done - 1].0), false);
            }
            if any_incomplete || contiguous_done < chunk.len() || Instant::now() >= deadline {
                stopped_early = true;
                break;
            }
        }

        if stopped_early {
            break;
        }
        if page.done {
            cursor.advance(page.next, true);
        } else {
            ensure!(
                page.next != previous && page.next.is_some(),
                "artwork page made no progress"
            );
            cursor.advance(page.next, false);
        }
    }

    Ok((total_attached, total_pending))
}

#[cfg(test)]
mod bake_cache_tests {
    use super::*;
    use crate::connection::initialize_db;
    use sea_orm::{ActiveModelTrait, Database, Set};

    #[tokio::test]
    async fn bake_cover_art_cache_hit_skips_blob_read_and_hash() -> Result<()> {
        let db = Database::connect("sqlite::memory:").await?;
        initialize_db(&db, "cover-art-bake-cache-test").await?;
        let fsio = FsIo::new();

        // Unique payload per test run so concurrent runs do not collide in COVER_TEMP_DIR.
        let body = format!("cover-art-cache-hit-test-{}", Uuid::new_v4()).into_bytes();
        let digest = blake3::hash(&body).to_hex().to_string();
        let source_uuid = catalog_identity::artwork(&digest).to_string();
        let expected_path = COVER_TEMP_DIR.join(&digest);
        let _ = fs::remove_file(&expected_path);

        let inserted = media_cover_art::ActiveModel {
            id: ActiveValue::NotSet,
            file_hash: Set(format!("file-hash-{digest}")),
            binary: Set(body.clone()),
            primary_color: Set(Some(0x112233)),
            content_hash: Set(Some(digest.clone())),
            content_size: Set(Some(body.len() as i64)),
            local_available: Set(true),
            source_uuid: Set(source_uuid.clone()),
        }
        .insert(&db)
        .await?;

        // First call is a cache miss: fetches binary, verifies BLAKE3, and writes file.
        let first = bake_cover_art_by_cover_art_ids(&fsio, &db, vec![inserted.id]).await?;
        let expected_str = expected_path.to_string_lossy().to_string();
        assert_eq!(first.get(&inserted.id), Some(&expected_str));
        assert_eq!(fs::read(&expected_path)?, body);

        // Corrupt the DB binary column while leaving lightweight metadata intact.
        // If the cache-hit path loaded binary and re-hashed it, verification would fail
        // and the row would be omitted.
        let mut active: media_cover_art::ActiveModel = inserted.clone().into();
        active.binary = Set(Vec::new());
        active.update(&db).await?;

        let by_ids_hit = bake_cover_art_by_cover_art_ids(&fsio, &db, vec![inserted.id]).await?;
        assert_eq!(by_ids_hit.get(&inserted.id), Some(&expected_str));

        let dummy_file = media_files::Model {
            id: 42,
            file_name: "track.flac".to_owned(),
            directory: "album".to_owned(),
            extension: "flac".to_owned(),
            file_hash: "dummy".to_owned(),
            last_modified: "0".to_owned(),
            change_token: None,
            cover_art_uuid: Some(source_uuid.clone()),
            cover_art_checked_at: None,
            sample_rate: 44100,
            duration: sea_orm::prelude::Decimal::from(120),
            local_available: true,
            content_hash: None,
            content_size: None,
            source_uuid: "track-uuid-42".to_owned(),
        };
        let by_files_hit = bake_cover_art_by_media_files(&fsio, &db, &[dummy_file]).await?;
        assert_eq!(by_files_hit.get(&42), Some(&expected_str));

        // Removing the cached file triggers a cache miss; restoring binary re-bakes it.
        fs::remove_file(&expected_path)?;
        let mut restore: media_cover_art::ActiveModel = inserted.clone().into();
        restore.binary = Set(body.clone());
        restore.update(&db).await?;

        let rebaked = bake_cover_art_by_cover_art_ids(&fsio, &db, vec![inserted.id]).await?;
        assert_eq!(rebaked.get(&inserted.id), Some(&expected_str));
        assert_eq!(fs::read(&expected_path)?, body);

        let _ = fs::remove_file(&expected_path);
        Ok(())
    }

    #[tokio::test]
    async fn body_integrity_sweep_step_batches_and_marks_corrupted_rows() -> Result<()> {
        let db = Database::connect("sqlite::memory:").await?;
        initialize_db(&db, "cover-art-integrity-sweep-test").await?;

        let valid_body = format!("valid-cover-{}", Uuid::new_v4()).into_bytes();
        let valid_digest = blake3::hash(&valid_body).to_hex().to_string();
        let valid_row = media_cover_art::ActiveModel {
            id: ActiveValue::NotSet,
            file_hash: Set(format!("fh-valid-{valid_digest}")),
            binary: Set(valid_body.clone()),
            primary_color: Set(Some(0x112233)),
            content_hash: Set(Some(valid_digest.clone())),
            content_size: Set(Some(valid_body.len() as i64)),
            local_available: Set(true),
            source_uuid: Set(catalog_identity::artwork(&valid_digest).to_string()),
        }
        .insert(&db)
        .await?;

        let expected_body = format!("corrupt-cover-{}", Uuid::new_v4()).into_bytes();
        let expected_digest = blake3::hash(&expected_body).to_hex().to_string();
        let corrupt_row = media_cover_art::ActiveModel {
            id: ActiveValue::NotSet,
            file_hash: Set(format!("fh-corrupt-{expected_digest}")),
            binary: Set(b"tampered-bytes".to_vec()),
            primary_color: Set(Some(0x445566)),
            content_hash: Set(Some(expected_digest.clone())),
            content_size: Set(Some(expected_body.len() as i64)),
            local_available: Set(true),
            source_uuid: Set(catalog_identity::artwork(&expected_digest).to_string()),
        }
        .insert(&db)
        .await?;

        let mut sweep = BodyIntegritySweep::default();
        let outcome = sweep.step(&db, 1024).await?;
        assert_eq!(outcome.verified, 2);
        assert_eq!(
            outcome.failed,
            vec![Uuid::parse_str(&corrupt_row.source_uuid)?]
        );

        let valid_after = media_cover_art::Entity::find_by_id(valid_row.id)
            .one(&db)
            .await?
            .unwrap();
        let corrupt_after = media_cover_art::Entity::find_by_id(corrupt_row.id)
            .one(&db)
            .await?
            .unwrap();
        assert!(valid_after.local_available);
        assert!(!corrupt_after.local_available);

        Ok(())
    }
}
