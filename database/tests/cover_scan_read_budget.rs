//! Read amplification of the cover-art inspection pass.
use anyhow::{Context, Result};
use database::actions::cover_art::scan_cover_arts;
use database::actions::metadata::MissingHostFilePolicy;
use database::connection::connect_main_db;
use database::entities::media_files;
use database::test_fixtures::fixtures;
use sea_orm::EntityTrait;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

/// A tagged WAV whose audio payload is large, so a full-file hash dominates
/// any header-only inspection reads.
fn write_large_wav(path: &Path, payload_bytes: usize) -> Result<()> {
    fn chunk(output: &mut Vec<u8>, id: &[u8; 4], value: &[u8]) {
        output.extend(id);
        output.extend((value.len() as u32).to_le_bytes());
        output.extend(value);
        if !value.len().is_multiple_of(2) {
            output.push(0);
        }
    }
    let mut body = b"WAVE".to_vec();
    let mut format = Vec::new();
    format.extend(1u16.to_le_bytes());
    format.extend(1u16.to_le_bytes());
    format.extend(44100u32.to_le_bytes());
    format.extend(88200u32.to_le_bytes());
    format.extend(2u16.to_le_bytes());
    format.extend(16u16.to_le_bytes());
    chunk(&mut body, b"fmt ", &format);
    let mut info = b"INFO".to_vec();
    let mut title = b"large track".to_vec();
    title.push(0);
    chunk(&mut info, b"INAM", &title);
    chunk(&mut body, b"LIST", &info);
    chunk(&mut body, b"data", &vec![0u8; payload_bytes]);
    let mut file = b"RIFF".to_vec();
    file.extend((body.len() as u32).to_le_bytes());
    file.extend(body);
    fs::write(path, file)?;
    Ok(())
}

#[tokio::test]
async fn stale_track_is_hashed_once_per_cover_inspection() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let track = root.join("track.wav");
    let payload = 4 * 1024 * 1024;
    write_large_wav(&track, payload)?;
    let file_size = fs::metadata(&track)?.len();

    let (fs, counter) = fsio::counting_read::counting_reads();
    let fs = Arc::new(fs);
    let node = Uuid::new_v4();
    let db = connect_main_db(&fs, root.to_str().unwrap(), None, &node.to_string()).await?;
    let library = fixtures::open_library(db.clone(), node, None).await?;
    let store = library.record_store();
    fixtures::cleanup_scan(
        &fs,
        &db,
        &node.to_string(),
        root,
        &store,
        MissingHostFilePolicy::RemoveEverywhere,
    )
    .await?;

    let row = media_files::Entity::find()
        .one(&db)
        .await?
        .context("indexed track")?;
    assert!(
        row.content_hash.is_some(),
        "scan must index a content digest"
    );
    assert!(row.content_size.is_some());
    assert!(row.cover_art_checked_at.is_none(), "track must be stale");

    let before = counter.bytes_read(&track);
    scan_cover_arts(fs.clone(), &db, root, 16, |_, _| {}, None, &store).await?;
    let read_during_inspection = counter.bytes_read(&track) - before;

    // One full-file hash plus header-only inspection reads must stay well
    // below two full reads of the body.
    let budget = file_size + file_size / 2;
    assert!(
        read_during_inspection <= budget,
        "cover inspection read {read_during_inspection} bytes for a {file_size} byte file; \
         expected at most one full hash plus inspection overhead (<= {budget})"
    );
    db.close().await?;
    Ok(())
}

#[tokio::test]
async fn file_changed_during_extraction_is_not_assigned() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let track = root.join("track.wav");
    write_large_wav(&track, 256 * 1024)?;
    fs::write(
        root.join("cover.png"),
        include_bytes!("../../assets/available_app_store.png"),
    )?;

    let (fs, counter) = fsio::counting_read::counting_reads();
    let fs = Arc::new(fs);
    let node = Uuid::new_v4();
    let db = connect_main_db(&fs, root.to_str().unwrap(), None, &node.to_string()).await?;
    let library = fixtures::open_library(db.clone(), node, None).await?;
    let store = library.record_store();
    fixtures::cleanup_scan(
        &fs,
        &db,
        &node.to_string(),
        root,
        &store,
        MissingHostFilePolicy::RemoveEverywhere,
    )
    .await?;

    // Modify the audio body at the exact moment the pre-extraction hash finishes
    // reading it, so extraction sees a newer version than the indexed digest.
    let race_path = track.clone();
    counter.arm_eof_hook(&track, move || {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&race_path)
            .unwrap();
        file.write_all(&[0u8]).unwrap();
    });

    scan_cover_arts(fs.clone(), &db, root, 16, |_, _| {}, None, &store).await?;
    let row = media_files::Entity::find()
        .one(&db)
        .await?
        .context("indexed track")?;
    assert!(
        row.cover_art_uuid.is_none(),
        "a file changed during extraction must not receive an assignment"
    );
    db.close().await?;
    Ok(())
}
