//! What an idle node costs: the background passes must not write or scan when
//! there is nothing to do.
use anyhow::Result;
use database::{
    actions::{file::ManagedAudioVerifier, library::clean_local_orphans},
    sync::Maintenance,
    test_fixtures::fixtures,
};
use fsio::FsIo;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

type Captured = Arc<Mutex<Vec<String>>>;

fn capture(db: &mut DatabaseConnection) -> Captured {
    let captured: Captured = Arc::new(Mutex::new(Vec::new()));
    let sink = captured.clone();
    db.set_metric_callback(move |info| {
        sink.lock().unwrap().push(info.statement.sql.clone());
    });
    captured
}

async fn seed_files(db: &DatabaseConnection, count: usize, directory: &str) -> Result<()> {
    let mut sql = String::from(
        "INSERT INTO media_files (file_name, directory, extension, file_hash, last_modified, \
         sample_rate, duration, local_available, source_uuid) VALUES ",
    );
    for index in 0..count {
        if index > 0 {
            sql.push(',');
        }
        sql.push_str(&format!(
            "('track{index}.ogg', '{directory}', 'ogg', 'hash{index}', '0', 44100, 1, 1, \
             '00000000-0000-0000-0000-{index:012}')"
        ));
    }
    db.execute_unprepared(&sql).await?;
    Ok(())
}

async fn plan(db: &DatabaseConnection, sql: &str) -> Result<Vec<String>> {
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            format!("EXPLAIN QUERY PLAN {sql}"),
        ))
        .await?;
    Ok(rows
        .iter()
        .map(|row| row.try_get_by_index::<String>(3).unwrap_or_default())
        .collect())
}

#[tokio::test]
async fn idle_maintenance_opens_no_write_transaction() -> Result<()> {
    let actor = Uuid::new_v4();
    let mut db = fixtures::memory_database(actor).await?;
    let captured = capture(&mut db);
    let library = fixtures::open_library(db.clone(), actor, None).await?;
    let mut state = Maintenance::default();
    for _ in 0..64 {
        library.maintain(&mut state).await?;
    }
    captured.lock().unwrap().clear();
    for _ in 0..32 {
        library.maintain(&mut state).await?;
    }
    let statements = captured.lock().unwrap().clone();
    let locks: Vec<&String> = statements
        .iter()
        .filter(|sql| sql.starts_with("UPDATE \"sync_meta\""))
        .collect();
    assert!(
        locks.is_empty(),
        "32 idle maintenance passes took the namespace write lock {} times ({} statements total)",
        locks.len(),
        statements.len()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "measurement, prints timings and plans"]
async fn measure_idle_pass_cost() -> Result<()> {
    let actor = Uuid::new_v4();
    let mut db = fixtures::memory_database(actor).await?;
    seed_files(&db, 20000, "Albums").await?;
    db.execute_unprepared(
        "INSERT INTO media_analysis (file_id, analysis_version) SELECT id, 1 FROM media_files",
    )
    .await?;
    let captured = capture(&mut db);
    let library = fixtures::open_library(db.clone(), actor, None).await?;
    let mut state = Maintenance::default();
    for _ in 0..64 {
        library.maintain(&mut state).await?;
    }
    captured.lock().unwrap().clear();
    let start = std::time::Instant::now();
    for _ in 0..32 {
        library.maintain(&mut state).await?;
    }
    println!("32 idle maintenance passes: {:?}", start.elapsed());
    report(&db, &captured).await?;
    let start = std::time::Instant::now();
    for _ in 0..32 {
        clean_local_orphans(&db).await?;
    }
    println!("32 orphan cleanups: {:?}", start.elapsed());
    report(&db, &captured).await?;
    let mut verifier = ManagedAudioVerifier::default();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        verifier
            .step(&db, &FsIo::new(), std::path::Path::new("."), 1024 * 1024)
            .await?;
    }
    println!("100 verifier steps: {:?}", start.elapsed());
    report(&db, &captured).await?;
    Ok(())
}

async fn report(db: &DatabaseConnection, captured: &Captured) -> Result<()> {
    let statements = captured.lock().unwrap().clone();
    captured.lock().unwrap().clear();
    println!("  statements: {}", statements.len());
    let mut shown = 0;
    for sql in &statements {
        if shown == 2 {
            break;
        }
        if sql.starts_with("SELECT") {
            println!("  SQL {sql}");
            println!("  PLAN {:?}", plan(db, sql).await?);
            shown += 1;
        }
    }
    Ok(())
}
