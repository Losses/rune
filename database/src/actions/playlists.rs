use crate::error::ExpectedError;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use sea_orm::ActiveValue;
use sea_orm::{QueryOrder, QuerySelect};
use sea_orm::{TransactionTrait, prelude::*};
use tokio::fs::read_to_string;

use crate::actions::collection::CollectionQuery;
use crate::actions::search::{add_term, remove_term};
use crate::connection::MainDbConnection;
use crate::entities::media_file_playlists as entries;
use crate::entities::{media_file_playlists, media_files, playlists};
use crate::{collection_query, get_by_id};

use super::collection::CollectionQueryType;
use super::utils::{CollectionDefinition, DatabaseExecutor};

impl CollectionDefinition for playlists::Entity {
    fn group_column() -> Self::Column {
        playlists::Column::Group
    }

    fn id_column() -> Self::Column {
        playlists::Column::Id
    }
}

get_by_id!(get_playlist_by_id, playlists);

collection_query!(
    playlists,
    CollectionQueryType::Playlist,
    "lib::playlist".to_owned(),
    media_file_playlists,
    PlaylistUuid
);

use crate::sync::{
    SeaOrmSyncStore,
    model::{Collection, ObjectKey, author_source_on},
};
use anyhow::{Context, ensure};
use sea_orm::{Condition, DatabaseTransaction, Set};
/// Get all playlists.
///
/// # Arguments
/// * `db` - A reference to the database connection.
///
/// # Returns
/// * `Result<Vec<Model>>` - The playlists or an error.
pub async fn get_all_playlists(db: &DatabaseConnection) -> Result<Vec<playlists::Model>> {
    use playlists::Entity as PlaylistEntity;

    // Find the playlist by ID
    let playlist = PlaylistEntity::find()
        .order_by_asc(playlists::Column::Group)
        .all(db)
        .await?;

    Ok(playlist)
}

/// Stable continuation over source occurrences, including repeated files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OccurrenceCursor {
    pub position: i32,
    pub occurrence_id: String,
}

#[derive(Clone, Debug)]
pub struct Occurrence {
    pub occurrence_id: String,
    pub position: i32,
    pub track_id: Uuid,
    pub file: Option<media_files::Model>,
}

#[derive(Clone, Debug)]
pub struct OccurrencePage {
    pub entries: Vec<Occurrence>,
    pub next: Option<OccurrenceCursor>,
}

/// The page sizes a playlist occurrence listing accepts.
pub const OCCURRENCE_PAGE_SIZES: std::ops::RangeInclusive<u32> = 1..=128;

/// Read materialized membership without filtering on local audio availability.
pub async fn list_occurrences(
    db: &DatabaseConnection,
    playlist_id: i32,
    after: Option<OccurrenceCursor>,
    limit: u32,
) -> Result<OccurrencePage> {
    ensure!(
        OCCURRENCE_PAGE_SIZES.contains(&limit),
        ExpectedError::InvalidInput {
            detail: format!(
                "playlist page size must be {}..={}",
                OCCURRENCE_PAGE_SIZES.start(),
                OCCURRENCE_PAGE_SIZES.end()
            ),
        }
    );
    let parent_uuid: String = playlists::Entity::find_by_id(playlist_id)
        .select_only()
        .column(playlists::Column::SourceUuid)
        .into_tuple()
        .one(db)
        .await?
        .ok_or(ExpectedError::NotFound { what: "playlist" })?;
    let mut query = entries::Entity::find().filter(entries::Column::PlaylistUuid.eq(parent_uuid));
    if let Some(after) = after {
        let id: Uuid =
            after
                .occurrence_id
                .parse()
                .map_err(|error| ExpectedError::InvalidInput {
                    detail: format!("invalid occurrence cursor: {error}"),
                })?;
        ensure!(
            !id.is_nil(),
            ExpectedError::InvalidInput {
                detail: "invalid occurrence cursor".into(),
            }
        );
        query = query.filter(
            Condition::any()
                .add(entries::Column::Position.gt(after.position))
                .add(
                    Condition::all()
                        .add(entries::Column::Position.eq(after.position))
                        .add(entries::Column::SourceUuid.gt(after.occurrence_id)),
                ),
        );
    }
    let mut rows = query
        .order_by_asc(entries::Column::Position)
        .order_by_asc(entries::Column::SourceUuid)
        .limit(u64::from(limit) + 1)
        .find_also_related(media_files::Entity)
        .all(db)
        .await?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next = if more {
        rows.last().map(|(row, _)| OccurrenceCursor {
            position: row.position,
            occurrence_id: row.source_uuid.clone(),
        })
    } else {
        None
    };
    let entries = rows
        .into_iter()
        .map(|(row, file)| {
            Ok(Occurrence {
                occurrence_id: row.source_uuid,
                position: row.position,
                track_id: row.track_uuid.parse()?,
                file,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(OccurrencePage { entries, next })
}

#[derive(Debug)]
pub struct PlaylistImportResult {
    pub matched_ids: Vec<i32>,
    pub unmatched_paths: Vec<String>,
    pub ambiguous_paths: Vec<String>,
}

pub async fn parse_m3u8_playlist<E>(
    main_db: &E,
    playlist_path: &Path,
) -> Result<PlaylistImportResult>
where
    E: DatabaseExecutor + sea_orm::ConnectionTrait,
{
    let content = read_to_string(playlist_path).await?;
    resolve_m3u8(main_db, &parse_m3u8_lines(&content)).await
}

/// The entries of an m3u8 playlist: non-empty lines that are not comments.
pub fn parse_m3u8_lines(content: &str) -> Vec<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

async fn resolve_m3u8<E>(main_db: &E, lines: &[String]) -> Result<PlaylistImportResult>
where
    E: DatabaseExecutor + sea_orm::ConnectionTrait,
{
    Ok(resolve_m3u8_with_models(main_db, lines).await?.0)
}

async fn resolve_m3u8_with_models<E>(
    main_db: &E,
    lines: &[String],
) -> Result<(PlaylistImportResult, HashMap<i32, media_files::Model>)>
where
    E: DatabaseExecutor + sea_orm::ConnectionTrait,
{
    let mut matched_ids = Vec::new();
    let mut unmatched_paths = Vec::new();
    let mut ambiguous_paths = Vec::new();
    let mut matched_files: HashMap<i32, media_files::Model> = HashMap::new();

    let parsed_lines: Vec<(PathBuf, Option<String>)> = lines
        .iter()
        .map(|line| {
            let path = PathBuf::from(line);
            let file_name = path.file_name().and_then(|n| n.to_str()).map(String::from);
            (path, file_name)
        })
        .collect();

    let mut seen_names: HashSet<String> = HashSet::new();
    let mut unique_names: Vec<String> = Vec::new();
    for (_, file_name) in &parsed_lines {
        if let Some(name) = file_name
            && seen_names.insert(name.clone())
        {
            unique_names.push(name.clone());
        }
    }

    let mut files_by_name: HashMap<String, Vec<media_files::Model>> = HashMap::new();
    const CHUNK_SIZE: usize = 500;
    for chunk in unique_names.chunks(CHUNK_SIZE) {
        let rows = media_files::Entity::find()
            .filter(media_files::Column::FileName.is_in(chunk.iter().cloned()))
            .all(main_db)
            .await?;
        for row in rows {
            files_by_name
                .entry(row.file_name.clone())
                .or_default()
                .push(row);
        }
    }

    for (line, (path, file_name)) in lines.iter().zip(parsed_lines) {
        // If a file name was successfully extracted
        if let Some(file_name) = file_name {
            let matching_files = files_by_name
                .get(&file_name)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            // Handle different cases based on the number of matching files found
            match matching_files.len() {
                0 => {
                    // No matching files found, add the path to unmatched_paths
                    unmatched_paths.push(line.to_string());
                }
                1 => {
                    // Exactly one matching file found, add its ID to matched_ids
                    let file = &matching_files[0];
                    matched_ids.push(file.id);
                    matched_files.entry(file.id).or_insert_with(|| file.clone());
                }
                _ => {
                    // More than one matching file found, need to disambiguate using directory paths
                    let mut path_components: Vec<String> = path
                        .parent()
                        .map(|p| {
                            // Split the path into components and reverse them for comparison
                            p.components()
                                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    path_components.reverse();

                    // Prepare a vector of tuples containing each file and its directory components
                    let mut matches_with_paths: Vec<_> = matching_files
                        .iter()
                        .map(|file| {
                            let file_path = PathBuf::from(&file.directory);
                            let mut components: Vec<String> = file_path
                                .components()
                                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                                .collect();
                            components.reverse();
                            (file, components)
                        })
                        .collect();

                    let mut matched = false;
                    // Iterate over the components of the path to find the best match
                    for (i, component) in path_components.iter().enumerate() {
                        // Retain only the files whose directory components match the current component
                        matches_with_paths.retain(|(_, file_components)| {
                            file_components
                                .get(i)
                                .map(|c| c == component)
                                .unwrap_or(false)
                        });

                        // If no matches are left, add the path to unmatched_paths and break
                        if matches_with_paths.is_empty() {
                            unmatched_paths.push(line.to_string());
                            matched = true;
                            break;
                        }

                        // If only one match is left, add its ID to matched_ids and break
                        if matches_with_paths.len() == 1 {
                            let file = matches_with_paths[0].0;
                            matched_ids.push(file.id);
                            matched_files.entry(file.id).or_insert_with(|| file.clone());
                            matched = true;
                            break;
                        }
                    }

                    // If still multiple matches exist, select the one with the highest ID
                    if !matched {
                        if matches_with_paths.len() > 1 {
                            ambiguous_paths.push(line.to_string());
                        }
                        if let Some((file, _)) =
                            matches_with_paths.into_iter().max_by_key(|(f, _)| f.id)
                        {
                            matched_ids.push(file.id);
                            matched_files.entry(file.id).or_insert_with(|| file.clone());
                        } else {
                            unmatched_paths.push(line.to_string());
                        }
                    }
                }
            }
        } else {
            // If no file name could be extracted, add the path to unmatched_paths
            unmatched_paths.push(line.to_string());
        }
    }

    // Return the result containing matched file IDs and unmatched paths
    Ok((
        PlaylistImportResult {
            matched_ids,
            unmatched_paths,
            ambiguous_paths,
        },
        matched_files,
    ))
}

async fn create_on(
    tx: &DatabaseTransaction,
    name: String,
    group: String,
) -> Result<playlists::Model> {
    use playlists::ActiveModel;

    // Create a new playlist active model
    let new_playlist = ActiveModel {
        name: ActiveValue::Set(name.clone()),
        group: ActiveValue::Set(group),
        source_uuid: ActiveValue::Set(
            Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("RUNE_PLAYLIST::{name}::{}", Utc::now().to_rfc3339()).as_bytes(),
            )
            .to_string(),
        ),
        ..Default::default()
    };

    // Insert the new playlist into the database
    let inserted_playlist = new_playlist.insert(tx).await?;

    add_term(
        tx,
        CollectionQueryType::Playlist,
        inserted_playlist.id,
        &name.clone(),
    )
    .await?;

    Ok(inserted_playlist)
}
async fn author(
    tx: &DatabaseTransaction,
    store: &SeaOrmSyncStore,
    collection: Collection,
    id: &str,
) -> Result<()> {
    author_source_on(
        tx,
        store,
        ObjectKey {
            collection,
            id: id.parse()?,
        },
    )
    .await
}

pub async fn create_playlist(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    name: String,
    group: String,
) -> Result<playlists::Model> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = create_on(&tx, name, group).await?;
    author(&tx, store, Collection::Playlists, &row.source_uuid).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn update_playlist(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    id: i32,
    name: Option<String>,
    group: Option<String>,
) -> Result<playlists::Model> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let old = playlists::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "playlist" })?;
    let mut active: playlists::ActiveModel = old.into();
    if let Some(v) = name {
        active.name = Set(v);
    }
    if let Some(v) = group {
        active.group = Set(v);
    }
    let row = active.update(&tx).await?;
    add_term(&tx, CollectionQueryType::Playlist, id, &row.name).await?;
    author(&tx, store, Collection::Playlists, &row.source_uuid).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn remove_playlist(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    id: i32,
) -> Result<()> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = playlists::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "playlist" })?;
    playlists::Entity::delete_by_id(id).exec(&tx).await?;
    remove_term(&tx, CollectionQueryType::Playlist, id).await?;
    store
        .author_on(
            &tx,
            ObjectKey {
                collection: Collection::Playlists,
                id: row.source_uuid.parse()?,
            },
            None,
        )
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn add_on(
    tx: &DatabaseTransaction,
    store: &SeaOrmSyncStore,
    playlist_uuid: &str,
    track_uuid: &str,
    position: i32,
) -> Result<media_file_playlists::Model> {
    let entry = media_file_playlists::ActiveModel {
        playlist_uuid: Set(playlist_uuid.to_owned()),
        track_uuid: Set(track_uuid.to_owned()),
        position: Set(position),
        source_uuid: Set(Uuid::new_v4().to_string()),
        ..Default::default()
    };
    let row = media_file_playlists::Entity::insert(entry)
        .exec_with_returning(tx)
        .await?;
    author(tx, store, Collection::PlaylistEntries, &row.source_uuid).await?;
    Ok(row)
}

pub async fn add_item_to_playlist(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    playlist_id: i32,
    file_id: i32,
    position: Option<i32>,
) -> Result<media_file_playlists::Model> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let parent_uuid: String = playlists::Entity::find_by_id(playlist_id)
        .select_only()
        .column(playlists::Column::SourceUuid)
        .into_tuple()
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "playlist" })?;
    let file_uuid: String = media_files::Entity::find_by_id(file_id)
        .select_only()
        .column(media_files::Column::SourceUuid)
        .into_tuple()
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "file" })?;
    let position = match position {
        Some(p) => p,
        None => {
            let max_pos: Option<i32> = media_file_playlists::Entity::find()
                .filter(media_file_playlists::Column::PlaylistUuid.eq(&parent_uuid))
                .select_only()
                .column_as(media_file_playlists::Column::Position.max(), "max_pos")
                .into_tuple()
                .one(&tx)
                .await?
                .flatten();
            max_pos
                .map(|p| p.checked_add(1).context("playlist position exhausted"))
                .transpose()?
                .unwrap_or(0)
        }
    };
    let row = add_on(&tx, store, &parent_uuid, &file_uuid, position).await?;
    tx.commit().await?;
    Ok(row)
}

async fn find_occurrence(
    tx: &DatabaseTransaction,
    playlist_id: i32,
    occurrence_id: Uuid,
) -> Result<media_file_playlists::Model> {
    ensure!(
        !occurrence_id.is_nil(),
        ExpectedError::InvalidInput {
            detail: "invalid playlist occurrence".into(),
        }
    );
    let parent_uuid: String = playlists::Entity::find_by_id(playlist_id)
        .select_only()
        .column(playlists::Column::SourceUuid)
        .into_tuple()
        .one(tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "playlist" })?;
    media_file_playlists::Entity::find()
        .filter(media_file_playlists::Column::PlaylistUuid.eq(parent_uuid))
        .filter(media_file_playlists::Column::SourceUuid.eq(occurrence_id.to_string()))
        .one(tx)
        .await?
        .ok_or(ExpectedError::NotFound {
            what: "playlist occurrence",
        })
        .map_err(Into::into)
}

pub async fn remove_item_from_playlist(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    playlist_id: i32,
    occurrence_id: Uuid,
) -> Result<()> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = find_occurrence(&tx, playlist_id, occurrence_id).await?;
    media_file_playlists::Entity::delete_by_id(row.id)
        .exec(&tx)
        .await?;
    store
        .author_on(
            &tx,
            ObjectKey {
                collection: Collection::PlaylistEntries,
                id: occurrence_id,
            },
            None,
        )
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn reorder_playlist_item_position(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    playlist_id: i32,
    occurrence_id: Uuid,
    position: i32,
) -> Result<()> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = find_occurrence(&tx, playlist_id, occurrence_id).await?;
    if row.position != position {
        let mut active: media_file_playlists::ActiveModel = row.into();
        active.position = Set(position);
        let row = active.update(&tx).await?;
        author(&tx, store, Collection::PlaylistEntries, &row.source_uuid).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn import_on(
    tx: &DatabaseTransaction,
    store: &SeaOrmSyncStore,
    parent: &playlists::Model,
    lines: &[String],
) -> Result<PlaylistImportResult> {
    use crate::sync::model::{PendingAuthor, author_sources_on};

    let (result, matched_files) = resolve_m3u8_with_models(tx, lines).await?;
    if result.matched_ids.is_empty() {
        return Ok(result);
    }

    let mut active_entries = Vec::with_capacity(result.matched_ids.len());
    let mut pending_authors = Vec::with_capacity(result.matched_ids.len());
    for (position, id) in result.matched_ids.iter().enumerate() {
        let file = matched_files
            .get(id)
            .ok_or(ExpectedError::NotFound { what: "file" })?;
        let source_uuid = Uuid::new_v4();
        active_entries.push(media_file_playlists::ActiveModel {
            playlist_uuid: Set(parent.source_uuid.clone()),
            track_uuid: Set(file.source_uuid.clone()),
            position: Set(i32::try_from(position)?),
            source_uuid: Set(source_uuid.to_string()),
            ..Default::default()
        });
        pending_authors.push(PendingAuthor::Source(ObjectKey {
            collection: Collection::PlaylistEntries,
            id: source_uuid,
        }));
    }

    for chunk in active_entries.chunks(500) {
        media_file_playlists::Entity::insert_many(chunk.to_vec())
            .exec_without_returning(tx)
            .await?;
    }
    author_sources_on(tx, store, &pending_authors).await?;
    Ok(result)
}

pub async fn import_m3u8_to_playlist(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    playlist_id: i32,
    path: &Path,
) -> Result<PlaylistImportResult> {
    let lines = parse_m3u8_lines(&read_to_string(path).await?);
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let parent = playlists::Entity::find_by_id(playlist_id)
        .one(&tx)
        .await?
        .ok_or(ExpectedError::NotFound { what: "playlist" })?;
    let result = import_on(&tx, store, &parent, &lines).await?;
    tx.commit().await?;
    Ok(result)
}

pub async fn create_m3u8_playlist(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    name: String,
    group: String,
    path: &Path,
) -> Result<(playlists::Model, PlaylistImportResult)> {
    let lines = parse_m3u8_lines(&read_to_string(path).await?);
    create_m3u8_playlist_from_lines(db, store, name, group, lines).await
}

pub async fn create_m3u8_playlist_from_lines(
    db: &DatabaseConnection,
    store: &SeaOrmSyncStore,
    name: String,
    group: String,
    lines: Vec<String>,
) -> Result<(playlists::Model, PlaylistImportResult)> {
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    let row = create_on(&tx, name, group).await?;
    author(&tx, store, Collection::Playlists, &row.source_uuid).await?;
    let result = import_on(&tx, store, &row, &lines).await?;
    tx.commit().await?;
    Ok((row, result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::fixtures::{memory_database, open_library};
    use sea_orm::{ActiveModelTrait, QueryOrder, Set};

    #[tokio::test]
    async fn import_on_batches_entries_and_preserves_order_and_sync_authors() -> Result<()> {
        let actor = Uuid::new_v4();
        let db = memory_database(actor).await?;
        let library = open_library(db.clone(), actor, None).await?;
        let store = library.record_store();

        let mut inserted_files = Vec::new();
        for idx in 0..3 {
            let file = media_files::ActiveModel {
                file_name: Set(format!("track_{idx}.flac")),
                directory: Set("album".to_owned()),
                extension: Set("flac".to_owned()),
                file_hash: Set(format!("hash-{idx}")),
                last_modified: Set("0".to_owned()),
                change_token: Set(None),
                cover_art_uuid: Set(None),
                cover_art_checked_at: Set(None),
                sample_rate: Set(44_100),
                duration: Set(sea_orm::prelude::Decimal::from(120)),
                local_available: Set(true),
                content_hash: Set(None),
                content_size: Set(None),
                source_uuid: Set(Uuid::new_v4().to_string()),
                ..Default::default()
            }
            .insert(&db)
            .await?;
            inserted_files.push(file);
        }

        // Include reversed order, a duplicate line, and an unmatched line.
        let lines = vec![
            "album/track_2.flac".to_owned(),
            "album/track_0.flac".to_owned(),
            "album/track_2.flac".to_owned(),
            "album/missing.flac".to_owned(),
            "album/track_1.flac".to_owned(),
        ];

        let (playlist, result) = create_m3u8_playlist_from_lines(
            &db,
            &store,
            "Imported".to_owned(),
            "Mixes".to_owned(),
            lines,
        )
        .await?;

        assert_eq!(
            result.matched_ids,
            vec![
                inserted_files[2].id,
                inserted_files[0].id,
                inserted_files[2].id,
                inserted_files[1].id,
            ]
        );
        assert_eq!(
            result.unmatched_paths,
            vec!["album/missing.flac".to_owned()]
        );

        let entries = media_file_playlists::Entity::find()
            .filter(media_file_playlists::Column::PlaylistUuid.eq(&playlist.source_uuid))
            .order_by_asc(media_file_playlists::Column::Position)
            .all(&db)
            .await?;
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].track_uuid, inserted_files[2].source_uuid);
        assert_eq!(entries[0].position, 0);
        assert_eq!(entries[1].track_uuid, inserted_files[0].source_uuid);
        assert_eq!(entries[1].position, 1);
        assert_eq!(entries[2].track_uuid, inserted_files[2].source_uuid);
        assert_eq!(entries[2].position, 2);
        assert_eq!(entries[3].track_uuid, inserted_files[1].source_uuid);
        assert_eq!(entries[3].position, 3);

        for entry in entries {
            let key = ObjectKey {
                collection: Collection::PlaylistEntries,
                id: entry.source_uuid.parse()?,
            };
            let record = store.get_on(&db, &key).await?;
            assert!(record.is_some_and(|r| r.value.is_some()));
        }

        db.close().await?;
        Ok(())
    }
}
