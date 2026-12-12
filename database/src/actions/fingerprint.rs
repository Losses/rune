mod candidates;
mod source;

use crate::actions::file::hash_file;
use crate::sync::model::{BlobRef, MAX_PORTABLE_FINGERPRINT_BYTES};
use migration::catalog_identity;
pub use source::{
    ComputedFingerprint, SourceStatus, assign_computed_fingerprint, assign_duplicate_mark,
    current_fingerprint, default_similarity_configuration, fingerprint_status, similarity_status,
    unavailable_fingerprints, unavailable_similarities,
};
use tokio::task;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use fsio::FsIo;
use log::info;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, SelectExt,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use tag_editor::music_brainz::fingerprint::calc_fingerprint;
pub use tag_editor::music_brainz::fingerprint::{Configuration, Segment};

use crate::entities::{
    media_file_fingerprint, media_files,
    prelude::{MediaFileFingerprint, MediaFiles},
};

fn compute_single_fingerprint(
    fsio: &FsIo,
    lib_path: &Path,
    file: &media_files::Model,
    config: &Configuration,
    cancel_token: Option<CancellationToken>,
) -> Result<(Vec<u32>, Duration)> {
    let file_path = lib_path.join(&file.directory).join(&file.file_name);

    info!("Computing fingerprint for: {}", file.file_name);

    if let Some(token) = &cancel_token
        && token.is_cancelled()
    {
        return Err(anyhow!("Operation cancelled"));
    }

    anyhow::ensure!(
        file.local_available,
        "fingerprint source is not locally available"
    );
    let expected = match (&file.content_hash, file.content_size) {
        (Some(hash), Some(size)) if size >= 0 => BlobRef {
            digest: hash.clone(),
            size: size as u64,
        },
        _ => bail!("fingerprint source has no verified content identity"),
    };
    anyhow::ensure!(
        hash_file(fsio, &file_path)? == expected,
        "fingerprint source changed before computation"
    );
    let result = calc_fingerprint(fsio, &file_path, config)
        .with_context(|| format!("compute fingerprint for: {}", file_path.display()))?;
    anyhow::ensure!(
        hash_file(fsio, &file_path)? == expected,
        "fingerprint source changed during computation"
    );
    Ok(result)
}

pub async fn has_fingerprint(main_db: &DatabaseConnection, file_id: i32) -> Result<bool> {
    let Some(file) = MediaFiles::find_by_id(file_id).one(main_db).await? else {
        return Ok(false);
    };
    Ok(media_file_fingerprint::Entity::find()
        .filter(media_file_fingerprint::Column::TrackUuid.eq(file.source_uuid))
        .exists(main_db)
        .await?)
}

pub async fn get_fingerprint_count(main_db: &DatabaseConnection) -> Result<u64> {
    Ok(media_file_fingerprint::Entity::find()
        .count(main_db)
        .await?)
}

pub fn bytes_to_u32s(bytes: Vec<u8>) -> Result<Vec<u32>> {
    if !bytes.len().is_multiple_of(4) {
        bail!("The length of the input byte vector must be a multiple of 4.".to_string());
    }

    let mut u32s = Vec::new();
    for chunk in bytes.chunks(4) {
        // Use try_into to convert the byte slice to a [u8; 4] array
        let byte_array: [u8; 4] = match chunk.try_into() {
            Ok(arr) => arr,
            Err(_) => {
                // Theoretically, chunks_exact guarantees a length of 4, so this error should not occur
                bail!("Internal error: byte chunk is not 4 bytes.".to_string());
            }
        };

        // Create u32 from little-endian byte array
        let u32_value = u32::from_le_bytes(byte_array);
        u32s.push(u32_value);
    }

    Ok(u32s)
}

// Function to get all duplicated files
pub async fn get_duplicate_files<C: ConnectionTrait>(db: &C) -> Result<Vec<media_files::Model>> {
    Ok(collect_duplicate_files(db, None)
        .await?
        .into_iter()
        .map(|(file, _)| file)
        .collect())
}

const FINGERPRINT_CHUNK_SIZE: usize = 500;

/// Batch-load the supported current fingerprint row for each file in `files`,
/// preserving the exact identity and duplicate-row checks of [`current_fingerprint`].
async fn batch_current_fingerprints<C: ConnectionTrait>(
    db: &C,
    files: &[media_files::Model],
) -> Result<HashMap<String, media_file_fingerprint::Model>> {
    if files.is_empty() {
        return Ok(HashMap::new());
    }

    let mut expected_pairs: Vec<(&str, String)> = Vec::with_capacity(files.len());
    let mut unique_fp_uuids: Vec<String> = Vec::with_capacity(files.len());
    let mut seen_fp_uuids: HashSet<String> = HashSet::with_capacity(files.len());

    for file in files {
        let file_id: Uuid = file.source_uuid.parse()?;
        let fp_uuid = catalog_identity::fingerprint(
            file_id,
            Some("chromaprint"),
            Some("rusty-chromaprint-0.3.0/default"),
            Some(1),
        )
        .to_string();
        if seen_fp_uuids.insert(fp_uuid.clone()) {
            unique_fp_uuids.push(fp_uuid.clone());
        }
        expected_pairs.push((file.source_uuid.as_str(), fp_uuid));
    }

    let mut by_fp_uuid: HashMap<String, media_file_fingerprint::Model> =
        HashMap::with_capacity(unique_fp_uuids.len());
    for chunk in unique_fp_uuids.chunks(FINGERPRINT_CHUNK_SIZE) {
        let rows = media_file_fingerprint::Entity::find()
            .filter(media_file_fingerprint::Column::SourceUuid.is_in(chunk.iter().cloned()))
            .all(db)
            .await?;
        for row in rows {
            anyhow::ensure!(
                by_fp_uuid.insert(row.source_uuid.clone(), row).is_none(),
                "duplicate current fingerprint identity"
            );
        }
    }

    let mut by_track_uuid: HashMap<String, media_file_fingerprint::Model> =
        HashMap::with_capacity(by_fp_uuid.len());
    for (track_uuid, fp_uuid) in expected_pairs {
        if let Some(row) = by_fp_uuid.get(&fp_uuid) {
            anyhow::ensure!(
                row.track_uuid == track_uuid,
                "fingerprint identity points to different file"
            );
            by_track_uuid
                .entry(track_uuid.to_owned())
                .or_insert_with(|| row.clone());
        }
    }

    Ok(by_track_uuid)
}

/// Files whose verified fingerprint is marked as a duplicate, with the hash of that fingerprint.
async fn collect_duplicate_files<C: ConnectionTrait>(
    db: &C,
    cancel_token: Option<&CancellationToken>,
) -> Result<Vec<(media_files::Model, blake3::Hash)>> {
    let files = MediaFiles::find().all(db).await?;
    let mut duplicates = Vec::new();
    for chunk in files.chunks(FINGERPRINT_CHUNK_SIZE) {
        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            break;
        }
        let fps = batch_current_fingerprints(db, chunk).await?;
        for file in chunk {
            if cancel_token.is_some_and(CancellationToken::is_cancelled) {
                return Ok(duplicates);
            }
            if let Some(row) = fps.get(&file.source_uuid)
                && row.is_duplicated == 1
                && fingerprint_status(row, file) == SourceStatus::Verified
            {
                duplicates.push((file.clone(), blake3::hash(&row.fingerprint)));
            }
        }
    }
    Ok(duplicates)
}

// Function to reset duplicate marks
/// Compute new fingerprints and commit their source rows with assignments.
pub async fn compute_file_fingerprints<F>(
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
    anyhow::ensure!(batch_size > 0, "batch size must be positive");
    let query = MediaFiles::find().filter(media_files::Column::LocalAvailable.eq(true));
    let total = query.clone().count(db).await? as usize;
    let mut cursor = 0;
    let mut processed = 0;
    loop {
        let rows = query
            .clone()
            .filter(media_files::Column::Id.gt(cursor))
            .order_by_asc(media_files::Column::Id)
            .limit(batch_size as u64)
            .all(db)
            .await?;
        if rows.is_empty() {
            break;
        }
        for file in rows {
            cursor = file.id;
            if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                return Ok(processed);
            }
            if let Some(current) = current_fingerprint(db, &file).await?
                && fingerprint_status(&current, &file) == SourceStatus::Verified
            {
                processed += 1;
                progress(processed, total);
                continue;
            }
            let path_for_hash = root.join(&file.directory).join(&file.file_name);
            let expected = match (&file.content_hash, file.content_size) {
                (Some(hash), Some(size)) if size >= 0 => BlobRef {
                    digest: hash.clone(),
                    size: size as u64,
                },
                _ => {
                    log::warn!("fingerprint source identity unavailable: {}", file.id);
                    processed += 1;
                    progress(processed, total);
                    continue;
                }
            };
            let pre_hash = {
                let fs = fsio.clone();
                let hash_path = path_for_hash.clone();
                task::spawn_blocking(move || hash_file(fs.as_ref(), &hash_path).ok())
                    .await
                    .ok()
                    .flatten()
            };
            if pre_hash.as_ref() != Some(&expected) {
                log::warn!(
                    "fingerprint source content changed before computation: {}",
                    file.id
                );
                processed += 1;
                progress(processed, total);
                continue;
            }
            let fs = fsio.clone();
            let path = root.to_path_buf();
            let observed = file.clone();
            let token = cancel.clone();
            let result = task::spawn_blocking(move || {
                compute_single_fingerprint(
                    fs.as_ref(),
                    &path,
                    &observed,
                    &Configuration::default(),
                    token,
                )
            })
            .await;
            let result = match result {
                Ok(result) => result,
                Err(error) => {
                    log::warn!(
                        "Fingerprint computation failed for {}: {error}",
                        file.file_name
                    );
                    processed += 1;
                    progress(processed, total);
                    continue;
                }
            };
            match result {
                Ok((fingerprint, _)) => {
                    if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                        return Ok(processed);
                    }
                    let post_hash = {
                        let fs = fsio.clone();
                        let hash_path = path_for_hash.clone();
                        task::spawn_blocking(move || hash_file(fs.as_ref(), &hash_path).ok())
                            .await
                            .ok()
                            .flatten()
                    };
                    if post_hash.as_ref() != Some(&expected) {
                        log::warn!(
                            "fingerprint source content changed during computation: {}",
                            file.id
                        );
                        processed += 1;
                        progress(processed, total);
                        continue;
                    }
                    let bytes: Vec<u8> =
                        fingerprint.into_iter().flat_map(u32::to_le_bytes).collect();
                    if let Err(error) = assign_computed_fingerprint(
                        db,
                        store,
                        &file,
                        ComputedFingerprint {
                            algorithm: "chromaprint".into(),
                            configuration: "rusty-chromaprint-0.3.0/default".into(),
                            format_version: 1,
                            bytes,
                            is_duplicated: 0,
                        },
                    )
                    .await
                    {
                        return Err(error)
                            .with_context(|| format!("assign fingerprint for {}", file.file_name));
                    }
                }
                Err(error) => {
                    log::warn!("Fingerprint computation failed for {}: {error:#}", file.id)
                }
            }
            processed += 1;
            progress(processed, total);
        }
    }
    Ok(processed)
}

/// A track whose verified fingerprint took part in a comparison.
#[derive(Debug, Clone)]
struct ComparedTrack {
    source_uuid: String,
    fingerprint: blake3::Hash,
}

/// Tracks whose fingerprints matched at one similarity threshold, grouped by connected matches.
#[derive(Debug, Default)]
pub struct DuplicateGroups {
    /// Every track that took part in the comparison.
    tracks: Vec<ComparedTrack>,
    /// Indices into `tracks`.
    groups: Vec<Vec<usize>>,
}

/// Group the tracks whose verified fingerprints match at `threshold`, without writing anything.
///
/// Every track with a verified fingerprint takes part, whether or not its file is available
/// locally. A fingerprint whose bytes are not a whole number of items is skipped. Pairs whose
/// fingerprint lengths cannot reach the threshold, or that share too few fingerprint values, are
/// not matched. At a threshold at or below 0 every such track joins one group. Returns `None` when
/// cancelled.
pub async fn compare_fingerprints<F>(
    db: &DatabaseConnection,
    threshold: f32,
    progress: F,
    cancel_token: Option<&CancellationToken>,
) -> Result<Option<DuplicateGroups>>
where
    F: Fn(usize, usize) + Send + 'static,
{
    let files = MediaFiles::find()
        .order_by_asc(media_files::Column::SourceUuid)
        .all(db)
        .await?;
    let mut tracks = Vec::new();
    let mut fingerprints = Vec::new();
    for chunk in files.chunks(FINGERPRINT_CHUNK_SIZE) {
        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            return Ok(None);
        }
        let mut fps = batch_current_fingerprints(db, chunk).await?;
        for file in chunk {
            if cancel_token.is_some_and(CancellationToken::is_cancelled) {
                return Ok(None);
            }
            let Some(row) = fps.remove(&file.source_uuid) else {
                continue;
            };
            if fingerprint_status(&row, file) != SourceStatus::Verified {
                continue;
            }
            let hash = blake3::hash(&row.fingerprint);
            let values = match bytes_to_u32s(row.fingerprint) {
                Ok(values) => values,
                Err(error) => {
                    log::warn!(
                        "Skipping the fingerprint of {} in comparison: {error}",
                        file.id
                    );
                    continue;
                }
            };
            tracks.push(ComparedTrack {
                source_uuid: file.source_uuid.clone(),
                fingerprint: hash,
            });
            fingerprints.push(values);
        }
    }
    let token = cancel_token.cloned();
    let groups = task::spawn_blocking(move || {
        let cancelled = || token.as_ref().is_some_and(CancellationToken::is_cancelled);
        candidates::duplicate_groups(
            &fingerprints,
            threshold,
            &Configuration::default(),
            &cancelled,
            &progress,
        )
    })
    .await??;
    Ok(groups.map(|groups| DuplicateGroups { tracks, groups }))
}

/// The files of `group` if each still has the verified fingerprint it was compared with.
///
/// Returns `None` for a changed group and when cancelled; the caller tells them apart by checking
/// cancellation again.
async fn unchanged_group_files<C: ConnectionTrait>(
    db: &C,
    tracks: &[ComparedTrack],
    group: &[usize],
    cancel_token: Option<&CancellationToken>,
) -> Result<Option<Vec<media_files::Model>>> {
    if cancel_token.is_some_and(CancellationToken::is_cancelled) {
        return Ok(None);
    }
    if group.is_empty() {
        return Ok(Some(Vec::new()));
    }

    let mut unique_uuids: Vec<String> = Vec::with_capacity(group.len());
    let mut seen_uuids: HashSet<&str> = HashSet::with_capacity(group.len());
    for &index in group {
        let uuid = tracks[index].source_uuid.as_str();
        if seen_uuids.insert(uuid) {
            unique_uuids.push(uuid.to_owned());
        }
    }

    let mut files_by_uuid: HashMap<String, media_files::Model> =
        HashMap::with_capacity(unique_uuids.len());
    for chunk in unique_uuids.chunks(FINGERPRINT_CHUNK_SIZE) {
        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            return Ok(None);
        }
        let rows = MediaFiles::find()
            .filter(media_files::Column::SourceUuid.is_in(chunk.iter().cloned()))
            .all(db)
            .await?;
        for file in rows {
            files_by_uuid.insert(file.source_uuid.clone(), file);
        }
    }

    let mut files = Vec::with_capacity(group.len());
    for &index in group {
        let Some(file) = files_by_uuid.get(&tracks[index].source_uuid) else {
            return Ok(None);
        };
        files.push(file.clone());
    }

    if cancel_token.is_some_and(CancellationToken::is_cancelled) {
        return Ok(None);
    }

    let fps = batch_current_fingerprints(db, &files).await?;
    for (&index, file) in group.iter().zip(&files) {
        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            return Ok(None);
        }
        let track = &tracks[index];
        let Some(row) = fps.get(&file.source_uuid) else {
            return Ok(None);
        };
        if fingerprint_status(row, file) != SourceStatus::Verified
            || blake3::hash(&row.fingerprint) != track.fingerprint
        {
            return Ok(None);
        }
    }

    Ok(Some(files))
}

/// Replace shared duplicate marks with `groups`, keeping the highest sample rate in each group.
///
/// Runs in one transaction under the store lock. A group containing a track whose fingerprint
/// changed since the comparison is not marked. A previous mark is cleared only on a fingerprint
/// that took part in the comparison, so a track synced or changed since then keeps its mark.
/// Returns the number of marked tracks, or 0 when cancelled, in which case the previous marks
/// stay in place.
pub async fn mark_duplicate_files<F>(
    db: &DatabaseConnection,
    groups: &DuplicateGroups,
    progress: F,
    cancel_token: Option<&CancellationToken>,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<usize>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    use sea_orm::TransactionTrait;
    let cancelled = || cancel_token.is_some_and(CancellationToken::is_cancelled);
    if cancelled() {
        return Ok(0);
    }
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let total = groups.groups.len();
    let mut marks = HashMap::new();
    for (index, group) in groups.groups.iter().enumerate() {
        let files = unchanged_group_files(&tx, &groups.tracks, group, cancel_token).await?;
        if cancelled() {
            tx.rollback().await?;
            return Ok(0);
        }
        if let Some(files) = files {
            let mut identities = HashSet::new();
            for file in &files {
                let id = Uuid::parse_str(&file.source_uuid)?;
                anyhow::ensure!(
                    !id.is_nil() && identities.insert(id),
                    "ambiguous source identities in duplicate group"
                );
            }
            let keep = files
                .iter()
                .max_by(|a, b| {
                    a.sample_rate
                        .cmp(&b.sample_rate)
                        .then_with(|| b.source_uuid.cmp(&a.source_uuid))
                })
                .context("empty duplicate group")?
                .id;
            for file in files {
                marks.insert(file.id, i32::from(file.id != keep));
            }
        }
        progress(index + 1, total);
    }
    if cancelled() {
        tx.rollback().await?;
        return Ok(0);
    }
    let compared: HashMap<&str, blake3::Hash> = groups
        .tracks
        .iter()
        .map(|track| (track.source_uuid.as_str(), track.fingerprint))
        .collect();
    let previous = collect_duplicate_files(&tx, cancel_token).await?;
    let clear = previous
        .into_iter()
        .filter(|(file, fingerprint)| {
            !marks.contains_key(&file.id)
                && compared.get(file.source_uuid.as_str()) == Some(fingerprint)
        })
        .map(|(file, _)| (file.id, 0));
    let changes = clear.chain(marks.iter().map(|(&file_id, &mark)| (file_id, mark)));
    for (file_id, mark) in changes.take_while(|_| !cancelled()) {
        source::assign_duplicate_mark_on(&tx, store, file_id, mark).await?;
    }
    if cancelled() {
        tx.rollback().await?;
        return Ok(0);
    }
    tx.commit().await?;
    Ok(marks.values().filter(|&&mark| mark == 1).count())
}

/// Reset shared duplicate marks using source-row assignments.
pub async fn reset_duplicate_marks<F>(
    db: &DatabaseConnection,
    progress: F,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<usize>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    use crate::sync::model::{Collection, ObjectKey, author_source_on};
    use sea_orm::TransactionTrait;
    const BATCH_SIZE: u64 = 64;
    let total = MediaFileFingerprint::find()
        .filter(media_file_fingerprint::Column::IsDuplicated.eq(1))
        .count(db)
        .await? as usize;
    progress(0, total);
    let mut reset = 0;
    let mut cursor = 0;
    loop {
        let tx = db.begin().await?;
        store.lock(&tx).await?;
        let rows = MediaFileFingerprint::find()
            .filter(media_file_fingerprint::Column::IsDuplicated.eq(1))
            .filter(media_file_fingerprint::Column::Id.gt(cursor))
            .order_by_asc(media_file_fingerprint::Column::Id)
            .limit(BATCH_SIZE)
            .all(&tx)
            .await?;
        if rows.is_empty() {
            tx.commit().await?;
            break;
        }
        for row in &rows {
            let file_id = Uuid::parse_str(&row.track_uuid)?;
            let id = Uuid::parse_str(&row.source_uuid)?;
            anyhow::ensure!(
                id == catalog_identity::fingerprint(
                    file_id,
                    row.algorithm.as_deref(),
                    row.configuration.as_deref(),
                    row.format_version
                ),
                "fingerprint source identity requires correction"
            );
            let mut update: media_file_fingerprint::ActiveModel = row.clone().into();
            update.is_duplicated = ActiveValue::Set(0);
            update.update(&tx).await?;
            if row.fingerprint.len() > MAX_PORTABLE_FINGERPRINT_BYTES {
                log::debug!("keeping oversized fingerprint local for {}", row.track_uuid);
                continue;
            }
            author_source_on(
                &tx,
                store,
                ObjectKey {
                    collection: Collection::Fingerprints,
                    id,
                },
            )
            .await?;
        }
        cursor = rows.last().unwrap().id;
        tx.commit().await?;
        reset += rows.len();
        progress(reset, total);
    }
    Ok(reset)
}
