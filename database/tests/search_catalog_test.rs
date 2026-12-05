use anyhow::Result;
use database::actions::collection::CollectionQueryType;
use database::actions::maintenance::run_database_maintenance;
use database::actions::metadata::author_indexed_track_row;
use database::actions::search::search_for;
use database::entities::{
    audio_artists, media_files, portable_albums, portable_artists, source_tags, track_album_sources,
};
use database::test_fixtures::fixtures;
use migration::catalog_identity::{self, ParentKind};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Set, TransactionTrait};
use uuid::Uuid;

async fn seed_track(db: &sea_orm::DatabaseConnection) -> Result<(i32, Uuid, Uuid, Uuid)> {
    let track_id = Uuid::from_u128(1);
    let artist_id = catalog_identity::parent(ParentKind::Artist, "Aurora");
    let album_id = catalog_identity::parent(ParentKind::Album, "Nightfall");
    media_files::Entity::insert(media_files::ActiveModel {
        source_uuid: Set(track_id.to_string()),
        file_name: Set("song.flac".into()),
        directory: Set("/music".into()),
        extension: Set("flac".into()),
        file_hash: Set("file-hash".into()),
        last_modified: Set("2026-01-01".into()),
        sample_rate: Set(44100),
        duration: Set(rust_decimal::Decimal::ONE),
        local_available: Set(true),
        content_hash: Set(Some("a".repeat(64))),
        content_size: Set(Some(1024)),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    let file = media_files::Entity::find()
        .filter(media_files::Column::SourceUuid.eq(track_id.to_string()))
        .one(db)
        .await?
        .expect("seeded track");
    for (position, key, value) in [
        (0, "track_title", "Nebula"),
        (1, "artist", "Aurora"),
        (2, "album", "Nightfall"),
        (3, "ident_isrc", "USABC1234567"),
        (4, "ident_catalog_number", "CAT-99"),
    ] {
        source_tags::Entity::insert(source_tags::ActiveModel {
            file_id: Set(file.id),
            position: Set(position),
            meta_key: Set(key.into()),
            meta_value: Set(value.into()),
            source_uuid: Set(Uuid::from_u128(100 + position as u128).to_string()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
    }
    portable_artists::Entity::insert(portable_artists::ActiveModel {
        source_uuid: Set(artist_id.to_string()),
        name: Set("Aurora".into()),
        group: Set("M".into()),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    portable_albums::Entity::insert(portable_albums::ActiveModel {
        source_uuid: Set(album_id.to_string()),
        name: Set("Nightfall".into()),
        group: Set("M".into()),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    track_album_sources::Entity::insert(track_album_sources::ActiveModel {
        track_uuid: Set(track_id.to_string()),
        album_uuid: Set(album_id.to_string()),
        track_number: Set(Some(1)),
        source_uuid: Set(
            catalog_identity::membership(track_id, ParentKind::Album, album_id).to_string(),
        ),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    audio_artists::Entity::insert(audio_artists::ActiveModel {
        track_uuid: Set(track_id.to_string()),
        artist_uuid: Set(artist_id.to_string()),
        source_uuid: Set(
            catalog_identity::membership(track_id, ParentKind::Artist, artist_id).to_string(),
        ),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    Ok((file.id, track_id, artist_id, album_id))
}

async fn seed_album_catalog(
    db: &sea_orm::DatabaseConnection,
    file_id: i32,
    track_id: Uuid,
    album_id: Uuid,
) -> Result<()> {
    db.execute_unprepared(&format!(
        "INSERT INTO music_metadata_editions (id, directory_path, needs_review) \
         VALUES ('{album_id}', '/music', 0);
         INSERT INTO music_metadata_discs (id, album_id, disc_number) \
         VALUES ('disc-1', '{album_id}', 1);
         INSERT INTO music_metadata_recordings (id) VALUES ('recording-1');
         INSERT INTO music_metadata_audio \
         (file_id, id, disc_id, recording_id, title, track_title_key, import_date) \
         VALUES ({file_id}, '{track_id}', 'disc-1', 'recording-1', 'Nebula', 'nebula', '2026-01-01');
         INSERT INTO music_metadata_album_evidence \
         (file_id, title, title_priority, version_priority, catalog_number) \
         VALUES ({file_id}, 'Nightfall', 0, 0, 'CAT-99');
         INSERT INTO music_metadata_album_summaries (album_id, title, catalog_number, track_count) \
         VALUES ('{album_id}', 'Nightfall', 'CAT-99', 1);
         INSERT INTO music_metadata_browse_handles (kind, source_uuid) VALUES ('album', '{album_id}');"
    ))
    .await?;
    Ok(())
}

async fn prepared_library() -> Result<(sea_orm::DatabaseConnection, i32, i64)> {
    let node = Uuid::new_v4();
    let db = fixtures::memory_database(node).await?;
    let library = fixtures::open_library(db.clone(), node, None).await?;
    let store = library.record_store();

    let (file_id, track_id, _artist_id, album_id) = seed_track(&db).await?;
    let file = media_files::Entity::find_by_id(file_id)
        .one(&db)
        .await?
        .unwrap();
    let tx = db.begin().await?;
    store.lock(&tx).await?;
    author_indexed_track_row(&tx, &store, file).await?;
    tx.commit().await?;

    seed_album_catalog(&db, file_id, track_id, album_id).await?;
    run_database_maintenance(&db, &store).await?;

    let album_browse_id = i64::from(
        portable_albums::Entity::find()
            .one(&db)
            .await?
            .expect("seeded album")
            .id,
    );
    Ok((db, file_id, album_browse_id))
}

#[tokio::test]
async fn track_is_findable_by_artist_name() -> Result<()> {
    let (db, file_id, _) = prepared_library().await?;
    let found = search_for(&db, "Aurora", Some(vec![CollectionQueryType::Track]), 30).await?;
    assert!(
        found
            .get(&CollectionQueryType::Track)
            .is_some_and(|ids| ids.contains(&i64::from(file_id))),
        "track must be findable by its artist name, got {found:?}"
    );
    Ok(())
}

#[tokio::test]
async fn track_is_findable_by_isrc() -> Result<()> {
    let (db, file_id, _) = prepared_library().await?;
    let found = search_for(
        &db,
        "USABC1234567",
        Some(vec![CollectionQueryType::Track]),
        30,
    )
    .await?;
    assert!(
        found
            .get(&CollectionQueryType::Track)
            .is_some_and(|ids| ids.contains(&i64::from(file_id))),
        "track must be findable by its ISRC, got {found:?}"
    );
    Ok(())
}

#[tokio::test]
async fn album_is_findable_by_catalog_number() -> Result<()> {
    let (db, _, album_browse_id) = prepared_library().await?;
    let found = search_for(&db, "CAT-99", Some(vec![CollectionQueryType::Album]), 30).await?;
    assert!(
        found
            .get(&CollectionQueryType::Album)
            .is_some_and(|ids| ids.contains(&album_browse_id)),
        "album must be findable by its catalog number, got {found:?}"
    );
    Ok(())
}
