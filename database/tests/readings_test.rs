//! The letters artists and albums are listed under, from their names and the tags of their files.

use std::time::Instant;

use anyhow::Result;
use database::actions::collection::{CollectionQuery, CollectionQueryListMode};
use database::actions::readings::{readings_outdated, refresh_readings};
use database::actions::utils::generate_group_name;
use database::entities::{
    audio_artists, collection_readings, media_files, portable_albums, portable_artists,
    source_tags, track_album_sources,
};
use database::test_fixtures::fixtures;
use migration::catalog_identity::{self, ParentKind};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, Set, Statement,
    sea_query::OnConflict,
};
use uuid::Uuid;

async fn library() -> Result<DatabaseConnection> {
    fixtures::memory_database(Uuid::new_v4()).await
}

async fn add_artist(db: &DatabaseConnection, name: &str) -> Result<Uuid> {
    let id = catalog_identity::parent(ParentKind::Artist, name);
    portable_artists::Entity::insert(portable_artists::ActiveModel {
        source_uuid: Set(id.to_string()),
        name: Set(name.to_owned()),
        group: Set(generate_group_name(name)),
        ..Default::default()
    })
    .on_conflict(
        OnConflict::column(portable_artists::Column::SourceUuid)
            .do_nothing()
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    Ok(id)
}

/// Add song `number` by `artists`, each in an `artist` tag of its own, with `tags` after them.
async fn add_song(
    db: &DatabaseConnection,
    number: u32,
    artists: &[&str],
    album: &str,
    tags: &[(&str, &str)],
) -> Result<()> {
    let track = Uuid::from_u128(u128::from(number));
    media_files::Entity::insert(media_files::ActiveModel {
        source_uuid: Set(track.to_string()),
        file_name: Set(format!("{number}.flac")),
        directory: Set("/music".into()),
        extension: Set("flac".into()),
        file_hash: Set(format!("hash-{number}")),
        last_modified: Set("2026-01-01".into()),
        sample_rate: Set(44100),
        duration: Set(rust_decimal::Decimal::ONE),
        local_available: Set(true),
        content_hash: Set(Some(format!("{number:064x}"))),
        content_size: Set(Some(1024)),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    let file = media_files::Entity::find()
        .filter(media_files::Column::SourceUuid.eq(track.to_string()))
        .one(db)
        .await?
        .expect("the song that was added");

    let artist_tags = artists.iter().map(|name| ("artist", *name));
    for (position, (key, value)) in artist_tags.chain(tags.iter().copied()).enumerate() {
        source_tags::Entity::insert(source_tags::ActiveModel {
            file_id: Set(file.id),
            position: Set(i32::try_from(position)?),
            meta_key: Set(key.into()),
            meta_value: Set(value.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
    }
    for name in artists {
        let artist = add_artist(db, name).await?;
        audio_artists::Entity::insert(audio_artists::ActiveModel {
            track_uuid: Set(track.to_string()),
            artist_uuid: Set(artist.to_string()),
            source_uuid: Set(
                catalog_identity::membership(track, ParentKind::Artist, artist).to_string(),
            ),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
    }
    let album_id = catalog_identity::parent(ParentKind::Album, album);
    portable_albums::Entity::insert(portable_albums::ActiveModel {
        source_uuid: Set(album_id.to_string()),
        name: Set(album.to_owned()),
        group: Set(generate_group_name(album)),
        ..Default::default()
    })
    .on_conflict(
        OnConflict::column(portable_albums::Column::SourceUuid)
            .do_nothing()
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    track_album_sources::Entity::insert(track_album_sources::ActiveModel {
        track_uuid: Set(track.to_string()),
        album_uuid: Set(album_id.to_string()),
        track_number: Set(Some(1)),
        source_uuid: Set(track.to_string()),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}

async fn saved_letter(
    db: &DatabaseConnection,
    kind: ParentKind,
    name: &str,
) -> Result<Option<String>> {
    let id = catalog_identity::parent(kind, name).to_string();
    Ok(collection_readings::Entity::find()
        .filter(collection_readings::Column::SourceUuid.eq(id))
        .one(db)
        .await?
        .map(|row| row.group))
}

async fn artist_letter(db: &DatabaseConnection, name: &str) -> Result<Option<String>> {
    saved_letter(db, ParentKind::Artist, name).await
}

/// How many rows each table of the synchronization has.
async fn sync_rows(db: &DatabaseConnection) -> Result<Vec<(String, i64)>> {
    let backend = db.get_database_backend();
    let tables = db
        .query_all_raw(Statement::from_string(
            backend,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'sync~_%' ESCAPE '~' ORDER BY name",
        ))
        .await?;
    let mut counts = Vec::new();
    for table in tables {
        let name: String = table.try_get("", "name")?;
        let row = db
            .query_one_raw(Statement::from_string(
                backend,
                format!("SELECT COUNT(*) AS n FROM \"{name}\""),
            ))
            .await?
            .expect("a count is one row");
        counts.push((name, row.try_get("", "n")?));
    }
    Ok(counts)
}

#[tokio::test]
async fn fills_letters_from_names_and_tags() -> Result<()> {
    let db = library().await?;
    add_song(&db, 1, &["宇多田ヒカル"], "First Love", &[]).await?;
    add_song(
        &db,
        2,
        &["中島美嘉"],
        "TRUE",
        &[("sort_artist", "Nakashima, Mika")],
    )
    .await?;
    add_song(&db, 3, &["Aurora"], "Nightfall", &[]).await?;

    assert_eq!(refresh_readings(&db).await?, 2);
    assert_eq!(
        artist_letter(&db, "宇多田ヒカル").await?.as_deref(),
        Some("U")
    );
    assert_eq!(artist_letter(&db, "中島美嘉").await?.as_deref(), Some("N"));
    assert_eq!(artist_letter(&db, "Aurora").await?, None);
    assert_eq!(refresh_readings(&db).await?, 0);
    Ok(())
}

#[tokio::test]
async fn song_titles_count_as_clues() -> Result<()> {
    let db = library().await?;
    for (number, title) in ["恋", "化物", "地獄", "肌", "くだらないの中に"]
        .into_iter()
        .enumerate()
    {
        let number = u32::try_from(number)? + 1;
        add_song(
            &db,
            number,
            &["星野源"],
            "YELLOW",
            &[("track_title", title)],
        )
        .await?;
    }
    refresh_readings(&db).await?;
    assert_eq!(artist_letter(&db, "星野源").await?.as_deref(), Some("H"));
    Ok(())
}

#[tokio::test]
async fn one_sort_tag_for_two_artists_is_ignored() -> Result<()> {
    let db = library().await?;
    add_song(
        &db,
        1,
        &["椎名林檎", "宇多田ヒカル"],
        "Two",
        &[("sort_artist", "Aaa")],
    )
    .await?;
    refresh_readings(&db).await?;
    assert_eq!(artist_letter(&db, "椎名林檎").await?.as_deref(), Some("S"));
    assert_eq!(
        artist_letter(&db, "宇多田ヒカル").await?.as_deref(),
        Some("U")
    );
    Ok(())
}

#[tokio::test]
async fn an_album_takes_its_own_tag_then_its_artist() -> Result<()> {
    let db = library().await?;
    add_song(&db, 1, &["椎名林檎"], "無罪", &[("track_title", "浴室")]).await?;
    add_song(&db, 2, &["Aurora"], "群青", &[("sort_album", "Gunjou")]).await?;
    refresh_readings(&db).await?;
    assert_eq!(
        saved_letter(&db, ParentKind::Album, "無罪")
            .await?
            .as_deref(),
        Some("M")
    );
    assert_eq!(
        saved_letter(&db, ParentKind::Album, "群青")
            .await?
            .as_deref(),
        Some("G")
    );
    Ok(())
}

#[tokio::test]
async fn removed_names_leave_no_row() -> Result<()> {
    let db = library().await?;
    add_artist(&db, "宇多田ヒカル").await?;
    assert_eq!(refresh_readings(&db).await?, 1);
    portable_artists::Entity::delete_many().exec(&db).await?;
    assert_eq!(refresh_readings(&db).await?, 1);
    assert_eq!(artist_letter(&db, "宇多田ヒカル").await?, None);
    Ok(())
}

#[tokio::test]
async fn the_synced_letter_is_left_alone() -> Result<()> {
    let db = library().await?;
    add_song(&db, 1, &["宇多田ヒカル"], "無罪", &[]).await?;
    let before = sync_rows(&db).await?;
    assert!(!before.is_empty(), "no table of the synchronization found");
    refresh_readings(&db).await?;
    assert_eq!(sync_rows(&db).await?, before);
    let artist = portable_artists::Entity::find().one(&db).await?.unwrap();
    assert_eq!(artist.group, "Y");
    Ok(())
}

#[tokio::test]
async fn outdated_until_refreshed() -> Result<()> {
    let db = library().await?;
    assert!(
        !readings_outdated(&db).await?,
        "an empty library needs none"
    );
    add_artist(&db, "Aurora").await?;
    assert!(!readings_outdated(&db).await?, "nor does a plain name");
    add_artist(&db, "宇多田ヒカル").await?;
    assert!(readings_outdated(&db).await?);
    refresh_readings(&db).await?;
    assert!(!readings_outdated(&db).await?);
    collection_readings::Entity::update_many()
        .set(collection_readings::ActiveModel {
            rules_version: Set(0),
            ..Default::default()
        })
        .exec(&db)
        .await?;
    assert!(readings_outdated(&db).await?);
    Ok(())
}

#[tokio::test]
async fn pages_use_the_saved_letters() -> Result<()> {
    let db = library().await?;
    add_artist(&db, "宇多田ヒカル").await?;
    refresh_readings(&db).await?;
    assert_eq!(
        portable_artists::Model::count_by_first_letter(&db).await?,
        [("U".to_owned(), 1)]
    );
    let id = portable_artists::Entity::find().one(&db).await?.unwrap().id;
    let found = portable_artists::Model::get_by_ids(&db, &[id]).await?;
    assert_eq!(found[0].group, "U");
    Ok(())
}

#[tokio::test]
async fn album_pages_use_the_saved_letters() -> Result<()> {
    let db = library().await?;
    add_song(&db, 1, &["椎名林檎"], "無罪モラトリアム", &[]).await?;
    refresh_readings(&db).await?;
    let groups = portable_albums::Model::get_groups(&db, vec!["M".into(), "W".into()]).await?;
    let names: Vec<Vec<&str>> = groups
        .iter()
        .map(|(_, albums)| {
            albums
                .iter()
                .map(|(album, _)| album.name.as_str())
                .collect()
        })
        .collect();
    assert_eq!(names, [vec!["無罪モラトリアム"], vec![]]);
    Ok(())
}

#[tokio::test]
async fn names_in_a_letter_follow_their_reading() -> Result<()> {
    let db = library().await?;
    for name in ["UVERworld", "宇多田ヒカル", "UA", "Usher"] {
        add_artist(&db, name).await?;
    }
    refresh_readings(&db).await?;
    let expected = ["UA", "Usher", "宇多田ヒカル", "UVERworld"];

    let groups = portable_artists::Model::get_groups(&db, vec!["U".into()]).await?;
    let names: Vec<&str> = groups[0].1.iter().map(|(a, _)| a.name.as_str()).collect();
    assert_eq!(names, expected);

    let list = portable_artists::Model::list(&db, 3, CollectionQueryListMode::Name).await?;
    let names: Vec<&str> = list.iter().map(|artist| artist.name.as_str()).collect();
    assert_eq!(names, expected[..3]);
    Ok(())
}

#[tokio::test]
async fn pages_show_the_old_letters_until_the_first_refresh() -> Result<()> {
    let db = library().await?;
    add_artist(&db, "宇多田ヒカル").await?;
    assert_eq!(
        portable_artists::Model::count_by_first_letter(&db).await?,
        [("Y".to_owned(), 1)]
    );
    Ok(())
}

/// Prints how long the pages of a large library take. Run it on the commit before the pages
/// used the saved letters too, and compare.
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn ten_thousand_artists() -> Result<()> {
    let db = library().await?;
    let surnames = [
        "椎名", "坂本", "山下", "中島", "吉田", "井上", "福山", "小田",
    ];
    let rows = (0..10_000).map(|number| {
        let name = if number % 5 == 0 {
            format!("{}林檎{number}", surnames[number % surnames.len()])
        } else {
            format!("Artist {number}")
        };
        portable_artists::ActiveModel {
            source_uuid: Set(catalog_identity::parent(ParentKind::Artist, &name).to_string()),
            group: Set(generate_group_name(&name)),
            name: Set(name),
            ..Default::default()
        }
    });
    for rows in rows.collect::<Vec<_>>().chunks(500) {
        portable_artists::Entity::insert_many(rows.iter().cloned())
            .exec_without_returning(&db)
            .await?;
    }
    for state in ["empty", "full"] {
        if state == "full" {
            let start = Instant::now();
            let changed = refresh_readings(&db).await?;
            println!("refresh: {changed} rows in {:?}", start.elapsed());
        }
        let start = Instant::now();
        let letters = portable_artists::Model::count_by_first_letter(&db).await?;
        println!("{state} table, letters: {:?}", start.elapsed());
        let start = Instant::now();
        let letters = letters.into_iter().map(|(letter, _)| letter).collect();
        portable_artists::Model::get_groups(&db, letters).await?;
        println!("{state} table, every group: {:?}", start.elapsed());
    }
    Ok(())
}
