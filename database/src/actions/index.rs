use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result};
use log::info;
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    TransactionTrait,
};
use tokio_util::sync::CancellationToken;

use crate::entities::media_files;
use crate::sync::model::{ObjectKey, PendingAuthor, author_sources_on};

use super::resolved_metadata::portable::{ParentCache, publish_track_in_batch};

/// Indexes media files by processing their metadata and updating database records for artists, albums, and genres.
///
/// Deduplicates `file_ids` while preserving order and processes the entire batch
/// inside a single database transaction and sync-store lock, authoring all derived
/// source records once before commit. Supports cancellation via a `CancellationToken`.
pub async fn index_media_files(
    main_db: &DatabaseConnection,
    _node_id: &str,
    file_ids: Vec<i32>,
    cancel_token: Option<&CancellationToken>,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<()> {
    let mut seen = HashSet::with_capacity(file_ids.len());
    let unique_ids: Vec<i32> = file_ids.into_iter().filter(|id| seen.insert(*id)).collect();

    if unique_ids.is_empty() {
        return Ok(());
    }

    info!("Indexing media: {unique_ids:?}");

    // Check for cancellation before starting any processing.
    if let Some(token) = &cancel_token
        && token.is_cancelled()
    {
        info!("Operation cancelled before starting.");
        return Ok(());
    }

    let txn = main_db.begin().await?;
    store.lock(&txn).await?;

    let mut authored_parents = BTreeSet::<ObjectKey>::new();
    let mut parent_cache = ParentCache::new();
    let mut pending_authors = Vec::<PendingAuthor>::new();

    for file_id in unique_ids {
        if let Some(token) = &cancel_token
            && token.is_cancelled()
        {
            info!("Operation cancelled during processing.");
            txn.rollback().await?;
            return Ok(());
        }

        let mut newly_authored = Vec::new();
        let mut new_parent_cache = Vec::new();
        match publish_track_in_batch(
            &txn,
            file_id,
            None,
            false,
            cancel_token,
            None,
            &authored_parents,
            &mut newly_authored,
            &parent_cache,
            &mut new_parent_cache,
            &mut pending_authors,
        )
        .await
        {
            Ok(true) => {
                authored_parents.extend(newly_authored);
                parent_cache.extend(new_parent_cache);
            }
            Ok(false) => {}
            Err(e) => {
                txn.rollback().await.with_context(|| {
                    format!("Failed to roll back indexing file {file_id} after {e:#}")
                })?;
                return Err(e);
            }
        }
    }

    if let Some(token) = &cancel_token
        && token.is_cancelled()
    {
        info!("Operation cancelled before commit.");
        txn.rollback().await?;
        return Ok(());
    }

    if !pending_authors.is_empty()
        && let Err(e) = author_sources_on(&txn, store, &pending_authors).await
    {
        txn.rollback()
            .await
            .with_context(|| format!("Failed to roll back batch authoring after {e:#}"))?;
        return Err(e);
    }

    txn.commit().await?;
    Ok(())
}

/// Indexes the entire audio library in batches using keyset pagination on `media_files.id`.
pub async fn index_audio_library(
    main_db: &DatabaseConnection,
    node_id: &str,
    batch_size: usize,
    cancel_token: Option<&CancellationToken>,
    store: &crate::sync::SeaOrmSyncStore,
) -> Result<()> {
    anyhow::ensure!(batch_size > 0, "index batch size must be positive");
    let limit: u64 = batch_size.try_into()?;
    let mut last_id = 0i32;

    loop {
        if let Some(token) = &cancel_token
            && token.is_cancelled()
        {
            info!("Operation cancelled during library indexing.");
            return Ok(());
        }

        let file_ids: Vec<i32> = media_files::Entity::find()
            .select_only()
            .column(media_files::Column::Id)
            .filter(media_files::Column::Id.gt(last_id))
            .order_by_asc(media_files::Column::Id)
            .limit(limit)
            .into_tuple()
            .all(main_db)
            .await?;

        if file_ids.is_empty() {
            info!("No more files to process. Exiting loop.");
            break;
        }

        last_id = *file_ids.last().unwrap();
        index_media_files(main_db, node_id, file_ids, cancel_token, store).await?;
    }

    info!("Audio indexing analysis completed.");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::resolved_metadata;
    use crate::entities::{audio_artists, portable_albums, portable_artists};
    use crate::sync::SeaOrmSyncStore;
    use metadata::model::{
        AlbumMetadata, AlbumSource, AudioMetadata, Credit, DiscMetadata, FieldSource, MetadataBase,
        MetadataSourceKind,
    };
    use metadata::resolve::{LocalMetadata, ParseDiagnostics};
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{ActiveModelTrait, Database, PaginatorTrait, Set};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn sample_metadata(idx: u32) -> LocalMetadata {
        let credit = Credit {
            credited_as: "Shared Artist".to_owned(),
            role: "Primary Artist".to_owned(),
            artist_id: None,
            instrument: None,
            source: FieldSource {
                kind: MetadataSourceKind::AudioTag,
                key: Some("ARTIST".to_owned()),
                path: None,
                pattern: None,
                entity_id: None,
                confidence: None,
            },
            source_provider: None,
        };
        let album = AlbumMetadata {
            base: MetadataBase {
                credits: Some(vec![credit.clone()]),
                genres: Some(vec!["Electronic".to_owned()]),
                ..Default::default()
            },
            title: "Shared Album".to_owned(),
            needs_review: false,
            source: AlbumSource::Local {
                directory_path: "album_dir".to_owned(),
            },
            extra_resources: None,
            barcode: None,
            catalog_number: None,
            labels: None,
            release_country: None,
            release_type: None,
            release_secondary_types: BTreeMap::new(),
            release_status: None,
            disc_count: None,
            total_tracks: None,
            declared_track_count: None,
            replaygain_album_gain_db: None,
            replaygain_album_peak: None,
            replaygain_reference_lufs: None,
        };
        let disc = DiscMetadata {
            disc_number: 1,
            ..Default::default()
        };
        let audio = AudioMetadata {
            base: MetadataBase {
                credits: Some(vec![credit]),
                genres: Some(vec!["Electronic".to_owned()]),
                duration_ms: Some(180_000),
                ..Default::default()
            },
            title: format!("Song {idx}"),
            track_number: Some(idx),
            disc_number: Some(1),
            ..Default::default()
        };
        LocalMetadata {
            album,
            disc,
            audio,
            diagnostics: ParseDiagnostics {
                raw_tags: BTreeMap::from([("ALBUM".to_owned(), vec!["Shared Album".to_owned()])]),
                ..Default::default()
            },
            embedded_picture: None,
        }
    }

    #[tokio::test]
    async fn index_media_files_batches_transaction_and_deduplicates_ids() -> Result<()> {
        let _ = migration::initialize_node_id("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".into());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let store = SeaOrmSyncStore::create_empty(
            db.clone(),
            Uuid::new_v4(),
            Uuid::parse_str("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb")?,
        )
        .await?;

        let mut inserted_ids = Vec::new();
        for idx in 1..=3u32 {
            let file = media_files::ActiveModel {
                file_name: Set(format!("track_{idx}.flac")),
                directory: Set("album_dir".to_owned()),
                extension: Set("flac".to_owned()),
                file_hash: Set(format!("hash_{idx}")),
                last_modified: Set("1704067200".to_owned()),
                sample_rate: Set(44100),
                duration: Set(180.into()),
                local_available: Set(true),
                source_uuid: Set(Uuid::new_v4().to_string()),
                ..Default::default()
            }
            .insert(&db)
            .await?;

            let tx = db.begin().await?;
            resolved_metadata::store(&tx, &file, &sample_metadata(idx), None).await?;
            tx.commit().await?;

            inserted_ids.push(file.id);
        }

        // Pass duplicate IDs to verify deduplication and single-txn batch publishing.
        let ids_with_dups = vec![
            inserted_ids[0],
            inserted_ids[1],
            inserted_ids[0],
            inserted_ids[2],
            inserted_ids[1],
        ];
        index_media_files(&db, "test-node", ids_with_dups, None, &store).await?;

        assert_eq!(portable_artists::Entity::find().count(&db).await?, 1);
        assert_eq!(portable_albums::Entity::find().count(&db).await?, 1);
        assert_eq!(audio_artists::Entity::find().count(&db).await?, 3);

        Ok(())
    }
}
