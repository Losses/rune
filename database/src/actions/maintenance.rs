//! Library catalog maintenance: a pipeline of discrete cleanup passes.
//!
//! Each pass is a self-contained function returning its own count or outcome;
//! append future legacy-data cleanup passes to [`run_database_maintenance`]
//! and extend [`DatabaseMaintenanceReport`] with their results.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use metadata::cover_art::{COVER_ART_REENCODE_BYTES, get_primary_color, normalize_cover_art_bytes};
use metadata::model::MetadataProvenance;
use migration::catalog_identity;
use rayon::prelude::*;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, TransactionTrait,
    sea_query::{Alias, BinOper, Condition, Expr},
};
use sync_orm::{causal_candidates, causal_compaction, causal_gc, causal_leases};
use uuid::Uuid;

use crate::actions::collection::CollectionQueryType;
use crate::actions::cover_art::attach_body;
use crate::actions::resolved_metadata::encode_provenance;
use crate::actions::resolved_metadata::lifecycle::{BrowseKind, allocate_handle};
use crate::actions::resolved_metadata::synced::TAG_LIMIT;
use crate::actions::search::replace_catalog_terms;
use crate::actions::utils::background_compute_pool;
use crate::entities::music_metadata::{album_summaries, browse_handles};
use crate::entities::{media_cover_art, media_files, search_index, source_tags};
use crate::sync::SeaOrmSyncStore;
use crate::sync::model::{
    Collection, MetadataTag, ObjectKey, PendingAuthor, RuneModel, author_sources_on,
    track_search_texts,
};

/// Outcome of one maintenance run over the open library's catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseMaintenanceReport {
    pub covers_normalized: u64,
    pub provenance_slimmed: u64,
    pub candidates_compressed: u64,
    pub tracks_reindexed: u64,
    pub albums_reindexed: u64,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub vacuumed: bool,
}

/// Cover rows re-encoded per locked transaction. Kept small so the decoded
/// images of one batch never all sit in memory at once.
const COVER_BATCH_SIZE: u64 = 16;
/// Detail rows slimmed per transaction.
const PROVENANCE_BATCH_SIZE: u64 = 256;
/// Bounded compaction steps committed together while draining sync history.
const COMPACTION_STEPS_PER_TX: usize = 32;
/// Manifest GC steps committed together; each step reclaims at most one manifest.
const GC_STEPS_PER_TX: usize = 128;
/// Legacy candidate bodies compressed per locked transaction.
const CANDIDATE_COMPRESS_BATCH: u64 = 256;
/// Source rows visited per batch while backfilling catalog search documents.
const SEARCH_BACKFILL_BATCH: u64 = 256;

/// Run every maintenance pass in order and report what each one changed.
pub async fn run_database_maintenance(
    main_db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
) -> Result<DatabaseMaintenanceReport> {
    checkpoint_wal(main_db).await;
    let bytes_before = catalog_file_size(main_db).await;

    let covers_normalized = normalize_oversized_covers(main_db, store).await?;
    let provenance_slimmed = slim_legacy_provenance(main_db).await?;
    // Re-keying covers retires their old sync candidates and journal events;
    // those rows must be deleted before VACUUM or their pages stay allocated.
    compact_sync_history(main_db, store).await?;
    // Shrink the surviving legacy candidate bodies before VACUUM so the
    // reclaimed pages are actually released to the filesystem.
    let candidates_compressed = compress_legacy_candidates(main_db, store).await?;
    let (tracks_reindexed, albums_reindexed) = index_catalog_metadata(main_db).await?;
    let vacuumed = reclaim_space(main_db).await?;

    checkpoint_wal(main_db).await;
    let bytes_after = catalog_file_size(main_db).await;
    Ok(DatabaseMaintenanceReport {
        covers_normalized,
        provenance_slimmed,
        candidates_compressed,
        tracks_reindexed,
        albums_reindexed,
        bytes_before,
        bytes_after,
        vacuumed,
    })
}

/// Re-encode cover art bodies above the storage threshold, keeping the
/// artwork sync identities coherent with the new bytes.
async fn normalize_oversized_covers(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
) -> Result<u64> {
    // Rows attached by this run (fresh identities for the re-encoded bytes)
    // must not re-enter the scan: a body that shrinks but stays above the
    // threshold would otherwise be re-keyed again and again, re-authoring
    // every referencing track on each pass.
    let max_id = media_cover_art::Entity::find()
        .select_only()
        .column_as(media_cover_art::Column::Id.max(), "max_id")
        .into_tuple::<Option<i32>>()
        .one(db)
        .await?
        .flatten();
    let Some(max_id) = max_id else {
        return Ok(0);
    };
    let mut normalized = 0u64;
    let mut last_id = i32::MIN;
    loop {
        let rows = media_cover_art::Entity::find()
            .filter(media_cover_art::Column::Id.gt(last_id))
            .filter(media_cover_art::Column::Id.lte(max_id))
            .filter(Expr::cust_with_values(
                "LENGTH(binary) > ?",
                [COVER_ART_REENCODE_BYTES as i64],
            ))
            .order_by_asc(media_cover_art::Column::Id)
            .limit(COVER_BATCH_SIZE)
            .all(db)
            .await?;
        let Some(last) = rows.last() else { break };
        last_id = last.id;

        // Image decoding and re-encoding stay off the async workers, spread
        // over the shared background compute pool so peak decoded-image
        // memory stays bounded. A row whose bytes do not decode is skipped,
        // not fatal to the whole run.
        let prepared = tokio::task::spawn_blocking(move || {
            background_compute_pool().install(|| {
                rows.into_par_iter()
                    .filter_map(|mut row| {
                        let original_len = row.binary.len();
                        let binary = std::mem::take(&mut row.binary);
                        match normalize_cover_art_bytes(binary) {
                            Ok(bytes) if bytes.len() < original_len => {
                                // Resizing to 1024px does not meaningfully move
                                // the dominant color; keep the stored one.
                                let primary_color =
                                    row.primary_color.or_else(|| get_primary_color(&bytes));
                                Some((row, bytes, primary_color))
                            }
                            Ok(_) => None,
                            Err(error) => {
                                log::warn!("Skipping cover art row {}: {error:#}", row.id);
                                None
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            })
        })
        .await
        .context("cover art normalization task failed")?;
        if prepared.is_empty() {
            continue;
        }
        normalized += apply_normalized_covers(db, store, prepared).await?;
    }
    Ok(normalized)
}

/// Commit one batch of re-encoded covers.
///
/// A published artwork's identity is the UUIDv5 of its BLAKE3 digest, so new
/// bytes mean a new identity: attach the new artwork, repoint every track
/// referencing the old one, retire the old row, and author all three changes
/// in one locked transaction. Rows the sync source filter already excludes
/// (no digest or no identity) only shrink their local body.
async fn apply_normalized_covers(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    prepared: Vec<(media_cover_art::Model, Vec<u8>, Option<i32>)>,
) -> Result<u64> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    // media_files has no index on cover_art_uuid: resolve every referencing
    // track of the batch with one scan, then repoint by primary key.
    let rekeyed: Vec<String> = prepared
        .iter()
        .filter(|(row, _, _)| {
            row.content_hash.is_some()
                && row.source_uuid.parse::<Uuid>().is_ok_and(|id| !id.is_nil())
        })
        .map(|(row, _, _)| row.source_uuid.clone())
        .collect();
    let mut referencing: HashMap<String, Vec<(i32, Uuid)>> = HashMap::new();
    if !rekeyed.is_empty() {
        let files = media_files::Entity::find()
            .select_only()
            .columns([
                media_files::Column::Id,
                media_files::Column::SourceUuid,
                media_files::Column::CoverArtUuid,
            ])
            .filter(media_files::Column::CoverArtUuid.is_in(rekeyed))
            .into_tuple::<(i32, String, Option<String>)>()
            .all(&tx)
            .await?;
        for (id, source_uuid, cover_uuid) in files {
            let Some(cover_uuid) = cover_uuid else {
                continue;
            };
            referencing
                .entry(cover_uuid)
                .or_default()
                .push((id, source_uuid.parse()?));
        }
    }
    let mut pending: Vec<PendingAuthor> = Vec::new();
    let mut count = 0u64;
    for (row, bytes, primary_color) in prepared {
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let size = bytes.len() as u64;
        let identity = Uuid::parse_str(&row.source_uuid)
            .ok()
            .filter(|id| !id.is_nil());
        match (row.content_hash.is_some(), identity) {
            (true, Some(old_id)) => {
                let new_id = catalog_identity::artwork(&digest);
                attach_body(&tx, new_id, &digest, size, bytes, primary_color).await?;
                if let Some(files) = referencing.remove(&row.source_uuid) {
                    for chunk in files.chunks(500) {
                        media_files::Entity::update_many()
                            .col_expr(
                                media_files::Column::CoverArtUuid,
                                Expr::value(new_id.to_string()),
                            )
                            .filter(media_files::Column::Id.is_in(chunk.iter().map(|(id, _)| *id)))
                            .exec(&tx)
                            .await?;
                    }
                    for (_, track_id) in files {
                        pending.push(PendingAuthor::Source(ObjectKey {
                            collection: Collection::Tracks,
                            id: track_id,
                        }));
                    }
                }
                media_cover_art::Entity::delete_by_id(row.id)
                    .exec(&tx)
                    .await?;
                pending.push(PendingAuthor::Source(ObjectKey {
                    collection: Collection::Artworks,
                    id: new_id,
                }));
                pending.push(PendingAuthor::Remove(ObjectKey {
                    collection: Collection::Artworks,
                    id: old_id,
                }));
            }
            _ => {
                let mut update = media_cover_art::Entity::update_many()
                    .col_expr(media_cover_art::Column::Binary, Expr::value(bytes))
                    .filter(media_cover_art::Column::Id.eq(row.id));
                if row.content_hash.is_some() {
                    // Keep the digest describing the body even while the row
                    // stays excluded from sync by its missing identity.
                    update = update
                        .col_expr(
                            media_cover_art::Column::ContentHash,
                            Expr::value(Some(digest)),
                        )
                        .col_expr(
                            media_cover_art::Column::ContentSize,
                            Expr::value(Some(size as i64)),
                        );
                }
                update.exec(&tx).await?;
            }
        }
        count += 1;
    }
    author_sources_on(&tx, store, &pending).await?;
    tx.commit().await?;
    Ok(count)
}

/// Rewrite legacy verbose provenance in `music_metadata_details` to the slim
/// form the current writer stores: only the DISC `title` evidence, without
/// file paths. Rows left with no detail at all are removed, matching the
/// writer's invariant that a detail row carries at least one field.
async fn slim_legacy_provenance(db: &DatabaseConnection) -> Result<u64> {
    use crate::entities::music_metadata::details;
    let mut slimmed = 0u64;
    let mut last: Option<(i32, i32)> = None;
    loop {
        let mut query = details::Entity::find()
            .filter(details::Column::Provenance.is_not_null())
            .order_by_asc(details::Column::FileId)
            .order_by_asc(details::Column::Scope)
            .limit(PROVENANCE_BATCH_SIZE);
        if let Some((file_id, scope)) = last {
            query = query.filter(
                Condition::any()
                    .add(details::Column::FileId.gt(file_id))
                    .add(
                        Condition::all()
                            .add(details::Column::FileId.eq(file_id))
                            .add(details::Column::Scope.gt(scope)),
                    ),
            );
        }
        // Only the key and the provenance text are needed; the artwork/links
        // emptiness check happens in SQL on the delete path.
        let rows = query
            .select_only()
            .columns([
                details::Column::FileId,
                details::Column::Scope,
                details::Column::Provenance,
            ])
            .into_tuple::<(i32, i32, Option<String>)>()
            .all(db)
            .await?;
        let Some((last_file, last_scope, _)) = rows.last() else {
            break;
        };
        last = Some((*last_file, *last_scope));

        let tx = db.begin().await?;
        for (file_id, scope, provenance) in rows {
            let Some(stored) = provenance.as_deref() else {
                continue;
            };
            let parsed = match serde_json::from_str::<MetadataProvenance>(stored) {
                Ok(parsed) => parsed,
                Err(error) => {
                    log::warn!("Skipping provenance of file {file_id} scope {scope}: {error:#}");
                    continue;
                }
            };
            let rewritten = encode_provenance(scope, &Some(parsed))?;
            if rewritten.as_deref() == Some(stored) {
                continue;
            }
            let key = Condition::all()
                .add(details::Column::FileId.eq(file_id))
                .add(details::Column::Scope.eq(scope));
            if rewritten.is_none() {
                let deleted = details::Entity::delete_many()
                    .filter(key.clone())
                    .filter(details::Column::Artwork.is_null())
                    .filter(details::Column::Links.is_null())
                    .exec(&tx)
                    .await?
                    .rows_affected;
                if deleted == 0 {
                    details::Entity::update_many()
                        .col_expr(details::Column::Provenance, Expr::value(None::<String>))
                        .filter(key)
                        .exec(&tx)
                        .await?;
                }
            } else {
                details::Entity::update_many()
                    .col_expr(details::Column::Provenance, Expr::value(rewritten))
                    .filter(key)
                    .exec(&tx)
                    .await?;
            }
            slimmed += 1;
        }
        tx.commit().await?;
    }
    Ok(slimmed)
}

/// Drain retired sync history so VACUUM can actually reclaim its pages.
///
/// Re-keying artwork retires the old candidates and leaves their journal
/// events behind; nothing else deletes them during a maintenance run. Each
/// step is a bounded sync-orm primitive committed in its own transaction,
/// repeated until quiescent. Active lease and export-cursor pins are
/// respected: pinned history is left for a later run.
async fn compact_sync_history(db: &DatabaseConnection, store: &SeaOrmSyncStore) -> Result<()> {
    let ns = store.namespace();
    let now_ms = chrono::Utc::now().timestamp_millis();
    // Expired leases keep pinning history until their revocation is durable.
    loop {
        let tx = db.begin().await?;
        let revoked = causal_leases::revoke_expired_on(&tx, ns, now_ms, 1024).await?;
        tx.commit().await?;
        if revoked < 1024 {
            break;
        }
    }
    loop {
        let tx = db.begin().await?;
        let mut stop = false;
        for _ in 0..COMPACTION_STEPS_PER_TX {
            let step = causal_compaction::maintenance_step_on::<RuneModel>(
                &tx,
                ns,
                128,
                1024,
                1024 * 1024,
            )
            .await?;
            if !matches!(step, causal_compaction::FloorStep::Advanced { .. }) {
                stop = true;
                break;
            }
        }
        tx.commit().await?;
        if stop {
            break;
        }
    }
    loop {
        let tx = db.begin().await?;
        let mut more = false;
        for _ in 0..COMPACTION_STEPS_PER_TX {
            more = causal_compaction::prune_history_step_on(&tx, ns, 1024)
                .await?
                .more;
            if !more {
                break;
            }
        }
        tx.commit().await?;
        if !more {
            break;
        }
    }
    let mut reclaimed = 0u64;
    loop {
        let tx = db.begin().await?;
        let mut removed = 0u64;
        for _ in 0..COMPACTION_STEPS_PER_TX {
            removed = causal_compaction::reclaim_rows_step_on(&tx, ns, 1024).await?;
            reclaimed += removed;
            if removed < 1024 {
                break;
            }
        }
        tx.commit().await?;
        if removed < 1024 {
            break;
        }
    }
    // Manifests (and their chunk bodies) go last: pruning the journal above
    // is what drops their final references. A pass that reclaimed anything
    // restarts from the beginning because children may sort before parents.
    let mut cursor: Option<[u8; 32]> = None;
    let mut pass_reclaimed = false;
    loop {
        let tx = db.begin().await?;
        let mut done = false;
        for _ in 0..GC_STEPS_PER_TX {
            let step = causal_gc::step_on(&tx, ns, cursor, 64, 1024, 1024 * 1024).await?;
            pass_reclaimed |= step.reclaimed;
            cursor = step.next;
            if step.done {
                done = true;
                break;
            }
        }
        tx.commit().await?;
        if done {
            if !pass_reclaimed {
                break;
            }
            cursor = None;
            pass_reclaimed = false;
        }
    }
    if reclaimed > 0 {
        log::info!("Maintenance reclaimed {reclaimed} retired sync rows before VACUUM");
    }
    Ok(())
}

/// Rewrite legacy uncompressed sync candidate bodies to the transparent
/// storage compression framing, one bounded batch per transaction. Digests,
/// liveness, and journal history are untouched, so protocol hashes and byte
/// counts stay bit-identical; a second run finds nothing left to compress.
async fn compress_legacy_candidates(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
) -> Result<u64> {
    let ns = store.namespace();
    let mut total = 0u64;
    let mut after = None;
    loop {
        let tx = db.begin().await?;
        let step =
            causal_candidates::compress_legacy_step_on(&tx, ns, after, CANDIDATE_COMPRESS_BATCH)
                .await?;
        tx.commit().await?;
        total += step.compressed;
        after = step.next;
        if step.done {
            break;
        }
    }
    if total > 0 {
        log::info!("Maintenance compressed {total} legacy sync candidate bodies before VACUUM");
    }
    Ok(total)
}

/// Backfill FTS5 documents for catalog metadata that older libraries never indexed:
/// track artist/album/ISRC/catalog tags and album summary catalog numbers. Owners whose
/// documents already match are left untouched, so a second run is a no-op.
async fn index_catalog_metadata(db: &DatabaseConnection) -> Result<(u64, u64)> {
    let tracks = backfill_track_documents(db).await?;
    let albums = backfill_album_documents(db).await?;
    Ok((tracks, albums))
}

#[cfg(test)]
async fn owner_doc_count(
    db: &DatabaseConnection,
    entry_type: CollectionQueryType,
    id: i32,
) -> Result<u64> {
    use sea_orm::PaginatorTrait;
    let key = id.to_string();
    let entry_type = entry_type.to_string();
    let mut query = search_index::Entity::find()
        .filter(search_index::Column::Key.eq(&key))
        .filter(search_index::Column::EntryType.eq(&entry_type));
    if let Some(fts_match) = crate::actions::search::fts5_owner_match(&key, &entry_type) {
        query = query.filter(fts_match);
    }
    Ok(query.count(db).await?)
}

async fn batch_owner_doc_counts(
    db: &DatabaseConnection,
    entry_type: CollectionQueryType,
    ids: &[i32],
) -> Result<HashMap<i32, u64>> {
    use sea_orm::ExprTrait;
    let mut counts = HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(counts);
    }

    let entry_type_str = entry_type.to_string();
    if entry_type_str.is_empty() {
        return Ok(counts);
    }
    let escaped_type = entry_type_str.replace('"', "\"\"");

    for chunk in ids.chunks(SEARCH_BACKFILL_BATCH as usize) {
        let keys: Vec<String> = chunk.iter().map(i32::to_string).collect();
        let key_terms = keys
            .iter()
            .filter(|k| !k.is_empty())
            .map(|k| format!("key : \"{}\"", k.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" OR ");
        if key_terms.is_empty() {
            continue;
        }
        let match_expr = format!("entry_type : \"{escaped_type}\" AND ( {key_terms} )");

        let rows: Vec<(Option<String>, i64)> = search_index::Entity::find()
            .filter(search_index::Column::EntryType.eq(&entry_type_str))
            .filter(search_index::Column::Key.is_in(keys))
            .filter(
                Expr::col(Alias::new("search_index")).binary(BinOper::Custom("MATCH"), match_expr),
            )
            .select_only()
            .column(search_index::Column::Key)
            .column_as(search_index::Column::Key.count(), "doc_count")
            .group_by(search_index::Column::Key)
            .into_tuple()
            .all(db)
            .await?;

        for (key, doc_count) in rows {
            if let Some(id) = key.and_then(|k| k.parse::<i32>().ok()) {
                counts.insert(id, u64::try_from(doc_count).unwrap_or(0));
            }
        }
    }

    Ok(counts)
}

fn indexed_doc_count(texts: &[String]) -> u64 {
    texts.iter().filter(|text| !text.trim().is_empty()).count() as u64 * 2
}

async fn backfill_track_documents(db: &DatabaseConnection) -> Result<u64> {
    let mut count = 0u64;
    let mut last_id = 0i32;
    loop {
        let files = media_files::Entity::find()
            .filter(media_files::Column::Id.gt(last_id))
            .order_by_asc(media_files::Column::Id)
            .limit(SEARCH_BACKFILL_BATCH)
            .all(db)
            .await?;
        let Some(last) = files.last() else { break };
        last_id = last.id;

        let batch_ids: Vec<i32> = files.iter().map(|file| file.id).collect();
        let doc_counts = batch_owner_doc_counts(db, CollectionQueryType::Track, &batch_ids).await?;
        let all_tags = source_tags::Entity::find()
            .filter(source_tags::Column::FileId.is_in(batch_ids))
            .order_by_asc(source_tags::Column::FileId)
            .order_by_asc(source_tags::Column::Position)
            .all(db)
            .await?;
        let mut tags_by_file: HashMap<i32, Vec<source_tags::Model>> =
            HashMap::with_capacity(files.len());
        for tag in all_tags {
            let entry = tags_by_file.entry(tag.file_id).or_default();
            if entry.len() < TAG_LIMIT {
                entry.push(tag);
            }
        }

        let mut pending: Vec<(i32, Vec<String>)> = Vec::new();
        for file in files {
            let tags = tags_by_file.remove(&file.id).unwrap_or_default();
            let metadata: Vec<MetadataTag> = tags
                .into_iter()
                .map(|tag| MetadataTag {
                    id: Uuid::nil(),
                    position: tag.position,
                    key: tag.meta_key,
                    value: tag.meta_value,
                })
                .collect();
            let texts = track_search_texts(&metadata, &file.file_name);
            if doc_counts.get(&file.id).copied().unwrap_or(0) == indexed_doc_count(&texts) {
                continue;
            }
            pending.push((file.id, texts));
        }

        if !pending.is_empty() {
            let tx = db.begin().await?;
            for (file_id, texts) in pending {
                replace_catalog_terms(&tx, CollectionQueryType::Track, file_id, &texts).await?;
                count += 1;
            }
            tx.commit().await?;
        }
    }
    Ok(count)
}

async fn backfill_album_documents(db: &DatabaseConnection) -> Result<u64> {
    let mut count = 0u64;
    let mut last: Option<String> = None;
    loop {
        let mut query = album_summaries::Entity::find()
            .order_by_asc(album_summaries::Column::AlbumId)
            .limit(SEARCH_BACKFILL_BATCH);
        if let Some(last) = &last {
            query = query.filter(album_summaries::Column::AlbumId.gt(last));
        }
        let rows = query.all(db).await?;
        let Some(last_row) = rows.last() else { break };
        last = Some(last_row.album_id.clone());

        let album_ids: Vec<String> = rows.iter().map(|row| row.album_id.clone()).collect();
        let mut handles_by_album: HashMap<String, i32> = browse_handles::Entity::find()
            .filter(browse_handles::Column::Kind.eq("album"))
            .filter(browse_handles::Column::SourceUuid.is_in(album_ids))
            .select_only()
            .columns([
                browse_handles::Column::SourceUuid,
                browse_handles::Column::Id,
            ])
            .into_tuple::<(String, i32)>()
            .all(db)
            .await?
            .into_iter()
            .collect();

        let missing_ids: Vec<String> = rows
            .iter()
            .filter(|row| !handles_by_album.contains_key(&row.album_id))
            .map(|row| row.album_id.clone())
            .collect();
        if !missing_ids.is_empty() {
            let tx = db.begin().await?;
            for album_id in &missing_ids {
                allocate_handle(&tx, BrowseKind::Album, album_id).await?;
            }
            tx.commit().await?;
            let allocated: Vec<(String, i32)> = browse_handles::Entity::find()
                .filter(browse_handles::Column::Kind.eq("album"))
                .filter(browse_handles::Column::SourceUuid.is_in(missing_ids))
                .select_only()
                .columns([
                    browse_handles::Column::SourceUuid,
                    browse_handles::Column::Id,
                ])
                .into_tuple::<(String, i32)>()
                .all(db)
                .await?;
            handles_by_album.extend(allocated);
        }

        let handle_ids: Vec<i32> = rows
            .iter()
            .filter_map(|row| handles_by_album.get(&row.album_id).map(|&id| -id))
            .collect();
        let doc_counts =
            batch_owner_doc_counts(db, CollectionQueryType::Album, &handle_ids).await?;

        let mut pending: Vec<(i32, Vec<String>)> = Vec::new();
        for row in rows {
            let Some(&handle_id) = handles_by_album.get(&row.album_id) else {
                continue;
            };
            let texts = vec![
                row.title,
                row.version.unwrap_or_default(),
                row.catalog_number.unwrap_or_default(),
            ];
            let id = -handle_id;
            if doc_counts.get(&id).copied().unwrap_or(0) == indexed_doc_count(&texts) {
                continue;
            }
            pending.push((id, texts));
        }

        if !pending.is_empty() {
            let tx = db.begin().await?;
            for (id, texts) in pending {
                replace_catalog_terms(&tx, CollectionQueryType::Album, id, &texts).await?;
                count += 1;
            }
            tx.commit().await?;
        }
    }
    Ok(count)
}

/// Run `PRAGMA optimize` and, when the catalog is file-backed and the disk
/// has room for a second copy, `VACUUM`. A failed or skipped VACUUM is
/// reported, never fatal to the maintenance run.
async fn reclaim_space(db: &DatabaseConnection) -> Result<bool> {
    db.execute_unprepared("PRAGMA optimize")
        .await
        .context("PRAGMA optimize failed")?;
    let Some(path) = catalog_path(db) else {
        return Ok(false);
    };
    let Ok(metadata) = tokio::fs::metadata(&path).await else {
        return Ok(false);
    };
    if !has_room_to_vacuum(&path, metadata.len()) {
        log::info!(
            "Skipping VACUUM: not enough free disk space beside {}",
            path.display()
        );
        return Ok(false);
    }
    match db.execute_unprepared("VACUUM").await {
        Ok(_) => Ok(true),
        Err(error) => {
            log::warn!("VACUUM did not complete: {error:#}");
            Ok(false)
        }
    }
}

/// The catalog's SQLite file, or `None` for an in-memory database.
fn catalog_path(db: &DatabaseConnection) -> Option<PathBuf> {
    let path = db
        .get_sqlite_connection_pool()
        .connect_options()
        .get_filename()
        .to_path_buf();
    (path != Path::new(":memory:") && !path.as_os_str().is_empty()).then_some(path)
}

async fn catalog_file_size(db: &DatabaseConnection) -> u64 {
    let Some(path) = catalog_path(db) else {
        return 0;
    };
    tokio::fs::metadata(&path)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

/// Fold the WAL back into the main file so size measurements cover it.
/// Best effort: a busy checkpoint must not fail the maintenance run.
async fn checkpoint_wal(db: &DatabaseConnection) {
    if let Err(error) = db
        .execute_unprepared("PRAGMA wal_checkpoint(TRUNCATE)")
        .await
    {
        log::warn!("WAL checkpoint during maintenance failed: {error:#}");
    }
}

/// VACUUM writes a full second copy of the database before replacing the
/// original, so require at least the current size in free space.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn has_room_to_vacuum(path: &Path, size: u64) -> bool {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let disk = disks
        .iter()
        .filter(|disk| canonical.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len());
    match disk {
        Some(disk) => disk.available_space() >= size,
        // An unrecognizable mount is left to VACUUM's own error handling.
        None => true,
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn has_room_to_vacuum(_path: &Path, _size: u64) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::cover_art::verify_body;
    use crate::entities::music_metadata::details;
    use crate::test_fixtures::fixtures::{disk_database, memory_database, open_library};
    use image::{DynamicImage, GenericImageView, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
    use rand::{Rng, SeedableRng};
    use rust_decimal_macros::dec;
    use sea_orm::{ActiveModelTrait, Set};
    use std::io::Cursor;
    use tempfile::TempDir;

    fn actor() -> Uuid {
        Uuid::new_v4()
    }

    /// A smooth gradient with per-pixel jitter: too entropic for PNG to
    /// compress below the storage threshold, yet small as JPEG once bounded
    /// to 1024px, so a normalized cover never re-enters the scan.
    fn opaque_png(width: u32, height: u32) -> Vec<u8> {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let img = RgbImage::from_fn(width, height, |x, y| {
            let noise = rng.next_u32();
            Rgb([
                ((x / 8).min(255) as u8).wrapping_add((noise & 7) as u8),
                ((y / 6).min(255) as u8).wrapping_add(((noise >> 3) & 7) as u8),
                (((x + y) / 12).min(255) as u8).wrapping_add(((noise >> 6) & 7) as u8),
            ])
        });
        let mut bytes = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn transparent_png(width: u32, height: u32) -> Vec<u8> {
        let mut rng = rand::rngs::StdRng::seed_from_u64(43);
        let img = RgbaImage::from_fn(width, height, |x, y| {
            let noise = rng.next_u32();
            Rgba([
                ((x / 8).min(255) as u8).wrapping_add((noise & 7) as u8),
                ((y / 6).min(255) as u8).wrapping_add(((noise >> 3) & 7) as u8),
                200,
                if x < width / 2 { 128 } else { 255 },
            ])
        });
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    /// Insert a cover row whose identity columns match its bytes, as the
    /// scanner and migrations leave them.
    async fn insert_cover(
        db: &DatabaseConnection,
        bytes: Vec<u8>,
        published: bool,
    ) -> media_cover_art::Model {
        let size = bytes.len() as i64;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let id = catalog_identity::artwork(&digest);
        media_cover_art::ActiveModel {
            file_hash: Set(format!("blake3:{digest}")),
            binary: Set(bytes),
            content_hash: Set(published.then_some(digest)),
            content_size: Set(published.then_some(size)),
            local_available: Set(published),
            primary_color: Set(Some(0xFF102030u32 as i32)),
            source_uuid: Set(if published {
                id.to_string()
            } else {
                Uuid::nil().to_string()
            }),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap()
    }

    async fn insert_track(
        db: &DatabaseConnection,
        cover_uuid: Option<String>,
    ) -> media_files::Model {
        media_files::ActiveModel {
            file_name: Set("track.flac".to_owned()),
            directory: Set("/music".to_owned()),
            extension: Set("flac".to_owned()),
            file_hash: Set("hash".to_owned()),
            last_modified: Set("2026-01-01T00:00:00Z".to_owned()),
            sample_rate: Set(44_100),
            duration: Set(dec!(180)),
            local_available: Set(true),
            content_hash: Set(Some("c".repeat(64))),
            content_size: Set(Some(1024)),
            source_uuid: Set(Uuid::new_v4().to_string()),
            cover_art_uuid: Set(cover_uuid),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap()
    }

    /// The parent chain a `music_metadata_details` row needs under foreign keys.
    async fn seed_track_for_details(db: &DatabaseConnection) -> i32 {
        let file = insert_track(db, None).await;
        let file_id = file.id;
        db.execute_unprepared(&format!(
            "INSERT INTO music_metadata_editions (id, directory_path, needs_review) \
             VALUES ('edition-{file_id}', '/music', 0);
             INSERT INTO music_metadata_discs (id, album_id, disc_number) \
             VALUES ('disc-{file_id}', 'edition-{file_id}', 1);
             INSERT INTO music_metadata_recordings (id) VALUES ('recording-{file_id}');
             INSERT INTO music_metadata_audio \
             (file_id, id, disc_id, recording_id, title, track_title_key, import_date) \
             VALUES ({file_id}, 'audio-{file_id}', 'disc-{file_id}', 'recording-{file_id}', \
             'Track', 'track', '2026-01-01T00:00:00Z');"
        ))
        .await
        .unwrap();
        file_id
    }

    async fn insert_details(
        db: &DatabaseConnection,
        file_id: i32,
        scope: i32,
        provenance: Option<String>,
    ) {
        details::ActiveModel {
            file_id: Set(file_id),
            scope: Set(scope),
            artwork: Set(None),
            links: Set(None),
            provenance: Set(provenance),
        }
        .insert(db)
        .await
        .unwrap();
    }

    fn verbose_provenance() -> String {
        serde_json::json!({
            "title": [{
                "kind": "audio_tag",
                "key": "DISCSUBTITLE",
                "path": "/music/track.flac",
            }],
            "artist": [{
                "kind": "audio_tag",
                "key": "ARTIST",
                "path": "/music/track.flac",
            }],
        })
        .to_string()
    }

    async fn cover_rows(db: &DatabaseConnection) -> Vec<media_cover_art::Model> {
        media_cover_art::Entity::find().all(db).await.unwrap()
    }

    #[tokio::test]
    async fn oversized_cover_shrinks_and_keeps_sync_consistent() {
        let dir = TempDir::new().unwrap();
        let actor = actor();
        let db = disk_database(&dir.path().join("library.db"), actor)
            .await
            .unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        let original = opaque_png(2048, 1536);
        assert!(original.len() > COVER_ART_REENCODE_BYTES);
        let cover = insert_cover(&db, original.clone(), true).await;
        let track = insert_track(&db, Some(cover.source_uuid.clone())).await;

        let report = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(report.covers_normalized, 1);

        let rows = cover_rows(&db).await;
        assert_eq!(rows.len(), 1, "the retired identity is gone");
        let row = &rows[0];
        assert!(row.binary.len() < original.len());
        assert!(
            row.binary.starts_with(&[0xFF, 0xD8]),
            "opaque art becomes JPEG"
        );
        let decoded = image::load_from_memory(&row.binary).unwrap();
        assert!(decoded.width() <= 1024 && decoded.height() <= 1024);

        // The identity follows the new bytes, and every invariant the sync
        // serving path checks holds.
        let digest = blake3::hash(&row.binary).to_hex().to_string();
        let new_id = catalog_identity::artwork(&digest);
        assert_eq!(row.source_uuid, new_id.to_string());
        assert_eq!(row.content_hash.as_deref(), Some(digest.as_str()));
        assert_eq!(row.content_size, Some(row.binary.len() as i64));
        assert!(row.local_available);
        verify_body(new_id, &digest, row.binary.len() as u64, &row.binary).unwrap();

        let track_after = media_files::Entity::find_by_id(track.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            track_after.cover_art_uuid.as_deref(),
            Some(new_id.to_string().as_str())
        );

        // The store accepted the new artwork and the repointed track, and
        // retired the old artwork.
        let accepted = store
            .get_on(
                &db,
                &ObjectKey {
                    collection: Collection::Artworks,
                    id: new_id,
                },
            )
            .await
            .unwrap();
        assert!(accepted.is_some_and(|record| record.value.is_some()));
        let old_id: Uuid = cover.source_uuid.parse().unwrap();
        let retired = store
            .get_on(
                &db,
                &ObjectKey {
                    collection: Collection::Artworks,
                    id: old_id,
                },
            )
            .await
            .unwrap();
        assert!(retired.is_none_or(|record| record.value.is_none()));
        let track_key = ObjectKey {
            collection: Collection::Tracks,
            id: track.source_uuid.parse().unwrap(),
        };
        let accepted_track = store.get_on(&db, &track_key).await.unwrap();
        assert!(accepted_track.is_some_and(|record| record.value.is_some()));
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn transparent_png_stays_png_with_alpha() {
        let actor = actor();
        let db = memory_database(actor).await.unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        let original = transparent_png(1600, 1600);
        assert!(original.len() > COVER_ART_REENCODE_BYTES);
        insert_cover(&db, original.clone(), true).await;

        let report = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(report.covers_normalized, 1);

        let rows = cover_rows(&db).await;
        let row = &rows[0];
        assert!(row.binary.len() < original.len());
        assert!(row.binary.starts_with(&[0x89, b'P', b'N', b'G']));
        let decoded = image::load_from_memory(&row.binary).unwrap();
        assert_eq!(decoded.dimensions(), (1024, 1024));
        assert!(decoded.color().has_alpha());
        assert!(decoded.to_rgba8().pixels().any(|p| p[3] < 255));
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn legacy_provenance_is_slimmed_to_disc_title() {
        let actor = actor();
        let db = memory_database(actor).await.unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        let file_id = seed_track_for_details(&db).await;
        // AUDIO scope keeps no provenance at all any more.
        insert_details(&db, file_id, 2, Some(verbose_provenance())).await;
        // DISC scope keeps only the title evidence, without paths.
        insert_details(&db, file_id, 1, Some(verbose_provenance())).await;

        let report = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(report.provenance_slimmed, 2);

        let audio = details::Entity::find()
            .filter(details::Column::FileId.eq(file_id))
            .filter(details::Column::Scope.eq(2))
            .one(&db)
            .await
            .unwrap();
        assert!(audio.is_none(), "an empty detail row is removed");

        let disc = details::Entity::find()
            .filter(details::Column::FileId.eq(file_id))
            .filter(details::Column::Scope.eq(1))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let provenance: MetadataProvenance =
            serde_json::from_str(disc.provenance.as_deref().unwrap()).unwrap();
        assert_eq!(provenance.keys().collect::<Vec<_>>(), ["title"]);
        assert!(
            provenance["title"]
                .iter()
                .all(|source| source.path.is_none())
        );
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn vacuum_reclaims_on_disk_space() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("library.db");
        let actor = actor();
        let db = disk_database(&path, actor).await.unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        // Bulk that is deleted before the run leaves free pages behind.
        let bulk = insert_cover(&db, vec![0xAB; 4 * 1024 * 1024], false).await;
        media_cover_art::Entity::delete_by_id(bulk.id)
            .exec(&db)
            .await
            .unwrap();
        checkpoint_wal(&db).await;
        let size_with_hole = tokio::fs::metadata(&path).await.unwrap().len();

        let report = run_database_maintenance(&db, &store).await.unwrap();
        assert!(report.vacuumed);
        assert!(report.bytes_before >= size_with_hole);
        assert!(
            report.bytes_after < report.bytes_before,
            "{} -> {}",
            report.bytes_before,
            report.bytes_after
        );
        assert!(tokio::fs::metadata(&path).await.unwrap().len() < size_with_hole);
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn retired_sync_history_is_compacted_before_vacuum() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("library.db");
        let actor = actor();
        let db = disk_database(&path, actor).await.unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        let original = opaque_png(2048, 1536);
        assert!(original.len() > COVER_ART_REENCODE_BYTES);
        let cover = insert_cover(&db, original.clone(), true).await;
        let track = insert_track(&db, Some(cover.source_uuid.clone())).await;

        // Publish the original identities first so re-keying during the run
        // retires real candidates backed by real journal history.
        let tx = db.begin().await.unwrap();
        store.lock(&tx).await.unwrap();
        author_sources_on(
            &tx,
            &store,
            &[
                PendingAuthor::Source(ObjectKey {
                    collection: Collection::Artworks,
                    id: cover.source_uuid.parse().unwrap(),
                }),
                PendingAuthor::Source(ObjectKey {
                    collection: Collection::Tracks,
                    id: track.source_uuid.parse().unwrap(),
                }),
            ],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        checkpoint_wal(&db).await;
        let size_before = tokio::fs::metadata(&path).await.unwrap().len();

        let report = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(report.covers_normalized, 1);
        assert!(report.vacuumed);

        async fn count(db: &DatabaseConnection, sql: &str) -> i64 {
            db.query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                sql.to_owned(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index::<i64>(0)
            .unwrap()
        }

        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM sync_candidates WHERE live_until IS NOT NULL"
            )
            .await,
            0,
            "retired candidates must be deleted before VACUUM"
        );
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM sync_candidates").await,
            2,
            "the re-keyed artwork and repointed track stay live"
        );
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM sync_journal").await,
            0,
            "unpinned journal history must be pruned before VACUUM"
        );
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM sync_manifests").await,
            0,
            "unreferenced event manifests must be collected before VACUUM"
        );
        let rows = cover_rows(&db).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].primary_color,
            Some(0xFF102030u32 as i32),
            "a stored primary color survives normalization"
        );
        assert!(report.bytes_before >= size_before);
        assert!(
            report.bytes_after < report.bytes_before,
            "{} -> {}",
            report.bytes_before,
            report.bytes_after
        );
        assert!(tokio::fs::metadata(&path).await.unwrap().len() < size_before);
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn rerunning_is_a_no_op() {
        let dir = TempDir::new().unwrap();
        let actor = actor();
        let db = disk_database(&dir.path().join("library.db"), actor)
            .await
            .unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        insert_cover(&db, opaque_png(2048, 1536), true).await;
        let file_id = seed_track_for_details(&db).await;
        insert_details(&db, file_id, 1, Some(verbose_provenance())).await;

        let first = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(first.covers_normalized, 1);
        assert_eq!(first.provenance_slimmed, 1);

        let covers_before = cover_rows(&db).await;
        let details_before = details::Entity::find().all(&db).await.unwrap();
        let second = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(second.covers_normalized, 0);
        assert_eq!(second.provenance_slimmed, 0);
        assert_eq!(cover_rows(&db).await, covers_before);
        assert_eq!(
            details::Entity::find().all(&db).await.unwrap(),
            details_before
        );
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn memory_database_reports_no_vacuum_and_undecodable_art_is_skipped() {
        let actor = actor();
        let db = memory_database(actor).await.unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        insert_cover(&db, b"not an image at all".to_vec(), false).await;
        let report = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(report.covers_normalized, 0);
        assert!(!report.vacuumed);
        assert_eq!(report.bytes_before, 0);
        assert_eq!(report.bytes_after, 0);
        assert_eq!(cover_rows(&db).await.len(), 1);
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn legacy_candidate_bodies_are_compressed_before_vacuum() {
        use sea_orm::ExprTrait;
        use sea_orm::sea_query::{Alias, Query};
        use sync::protocol::{Scope, WorkLimits};
        use sync_orm::{body_codec, causal_snapshot};

        async fn roots(
            db: &DatabaseConnection,
            store: &SeaOrmSyncStore,
        ) -> Vec<(u64, u64, sync::Digest)> {
            let tx = db.begin().await.unwrap();
            store.lock(&tx).await.unwrap();
            let scope = Scope {
                collections: [Collection::Tracks].into_iter().collect(),
            };
            let limits = WorkLimits {
                max_requests: 128,
                max_bytes: 4 * 1024 * 1024,
                max_depth: 32,
                max_rows_scanned: 512,
                max_mutations: 1024,
            };
            let descriptor = causal_snapshot::open_bounded_on::<RuneModel>(
                &tx,
                store.identity_on(&tx).await.unwrap(),
                scope,
                1,
                10_000,
                limits,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            descriptor
                .roots
                .into_iter()
                .map(|r| (r.candidate_count, r.candidate_bytes, r.aggregate))
                .collect()
        }

        async fn candidate_digests(db: &DatabaseConnection) -> Vec<Vec<u8>> {
            db.query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT digest FROM sync_candidates \
                 ORDER BY collection, writer, counter"
                    .to_owned(),
            ))
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.try_get_by_index(0).unwrap())
            .collect()
        }

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("library.db");
        let actor = actor();
        let db = disk_database(&path, actor).await.unwrap();
        let library = open_library(db.clone(), actor, None).await.unwrap();
        let store = library.record_store();

        let mut keys = Vec::new();
        for _ in 0..4 {
            let mut pending = Vec::new();
            for _ in 0..32 {
                let track = insert_track(&db, None).await;
                let key = ObjectKey {
                    collection: Collection::Tracks,
                    id: track.source_uuid.parse().unwrap(),
                };
                keys.push(key.clone());
                pending.push(PendingAuthor::Source(key));
            }
            let tx = db.begin().await.unwrap();
            store.lock(&tx).await.unwrap();
            author_sources_on(&tx, &store, &pending).await.unwrap();
            tx.commit().await.unwrap();
        }

        let roots_before = roots(&db, &store).await;
        assert_eq!(roots_before.len(), 1);
        assert_eq!(roots_before[0].0, 128);
        let digests_before = candidate_digests(&db).await;

        // Rewrite every stored body to its raw canonical bytes, simulating a
        // catalog written by a version without storage compression.
        let rows = db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT collection, writer, counter, body FROM sync_candidates".to_owned(),
            ))
            .await
            .unwrap();
        let mut legacy = 0u64;
        for row in rows {
            let collection: Vec<u8> = row.try_get_by_index(0).unwrap();
            let writer: Vec<u8> = row.try_get_by_index(1).unwrap();
            let counter: i64 = row.try_get_by_index(2).unwrap();
            let body: Vec<u8> = row.try_get_by_index(3).unwrap();
            if body_codec::is_compressed(&body) {
                legacy += 1;
            }
            let raw = body_codec::decode(&body).unwrap();
            db.execute(
                &Query::update()
                    .table(Alias::new("sync_candidates"))
                    .value(Alias::new("body"), raw)
                    .and_where(Expr::col(Alias::new("collection")).eq(collection))
                    .and_where(Expr::col(Alias::new("writer")).eq(writer))
                    .and_where(Expr::col(Alias::new("counter")).eq(counter))
                    .to_owned(),
            )
            .await
            .unwrap();
        }
        assert!(legacy > 0, "track candidates must be compressible");
        checkpoint_wal(&db).await;
        let size_legacy = tokio::fs::metadata(&path).await.unwrap().len();

        let report = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(report.candidates_compressed, legacy);
        assert!(report.vacuumed);
        assert!(
            report.bytes_after < report.bytes_before,
            "{} -> {}",
            report.bytes_before,
            report.bytes_after
        );
        assert!(tokio::fs::metadata(&path).await.unwrap().len() < size_legacy);

        // No compressible legacy row survives, and nothing logical changed.
        let remaining: i64 = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) FROM sync_candidates \
                 WHERE substr(body, 1, 4) != X'52534301' AND length(body) > 128"
                    .to_owned(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index(0)
            .unwrap();
        assert_eq!(remaining, 0);
        assert_eq!(candidate_digests(&db).await, digests_before);
        assert_eq!(roots(&db, &store).await, roots_before);
        let record = store.get_on(&db, &keys[0]).await.unwrap();
        assert!(record.is_some_and(|record| record.value.is_some()));

        // A second run finds nothing left to compress.
        let second = run_database_maintenance(&db, &store).await.unwrap();
        assert_eq!(second.candidates_compressed, 0);
        assert_eq!(candidate_digests(&db).await, digests_before);
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn backfill_track_documents_indexes_tags_once_and_uses_owner_doc_count() {
        let actor = actor();
        let db = memory_database(actor).await.unwrap();
        let track = insert_track(&db, None).await;
        source_tags::ActiveModel {
            file_id: Set(track.id),
            source_uuid: Set(Uuid::new_v4().to_string()),
            position: Set(0),
            meta_key: Set("title".to_owned()),
            meta_value: Set("Starlight".to_owned()),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
        source_tags::ActiveModel {
            file_id: Set(track.id),
            source_uuid: Set(Uuid::new_v4().to_string()),
            position: Set(1),
            meta_key: Set("artist".to_owned()),
            meta_value: Set("Muse".to_owned()),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();

        assert_eq!(
            owner_doc_count(&db, CollectionQueryType::Track, track.id)
                .await
                .unwrap(),
            0
        );
        let first = backfill_track_documents(&db).await.unwrap();
        assert_eq!(first, 1);
        assert!(
            owner_doc_count(&db, CollectionQueryType::Track, track.id)
                .await
                .unwrap()
                > 0
        );

        let second = backfill_track_documents(&db).await.unwrap();
        assert_eq!(second, 0);
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn batch_owner_doc_counts_matches_individual_counts_and_chunks() {
        let actor = actor();
        let db = memory_database(actor).await.unwrap();
        let mut track_ids = Vec::new();
        for idx in 0..5 {
            let track = insert_track(&db, None).await;
            track_ids.push(track.id);
            if idx % 2 == 0 {
                source_tags::ActiveModel {
                    file_id: Set(track.id),
                    source_uuid: Set(Uuid::new_v4().to_string()),
                    position: Set(0),
                    meta_key: Set("title".to_owned()),
                    meta_value: Set(format!("Track {idx}")),
                    ..Default::default()
                }
                .insert(&db)
                .await
                .unwrap();
            }
        }

        let indexed = backfill_track_documents(&db).await.unwrap();
        assert_eq!(indexed, 5);

        let batched = batch_owner_doc_counts(&db, CollectionQueryType::Track, &track_ids)
            .await
            .unwrap();
        for id in &track_ids {
            let single = owner_doc_count(&db, CollectionQueryType::Track, *id)
                .await
                .unwrap();
            assert_eq!(batched.get(id).copied().unwrap_or(0), single);
        }

        // Empty slice and unknown IDs return empty/0 without error.
        assert!(
            batch_owner_doc_counts(&db, CollectionQueryType::Track, &[])
                .await
                .unwrap()
                .is_empty()
        );
        let missing = batch_owner_doc_counts(&db, CollectionQueryType::Track, &[999_999])
            .await
            .unwrap();
        assert_eq!(missing.get(&999_999).copied().unwrap_or(0), 0);

        // Negative album handle IDs also round-trip through FTS5 batch counting.
        allocate_handle(&db, BrowseKind::Album, "album-batch-test")
            .await
            .unwrap();
        let handle = browse_handles::Entity::find()
            .filter(browse_handles::Column::Kind.eq("album"))
            .filter(browse_handles::Column::SourceUuid.eq("album-batch-test"))
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .id;
        let album_id = -handle;
        replace_catalog_terms(
            &db,
            CollectionQueryType::Album,
            album_id,
            &["Album Title".to_owned(), String::new(), "CAT-01".to_owned()],
        )
        .await
        .unwrap();
        let album_counts = batch_owner_doc_counts(&db, CollectionQueryType::Album, &[album_id])
            .await
            .unwrap();
        let single_album = owner_doc_count(&db, CollectionQueryType::Album, album_id)
            .await
            .unwrap();
        assert_eq!(
            album_counts.get(&album_id).copied().unwrap_or(0),
            single_album
        );
        assert!(single_album > 0);

        db.close().await.unwrap();
    }
}
