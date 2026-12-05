use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::Result;
use database::actions::collection::CollectionQueryType;
use database::actions::cover_art::scan_cover_arts;
use database::actions::metadata::{
    MissingHostFilePolicy, ScanOptions, scan_audio_library,
    scan_audio_library_with_reconcile_callback,
};
use database::actions::search::search_for;
use database::entities::{
    audio_artists, media_cover_art, media_files, portable_albums, portable_artists,
    track_album_sources,
};
use database::sync::SeaOrmSyncStore;
use database::sync::model::{Collection, ObjectKey};
use database::test_fixtures::fixtures;
use fsio::FsIo;
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use uuid::Uuid;

/// Write a minimal valid PCM WAV with RIFF INFO metadata tags and a deterministic mtime.
fn write_wav(
    path: &Path,
    tags: &[(&[u8; 4], &str)],
    sample_seed: u8,
    mtime_secs: u64,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut info = b"INFO".to_vec();
    for (id, value) in tags {
        let mut bytes = value.as_bytes().to_vec();
        bytes.push(0);
        info.extend_from_slice(*id);
        info.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        info.extend_from_slice(&bytes);
        if bytes.len() % 2 == 1 {
            info.push(0);
        }
    }
    let mut list = b"LIST".to_vec();
    list.extend_from_slice(&(info.len() as u32).to_le_bytes());
    list.extend_from_slice(&info);

    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes()); // PCM
    fmt.extend_from_slice(&1u16.to_le_bytes()); // mono
    fmt.extend_from_slice(&44100u32.to_le_bytes()); // sample rate
    fmt.extend_from_slice(&88200u32.to_le_bytes()); // byte rate
    fmt.extend_from_slice(&2u16.to_le_bytes()); // block align
    fmt.extend_from_slice(&16u16.to_le_bytes()); // bits per sample

    let data: Vec<u8> = (0..1024)
        .map(|i| sample_seed.wrapping_add(i as u8))
        .collect();

    let mut riff = b"WAVE".to_vec();
    riff.extend_from_slice(b"fmt ");
    riff.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    riff.extend_from_slice(&fmt);
    riff.extend_from_slice(&list);
    riff.extend_from_slice(b"data");
    riff.extend_from_slice(&(data.len() as u32).to_le_bytes());
    riff.extend_from_slice(&data);

    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(riff.len() as u32).to_le_bytes());
    out.extend_from_slice(&riff);
    fs::write(path, out)?;
    File::options()
        .write(true)
        .open(path)?
        .set_modified(UNIX_EPOCH + Duration::from_secs(mtime_secs))?;
    Ok(())
}

/// Minimal valid 1x1 PNG (color byte distinguishes two distinct cover images).
fn minimal_png(color: u8) -> Vec<u8> {
    // 1x1 RGBA PNG encoded via image crate-compatible bytes: use a small valid BMP/PNG.
    // Even simpler: valid 1x1 uncompressed PNG built with exact CRC32.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }
    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }
    fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + payload.len());
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        let mut crc_input = Vec::with_capacity(4 + payload.len());
        crc_input.extend_from_slice(kind);
        crc_input.extend_from_slice(payload);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
        out
    }
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&1u32.to_be_bytes()); // width
    ihdr.extend_from_slice(&1u32.to_be_bytes()); // height
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB

    let raw = [0u8, color, color.wrapping_add(40), color.wrapping_add(80)];
    let mut zlib = vec![0x78, 0x01, 0x01, 0x04, 0x00, 0xFB, 0xFF];
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&chunk(b"IDAT", &zlib));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

async fn run_scan(
    fs: &Arc<FsIo>,
    db: &sea_orm::DatabaseConnection,
    node: &str,
    root: &Path,
    store: &SeaOrmSyncStore,
) -> Result<usize> {
    let scanned = scan_audio_library(
        fs,
        db,
        node,
        root,
        ScanOptions {
            cleanup: true,
            force: false,
            missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
            cancel_token: None,
        },
        |_, _| {},
        store,
    )
    .await?;
    scan_cover_arts(fs.clone(), db, root, 16, |_, _| {}, None, store).await?;
    Ok(scanned)
}

#[tokio::test]
async fn scan_lifecycle_preserves_integrity_across_initial_append_update_move_delete() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let fs = Arc::new(FsIo::new());
    let node = Uuid::new_v4();
    let node_str = node.to_string();
    let db = fixtures::memory_database(node).await?;
    let store = SeaOrmSyncStore::create_empty(db.clone(), Uuid::new_v4(), node).await?;

    // Phase 1: Initial cold scan (2 albums x 3 tracks; Album 1 has cover.jpg, Album 2 has none).
    let alb1 = root.path().join("ArtistOne/AlbumOne");
    let alb2 = root.path().join("ArtistTwo/AlbumTwo");
    fs::create_dir_all(&alb1)?;
    fs::create_dir_all(&alb2)?;
    fs::write(alb1.join("cover.jpg"), minimal_png(20))?;

    for idx in 1..=3u8 {
        write_wav(
            &alb1.join(format!("a{idx}.wav")),
            &[
                (b"INAM", &format!("AlphaTrack{idx}")),
                (b"IART", "ArtistOne"),
                (b"IPRD", "AlbumOne"),
                (b"IGNR", "Electronic"),
            ],
            idx,
            1_600_000_000,
        )?;
        write_wav(
            &alb2.join(format!("b{idx}.wav")),
            &[
                (b"INAM", &format!("BetaTrack{idx}")),
                (b"IART", "ArtistTwo"),
                (b"IPRD", "AlbumTwo"),
                (b"IGNR", "Ambient"),
            ],
            10 + idx,
            1_600_000_000,
        )?;
    }

    assert_eq!(run_scan(&fs, &db, &node_str, root.path(), &store).await?, 6);
    assert_eq!(media_files::Entity::find().count(&db).await?, 6);
    assert_eq!(portable_artists::Entity::find().count(&db).await?, 2);
    assert_eq!(portable_albums::Entity::find().count(&db).await?, 2);
    assert_eq!(audio_artists::Entity::find().count(&db).await?, 6);
    assert_eq!(track_album_sources::Entity::find().count(&db).await?, 6);
    assert_eq!(media_cover_art::Entity::find().count(&db).await?, 1);

    let phase1_files = media_files::Entity::find().all(&db).await?;
    for file in &phase1_files {
        assert!(file.local_available);
        assert!(file.content_hash.as_deref().is_some_and(|h| h.len() == 64));
        assert!(file.content_size.is_some_and(|s| s > 0));
        assert!(file.cover_art_checked_at.is_some());
        if file.directory.contains("AlbumOne") {
            assert!(file.cover_art_uuid.is_some());
        } else {
            assert!(file.cover_art_uuid.is_none());
        }
        // Every scanned track must be authored into the causal store.
        assert!(
            store
                .get_on(
                    &db,
                    &ObjectKey {
                        collection: Collection::Tracks,
                        id: file.source_uuid.parse()?,
                    },
                )
                .await?
                .is_some()
        );
    }
    let a1_uuid = phase1_files
        .iter()
        .find(|f| f.file_name == "a1.wav")
        .unwrap()
        .source_uuid
        .clone();
    let b1_uuid = phase1_files
        .iter()
        .find(|f| f.file_name == "b1.wav")
        .unwrap()
        .source_uuid
        .clone();

    // Search index must find tracks, artists, and albums after cold scan.
    assert!(
        search_for(&db, "AlphaTrack1", None, 10)
            .await?
            .get(&CollectionQueryType::Track)
            .is_some_and(|ids| !ids.is_empty())
    );
    assert!(
        search_for(&db, "ArtistOne", None, 10)
            .await?
            .get(&CollectionQueryType::Artist)
            .is_some_and(|ids| !ids.is_empty())
    );
    assert!(
        search_for(&db, "AlbumTwo", None, 10)
            .await?
            .get(&CollectionQueryType::Album)
            .is_some_and(|ids| !ids.is_empty())
    );

    // Phase 2: Resumed / appended scan (add 1 track to existing AlbumOne + 1 track in new AlbumThree).
    write_wav(
        &alb1.join("a4.wav"),
        &[
            (b"INAM", "AlphaTrack4"),
            (b"IART", "ArtistOne"),
            (b"IPRD", "AlbumOne"),
            (b"IGNR", "Electronic"),
        ],
        4,
        1_600_000_000,
    )?;
    let alb3 = root.path().join("ArtistThree/AlbumThree");
    write_wav(
        &alb3.join("c1.wav"),
        &[
            (b"INAM", "GammaTrack1"),
            (b"IART", "ArtistThree"),
            (b"IPRD", "AlbumThree"),
            (b"IGNR", "Jazz"),
        ],
        30,
        1_600_000_000,
    )?;

    assert_eq!(run_scan(&fs, &db, &node_str, root.path(), &store).await?, 2);
    assert_eq!(media_files::Entity::find().count(&db).await?, 8);
    assert_eq!(portable_albums::Entity::find().count(&db).await?, 3);
    assert_eq!(portable_artists::Entity::find().count(&db).await?, 3);
    // AlbumOne's new track must reuse the existing cover art row without duplicating it.
    assert_eq!(media_cover_art::Entity::find().count(&db).await?, 1);
    let a4 = media_files::Entity::find()
        .filter(media_files::Column::FileName.eq("a4.wav"))
        .one(&db)
        .await?
        .unwrap();
    assert!(a4.cover_art_uuid.is_some());
    assert!(
        search_for(&db, "GammaTrack1", None, 10)
            .await?
            .get(&CollectionQueryType::Track)
            .is_some_and(|ids| !ids.is_empty())
    );

    // Phase 3: Incremental update (tag edit + move/rename + delete + new cover on AlbumTwo).
    // 3a. Edit tags of a1.wav (change title and artist, bump mtime).
    write_wav(
        &alb1.join("a1.wav"),
        &[
            (b"INAM", "RenamedSongOne"),
            (b"IART", "ArtistRenamed"),
            (b"IPRD", "AlbumOne"),
            (b"IGNR", "Electronic"),
        ],
        1,
        1_700_000_000,
    )?;
    // 3b. Move b1.wav to a new location with identical bytes.
    let moved_dir = root.path().join("Moved");
    fs::create_dir_all(&moved_dir)?;
    fs::rename(alb2.join("b1.wav"), moved_dir.join("b1_moved.wav"))?;
    // 3c. Delete b3.wav.
    fs::remove_file(alb2.join("b3.wav"))?;
    // 3d. Add a distinct cover.jpg to AlbumTwo.
    fs::write(alb2.join("cover.jpg"), minimal_png(120))?;

    run_scan(&fs, &db, &node_str, root.path(), &store).await?;

    // 8 - 1 deleted = 7 tracks total.
    assert_eq!(media_files::Entity::find().count(&db).await?, 7);

    // 3a check: a1 preserved source_uuid, updated search index, replaced artist membership.
    let a1_after = media_files::Entity::find()
        .filter(media_files::Column::FileName.eq("a1.wav"))
        .one(&db)
        .await?
        .unwrap();
    assert_eq!(a1_after.source_uuid, a1_uuid);
    assert!(
        search_for(&db, "RenamedSongOne", None, 10)
            .await?
            .get(&CollectionQueryType::Track)
            .is_some_and(|ids| !ids.is_empty())
    );
    assert!(
        search_for(&db, "AlphaTrack1", None, 10)
            .await?
            .get(&CollectionQueryType::Track)
            .is_none_or(Vec::is_empty)
    );
    assert!(
        search_for(&db, "ArtistRenamed", None, 10)
            .await?
            .get(&CollectionQueryType::Artist)
            .is_some_and(|ids| !ids.is_empty())
    );
    let a1_artists: BTreeSet<String> = audio_artists::Entity::find()
        .filter(audio_artists::Column::TrackUuid.eq(&a1_uuid))
        .all(&db)
        .await?
        .into_iter()
        .map(|row| row.artist_uuid)
        .collect();
    assert_eq!(a1_artists.len(), 1);

    // 3b check: b1_moved.wav kept original b1 source_uuid (moved-file detection worked).
    let b1_after = media_files::Entity::find()
        .filter(media_files::Column::FileName.eq("b1_moved.wav"))
        .one(&db)
        .await?
        .unwrap();
    assert_eq!(b1_after.source_uuid, b1_uuid);

    // 3c check: b3.wav is gone from media_files and search_index.
    assert!(
        media_files::Entity::find()
            .filter(media_files::Column::FileName.eq("b3.wav"))
            .one(&db)
            .await?
            .is_none()
    );
    assert!(
        search_for(&db, "BetaTrack3", None, 10)
            .await?
            .get(&CollectionQueryType::Track)
            .is_none_or(Vec::is_empty)
    );

    // 3d check: remaining b2.wav in AlbumTwo picked up the new cover.jpg.
    let b2_after = media_files::Entity::find()
        .filter(media_files::Column::FileName.eq("b2.wav"))
        .one(&db)
        .await?
        .unwrap();
    assert!(b2_after.cover_art_uuid.is_some());
    assert_eq!(media_cover_art::Entity::find().count(&db).await?, 2);

    Ok(())
}

#[tokio::test]
async fn scan_reports_reconciliation_once_after_the_audio_loop() -> Result<()> {
    enum ScanEvent {
        Progress(usize, usize),
        Reconcile(usize),
    }

    let root = tempfile::tempdir()?;
    let fs = Arc::new(FsIo::new());
    let node = Uuid::new_v4();
    let node_str = node.to_string();
    let db = fixtures::memory_database(node).await?;
    let store = SeaOrmSyncStore::create_empty(db.clone(), Uuid::new_v4(), node).await?;

    let album = root.path().join("Artist/Album");
    fs::create_dir_all(&album)?;
    for idx in 1..=3u8 {
        write_wav(
            &album.join(format!("t{idx}.wav")),
            &[
                (b"INAM", &format!("Track{idx}")),
                (b"IART", "Artist"),
                (b"IPRD", "Album"),
            ],
            idx,
            1_600_000_000,
        )?;
    }

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let progress_events = Arc::clone(&events);
    let reconcile_events = Arc::clone(&events);
    let scanned = scan_audio_library_with_reconcile_callback(
        &fs,
        &db,
        &node_str,
        root.path(),
        ScanOptions {
            cleanup: true,
            force: false,
            missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
            cancel_token: None,
        },
        move |progress, total| {
            progress_events
                .lock()
                .unwrap()
                .push(ScanEvent::Progress(progress, total));
        },
        move |indexed| {
            reconcile_events
                .lock()
                .unwrap()
                .push(ScanEvent::Reconcile(indexed));
        },
        &store,
    )
    .await?;
    assert_eq!(scanned, 3);

    let events = events.lock().unwrap();
    let reconciles = events
        .iter()
        .filter(|event| matches!(event, ScanEvent::Reconcile(_)))
        .count();
    assert_eq!(reconciles, 1);
    assert!(matches!(events.last(), Some(ScanEvent::Reconcile(3))));
    let last_progress = events
        .iter()
        .rposition(|event| matches!(event, ScanEvent::Progress(..)))
        .expect("the audio loop reports progress");
    assert!(matches!(events[last_progress], ScanEvent::Progress(3, 3)));
    Ok(())
}
