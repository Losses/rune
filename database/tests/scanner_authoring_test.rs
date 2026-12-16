use anyhow::Result;
use database::test_fixtures::fixtures;
use database::{
    actions::{
        index::{index_audio_library, index_media_files},
        metadata::{author_indexed_track_row, scan_audio_file, sync_file_descriptions},
    },
    entities::{
        audio_artists as media_file_artists, media_file_genres, media_files,
        portable_albums as albums, track_album_sources as media_file_albums,
    },
    sync::{
        SeaOrmSyncStore,
        model::{Collection, ObjectKey},
    },
};
use fsio::FsIo;
use metadata::describe::describe_file;
use sea_orm::{ColumnTrait, ConnectionTrait, Database, EntityTrait, PaginatorTrait, QueryFilter};
use std::fs;
use std::fs::File;
use std::time as std_time;
use std::time::Duration;
use sync_orm::causal_progress;
use uuid::Uuid;

#[tokio::test]
async fn single_file_scan_uses_the_resolved_library_root() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Music");
    let album = root.join("Album");
    fs::create_dir_all(&album)?;
    let track = album.join("song.ogg");
    fs::copy(fixtures::audio_fixture(), &track)?;
    // Unlike an 8.3 alias, this alternate spelling exists on every filesystem.
    let alias = album.join("..");
    let node = Uuid::new_v4();
    let db = fixtures::memory_database(node).await?;
    let store = SeaOrmSyncStore::create_empty(db.clone(), Uuid::new_v4(), node).await?;
    let fs = FsIo::new();
    let id = scan_audio_file(&fs, &db, &node.to_string(), &alias, &track, &store).await?;
    let row = media_files::Entity::find_by_id(id).one(&db).await?.unwrap();
    assert_eq!(row.directory, "Album");
    assert_eq!(row.file_name, "song.ogg");

    let outside = temp.path().join("outside.ogg");
    fs::copy(&track, &outside)?;
    assert!(
        scan_audio_file(&fs, &db, &node.to_string(), &alias, &outside, &store)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn journal_failure_rolls_back_scanned_file() -> Result<()> {
    let node = Uuid::from_u128(1);
    let db = fixtures::memory_database(node).await?;
    let store = SeaOrmSyncStore::create_empty(db.clone(), Uuid::from_u128(2), node).await?;
    let fs = FsIo::new();
    let root = fs.canonicalize(&fixtures::asset_directory())?.path;
    let audio = fs.canonicalize(&root.join("startup_0.ogg"))?;
    let mut descriptions = vec![Some(describe_file(&fs, &audio, &Some(root))?)];
    db.execute_unprepared("CREATE TRIGGER reject_journal BEFORE INSERT ON sync_journal BEGIN SELECT RAISE(ABORT, 'test failure'); END").await?;
    assert!(
        sync_file_descriptions(
            &fs,
            &db,
            &node.to_string(),
            &mut descriptions,
            false,
            &store
        )
        .await
        .is_err()
    );
    assert_eq!(media_files::Entity::find().count(&db).await?, 0);
    db.execute_unprepared("DROP TRIGGER reject_journal").await?;
    sync_file_descriptions(
        &fs,
        &db,
        &node.to_string(),
        &mut descriptions,
        false,
        &store,
    )
    .await?;
    assert_eq!(media_files::Entity::find().count(&db).await?, 1);
    assert_eq!(
        causal_progress::head_on(&db, store.namespace())
            .await?
            .sequence,
        1
    );
    let file = media_files::Entity::find().one(&db).await?.unwrap();
    db.execute_unprepared("CREATE TRIGGER reject_album_journal BEFORE INSERT ON sync_journal BEGIN SELECT RAISE(ABORT, 'test failure'); END").await?;
    assert!(
        index_audio_library(&db, &node.to_string(), 50, None, &store)
            .await
            .is_err()
    );
    assert_eq!(
        albums::Entity::find()
            .filter(albums::Column::Name.is_not_null())
            .count(&db)
            .await?,
        0
    );
    assert_eq!(media_file_albums::Entity::find().count(&db).await?, 0);
    db.execute_unprepared("DROP TRIGGER reject_album_journal")
        .await?;
    index_audio_library(&db, &node.to_string(), 50, None, &store).await?;
    let indexed_count = causal_progress::head_on(&db, store.namespace())
        .await?
        .sequence;
    assert!(indexed_count >= 3);
    assert!(
        store
            .get_on(
                &db,
                &ObjectKey {
                    collection: Collection::TrackAlbums,
                    id: file.source_uuid.parse()?
                }
            )
            .await?
            .is_some()
    );
    let artists_before = media_file_artists::Entity::find().all(&db).await?;
    let genres_before = media_file_genres::Entity::find().all(&db).await?;
    sync_file_descriptions(&fs, &db, &node.to_string(), &mut descriptions, true, &store).await?;
    index_media_files(&db, &node.to_string(), vec![file.id], None, &store).await?;
    assert_eq!(
        media_file_artists::Entity::find().all(&db).await?,
        artists_before
    );
    assert_eq!(
        media_file_genres::Entity::find().all(&db).await?,
        genres_before
    );
    assert_eq!(
        causal_progress::head_on(&db, store.namespace())
            .await?
            .sequence,
        indexed_count,
        "forced rescanning and indexing unchanged metadata must not author changes"
    );

    Ok(())
}

#[tokio::test]
async fn index_reads_metadata_after_acquiring_replica_lock() -> Result<()> {
    use database::actions::{index::index_media_files, metadata::scan_audio_file};
    use database::entities::{
        audio_artists as media_file_artists, genres, media_file_genres, portable_albums as albums,
        portable_artists as artists, source_tags as media_metadata,
        track_album_sources as media_file_albums,
    };
    use database::sync::model::Payload;
    use sea_orm::Set;
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    migration::up_with_actor(&db, Some(&actor.to_string()), None).await?;
    let library = fixtures::open_library(db.clone(), actor, None).await?;
    let store = library.record_store();
    let root = FsIo::new().canonicalize(&fixtures::asset_directory())?.path;
    let file_id = scan_audio_file(
        &FsIo::new(),
        &db,
        &actor.to_string(),
        &root,
        &root.join("startup_0.ogg"),
        &store,
    )
    .await?;
    media_metadata::Entity::delete_many()
        .filter(media_metadata::Column::FileId.eq(file_id))
        .exec(&db)
        .await?;
    for (position, key) in ["artist", "album", "genre"].into_iter().enumerate() {
        media_metadata::Entity::insert(media_metadata::ActiveModel {
            file_id: Set(file_id),
            meta_key: Set(key.into()),
            meta_value: Set(format!("old {key}")),
            source_uuid: Set(Uuid::new_v4().to_string()),
            position: Set(position as i32),
            ..Default::default()
        })
        .exec(&db)
        .await?;
    }
    // SQLite triggers inject a deterministic source change at lock acquisition.
    // The trigger cannot be represented by SeaORM entity operations.
    db.execute_unprepared("CREATE TRIGGER change_tags_at_replica_lock AFTER UPDATE OF head ON sync_meta WHEN NEW.head = OLD.head BEGIN
        UPDATE music_metadata_credits SET credited_as = 'new artist' WHERE scope = 2 AND role = 'Primary Artist';
        UPDATE music_metadata_album_evidence SET title = 'new album', tag_title = 'new album';
        INSERT INTO music_metadata_values (file_id, scope, field, qualifier, position, value)
            SELECT file_id, 2, 'genres', '', 0, 'new genre' FROM music_metadata_audio
            WHERE true ON CONFLICT (file_id, scope, field, qualifier, position) DO UPDATE SET value = excluded.value;
        UPDATE music_metadata_source_tags SET meta_value = CASE meta_key WHEN 'artist' THEN 'new artist' WHEN 'album' THEN 'new album' WHEN 'genre' THEN 'new genre' ELSE meta_value END;
        END").await?;
    index_media_files(&db, &actor.to_string(), vec![file_id], None, &store).await?;
    db.execute_unprepared("DROP TRIGGER change_tags_at_replica_lock")
        .await?;
    let file = media_files::Entity::find_by_id(file_id)
        .one(&db)
        .await?
        .unwrap();
    let artist_ids: Vec<_> = media_file_artists::Entity::find()
        .filter(media_file_artists::Column::TrackUuid.eq(&file.source_uuid))
        .all(&db)
        .await?
        .into_iter()
        .map(|row| row.artist_uuid)
        .collect();
    let album_ids: Vec<_> = media_file_albums::Entity::find()
        .filter(media_file_albums::Column::TrackUuid.eq(&file.source_uuid))
        .all(&db)
        .await?
        .into_iter()
        .map(|row| row.album_uuid)
        .collect();
    let genre_ids: Vec<_> = media_file_genres::Entity::find()
        .filter(media_file_genres::Column::TrackUuid.eq(&file.source_uuid))
        .all(&db)
        .await?
        .into_iter()
        .map(|row| row.genre_uuid)
        .collect();
    assert_eq!(
        artists::Entity::find()
            .filter(artists::Column::SourceUuid.is_in(artist_ids))
            .all(&db)
            .await?
            .into_iter()
            .map(|row| row.name)
            .collect::<Vec<_>>(),
        vec!["new artist"]
    );
    assert_eq!(
        albums::Entity::find()
            .filter(albums::Column::SourceUuid.is_in(album_ids))
            .all(&db)
            .await?
            .into_iter()
            .map(|row| row.name)
            .collect::<Vec<_>>(),
        vec!["new album"]
    );
    assert_eq!(
        genres::Entity::find()
            .filter(genres::Column::SourceUuid.is_in(genre_ids))
            .all(&db)
            .await?
            .into_iter()
            .map(|row| row.name)
            .collect::<Vec<_>>(),
        vec!["NEW GENRE"]
    );
    let file = media_files::Entity::find_by_id(file_id)
        .one(&db)
        .await?
        .unwrap();
    assert!(
        artists::Entity::find()
            .filter(artists::Column::Name.eq("old artist"))
            .one(&db)
            .await?
            .is_none()
    );
    assert!(
        albums::Entity::find()
            .filter(albums::Column::Name.eq("old album"))
            .one(&db)
            .await?
            .is_none()
    );
    assert!(
        genres::Entity::find()
            .filter(genres::Column::Name.eq("OLD GENRE"))
            .one(&db)
            .await?
            .is_none()
    );
    let record = library
        .get(&ObjectKey {
            collection: Collection::Tracks,
            id: file.source_uuid.parse()?,
        })
        .await?
        .unwrap();
    let Some(Payload::Track(track)) = record.value else {
        panic!("missing track assignment")
    };
    for key in ["artist", "album", "genre"] {
        assert!(
            track
                .metadata
                .iter()
                .any(|tag| tag.key == key && tag.value == format!("new {key}"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn untitled_track_is_searchable_after_authoring() -> Result<()> {
    use database::actions::collection::CollectionQueryType;
    use database::{
        actions::{metadata::scan_audio_file, search::search_for},
        entities::source_tags as media_metadata,
    };
    use sea_orm::{ActiveModelTrait, ColumnTrait, QueryFilter, QueryOrder, Set, TransactionTrait};
    let node = Uuid::new_v4();
    let db = fixtures::memory_database(node).await?;
    let store = SeaOrmSyncStore::create_empty(db.clone(), Uuid::new_v4(), node).await?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("unusualfallback.ogg");
    fs::copy(fixtures::audio_fixture(), &path)?;
    let id = scan_audio_file(
        &FsIo::new(),
        &db,
        &node.to_string(),
        dir.path(),
        &path,
        &store,
    )
    .await?;
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    media_metadata::Entity::delete_many()
        .filter(media_metadata::Column::FileId.eq(id))
        .filter(media_metadata::Column::MetaKey.eq("track_title"))
        .exec(&tx)
        .await?;
    // A record without a title tag keeps its other tags in contiguous positions.
    let rest = media_metadata::Entity::find()
        .filter(media_metadata::Column::FileId.eq(id))
        .order_by_asc(media_metadata::Column::Position)
        .all(&tx)
        .await?;
    for (position, tag) in rest.into_iter().enumerate() {
        let mut tag: media_metadata::ActiveModel = tag.into();
        tag.position = Set(i32::try_from(position)?);
        tag.update(&tx).await?;
    }
    let file = media_files::Entity::find_by_id(id).one(&tx).await?.unwrap();
    author_indexed_track_row(&tx, &store, file).await?;
    tx.commit().await?;
    let found = search_for(
        &db,
        "unusualfallback",
        Some(vec![CollectionQueryType::Track]),
        30,
    )
    .await?;
    assert!(
        found
            .get(&CollectionQueryType::Track)
            .is_some_and(|ids| ids.contains(&i64::from(id)))
    );
    Ok(())
}

#[tokio::test]
async fn ordinary_scan_retries_failed_album_indexing() -> Result<()> {
    use database::actions::metadata::{MissingHostFilePolicy, ScanOptions, scan_audio_library};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.ogg");
    fs::copy(fixtures::audio_fixture(), &path)?;
    // A file modified moments ago has no change token yet and is scanned again, so the
    // file gets a settled time, earlier than the replacement's so the two tokens differ.
    File::options()
        .write(true)
        .open(&path)?
        .set_modified(std_time::UNIX_EPOCH + Duration::from_secs(1_600_000_000))?;
    let node = Uuid::new_v4();
    let db = fixtures::memory_database(node).await?;
    let store = SeaOrmSyncStore::create_empty(db.clone(), Uuid::new_v4(), node).await?;
    let fs = FsIo::new();
    let node_id = node.to_string();
    let scan = || {
        scan_audio_library(
            &fs,
            &db,
            &node_id,
            dir.path(),
            ScanOptions {
                cleanup: false,
                force: false,
                missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
                cancel_token: None,
            },
            |_, _| {},
            &store,
        )
    };

    // Give the initial track album evidence. The replacement fixture has none.
    db.execute_unprepared("CREATE TRIGGER initial_album AFTER INSERT ON music_metadata_album_evidence BEGIN UPDATE music_metadata_album_evidence SET title = 'First album', tag_title = 'First album' WHERE file_id = NEW.file_id; END").await?;
    // Without an album tag, the track's album is named after its folder.
    let folder = dir.path().file_name().unwrap().to_str().unwrap().to_owned();
    for expected_album in ["First album", folder.as_str()] {
        if expected_album == folder {
            db.execute_unprepared("DROP TRIGGER initial_album").await?;
            fs::copy(fixtures::audio_fixture_at(1), &path)?;
            File::options()
                .write(true)
                .open(&path)?
                .set_modified(std_time::UNIX_EPOCH + Duration::from_secs(1_700_000_000))?;
        }
        db.execute_unprepared("CREATE TRIGGER reject_album BEFORE INSERT ON music_metadata_albums WHEN NEW.portable_title IS NOT NULL BEGIN SELECT RAISE(ABORT, 'album failure'); END").await?;
        assert_eq!(scan().await?, 0);
        db.execute_unprepared("DROP TRIGGER reject_album").await?;
        assert_eq!(scan().await?, 1);
        let file = media_files::Entity::find().one(&db).await?.unwrap();
        let assignment = media_file_albums::Entity::find().one(&db).await?.unwrap();
        let album = albums::Entity::find()
            .filter(albums::Column::SourceUuid.eq(&assignment.album_uuid))
            .one(&db)
            .await?
            .unwrap();
        assert_eq!(album.name, expected_album);
        assert_eq!(assignment.track_uuid, file.source_uuid);
        assert!(
            store
                .get_on(
                    &db,
                    &ObjectKey {
                        collection: Collection::TrackAlbums,
                        id: file.source_uuid.parse()?
                    }
                )
                .await?
                .is_some()
        );
        let head = causal_progress::head_on(&db, store.namespace())
            .await?
            .sequence;
        assert_eq!(scan().await?, 0);
        assert_eq!(
            causal_progress::head_on(&db, store.namespace())
                .await?
                .sequence,
            head
        );
    }
    Ok(())
}
