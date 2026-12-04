//! The external-artwork refresh pass must stay within a byte budget and resume.
use anyhow::{Context, Result};
use database::actions::cover_art::{refresh_checked_external_artwork, scan_cover_arts};
use database::actions::metadata::MissingHostFilePolicy;
use database::connection::connect_main_db;
use database::entities::media_files;
use database::test_fixtures::fixtures;
use fsio::FsIo;
use migration::catalog_identity;
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

fn write_wav(path: &Path, title: &str) -> Result<()> {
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
    let mut title = title.as_bytes().to_vec();
    title.push(0);
    chunk(&mut info, b"INAM", &title);
    chunk(&mut body, b"LIST", &info);
    chunk(&mut body, b"data", &vec![0u8; 128 * 1024]);
    let mut file = b"RIFF".to_vec();
    file.extend((body.len() as u32).to_le_bytes());
    file.extend(body);
    fs::write(path, file)?;
    Ok(())
}

#[tokio::test]
async fn external_refresh_yields_within_budget_and_resumes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for index in 0..4 {
        write_wav(
            &root.join(format!("track{index}.wav")),
            &format!("track {index}"),
        )?;
    }
    let cover_a = metadata::cover_art::normalize_cover_art_bytes(
        include_bytes!("../../assets/available_app_store.png").to_vec(),
    )?;
    let cover_b = metadata::cover_art::normalize_cover_art_bytes(
        include_bytes!("../../assets/available_ms_store.png").to_vec(),
    )?;
    fs::write(root.join("cover.png"), &cover_a)?;
    let wanted_b = catalog_identity::artwork(blake3::hash(&cover_b).to_hex().as_ref()).to_string();

    let fs = Arc::new(FsIo::new());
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
    // First cover pass assigns cover A and advances the check timestamps.
    scan_cover_arts(fs.clone(), &db, root, 16, |_, _| {}, None, &store).await?;

    let one_track_bytes = media_files::Entity::find()
        .one(&db)
        .await?
        .context("indexed track")?
        .content_size
        .context("content size")? as u64;

    // The folder cover changes while the audio stays the same.
    fs::write(root.join("cover.png"), &cover_b)?;
    let directories: HashSet<String> = [String::new()].into_iter().collect();
    let possible_covers: HashSet<std::path::PathBuf> = [root.to_path_buf()].into_iter().collect();

    let assigned_b = || async {
        Ok::<_, anyhow::Error>(
            media_files::Entity::find()
                .filter(media_files::Column::CoverArtUuid.eq(wanted_b.clone()))
                .count(&db)
                .await?,
        )
    };

    // A budget of one track must verify only one track this pass.
    refresh_checked_external_artwork(
        &fs,
        &db,
        &store,
        root,
        directories.clone(),
        possible_covers.clone(),
        None,
        one_track_bytes,
    )
    .await?;
    assert_eq!(
        assigned_b().await?,
        1,
        "a one-track byte budget must assign exactly one track per pass"
    );

    // A later pass with room resumes and finishes the remaining tracks.
    refresh_checked_external_artwork(
        &fs,
        &db,
        &store,
        root,
        directories,
        possible_covers,
        None,
        u64::MAX,
    )
    .await?;
    assert_eq!(
        assigned_b().await?,
        4,
        "the next pass must resume and assign the remaining tracks"
    );
    db.close().await?;
    Ok(())
}
