//! The steady-state artwork decision must not read bodies; full verification
//! belongs to a bounded rotating sweep.
use anyhow::Result;
use database::test_fixtures::causal_library as support;
use database::{actions::cover_art as artwork, entities::media_cover_art, sync::model::*};
use migration::catalog_identity;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, sea_query::Expr};
use std::sync::{Arc, Mutex};
use support::{SqlLibrary, key};
use uuid::Uuid;

type Captured = Arc<Mutex<Vec<String>>>;

async fn seeded_artwork(local: &SqlLibrary, body: &[u8]) -> Result<(Uuid, Artwork)> {
    let digest = blake3::hash(body).to_hex().to_string();
    let id = catalog_identity::artwork(&digest);
    let assignment = Artwork {
        digest,
        size: body.len() as i64,
        primary_color: Some(7),
    };
    local
        .peer
        .write_local(
            key(Collection::Artworks, id),
            Some(Payload::Artwork(assignment.clone())),
        )
        .await?;
    artwork::attach_received_body(
        &local.db,
        &local.sync_store.record_store(),
        id,
        &assignment,
        body.to_vec(),
    )
    .await?;
    Ok((id, assignment))
}

#[tokio::test]
async fn steady_state_body_check_never_selects_blob() -> Result<()> {
    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let (id, assignment) = seeded_artwork(&local, b"verified artwork bytes").await?;
    assert!(!artwork::artwork_body_needed(&local.db, id, &assignment).await?);
    let captured: Captured = Arc::new(Mutex::new(Vec::new()));
    let sink = captured.clone();
    let mut db = local.db;
    db.set_metric_callback(move |info| {
        sink.lock().unwrap().push(info.statement.sql.clone());
    });
    assert!(!artwork::artwork_body_needed(&db, id, &assignment).await?);
    let statements = captured.lock().unwrap().clone();
    assert!(!statements.is_empty(), "decision path issued no query");
    let blob_reads: Vec<&String> = statements
        .iter()
        .filter(|sql| sql.contains("\"media_cover_art\".\"binary\""))
        .collect();
    assert!(
        blob_reads.is_empty(),
        "steady-state decision selected the body column: {blob_reads:?}"
    );
    Ok(())
}

#[tokio::test]
async fn integrity_sweep_detects_corrupted_body() -> Result<()> {
    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let body = b"verified artwork bytes".to_vec();
    let (id, assignment) = seeded_artwork(&local, &body).await?;
    // Same-length corruption keeps the hash and size columns plausible, so the
    // cheap decision path cannot see it.
    media_cover_art::Entity::update_many()
        .col_expr(
            media_cover_art::Column::Binary,
            Expr::value(vec![0_u8; body.len()]),
        )
        .filter(media_cover_art::Column::SourceUuid.eq(id.to_string()))
        .exec(&local.db)
        .await?;
    assert!(!artwork::artwork_body_needed(&local.db, id, &assignment).await?);
    let mut sweep = artwork::BodyIntegritySweep::default();
    let step = sweep.step(&local.db, 1024 * 1024).await?;
    assert_eq!(step.verified, 1);
    assert_eq!(step.failed, vec![id]);
    let row = media_cover_art::Entity::find()
        .one(&local.db)
        .await?
        .unwrap();
    assert!(!row.local_available);
    assert!(row.binary.is_empty());
    assert!(artwork::artwork_body_needed(&local.db, id, &assignment).await?);
    Ok(())
}

#[tokio::test]
async fn integrity_sweep_respects_byte_budget_and_rotates() -> Result<()> {
    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    seeded_artwork(&local, &vec![1_u8; 4096]).await?;
    seeded_artwork(&local, &vec![2_u8; 4096]).await?;
    let mut sweep = artwork::BodyIntegritySweep::default();
    let step = sweep.step(&local.db, 4096).await?;
    assert_eq!(step.verified, 1, "budget must stop after the first body");
    let step = sweep.step(&local.db, 4096).await?;
    assert_eq!(step.verified, 1, "cursor must resume at the second body");
    assert!(step.failed.is_empty());
    let step = sweep.step(&local.db, 4096).await?;
    assert_eq!(step.verified, 0, "end of table wraps the cursor");
    let step = sweep.step(&local.db, 8192).await?;
    assert_eq!(step.verified, 2, "rotation restarts from the first body");
    Ok(())
}
