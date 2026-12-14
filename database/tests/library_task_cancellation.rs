use anyhow::Result;
use database::{
    actions::{
        fingerprint::{
            ComputedFingerprint, assign_computed_fingerprint, compare_fingerprints,
            get_duplicate_files, mark_duplicate_files,
        },
        metadata::{MissingHostFilePolicy, ScanOptions, scan_audio_library},
    },
    entities::{media_file_fingerprint, media_files},
    sync::model::{Collection, ObjectKey},
    test_fixtures::{
        fingerprints::{fingerprint, noisy_copy},
        fixtures,
    },
};
use fsio::FsIo;
use fsio::slow_walk::slow_walks;
use sea_orm::{
    ConnectOptions, Database, DatabaseConnection, EntityTrait, QueryOrder,
    sqlx::sqlite::SqliteOperation,
};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use sync_orm::causal_progress;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn single_connection_database(node: Uuid) -> Result<DatabaseConnection> {
    let mut options = ConnectOptions::new("sqlite::memory:");
    options.max_connections(1);
    let db = Database::connect(options).await?;
    migration::up_with_actor(&db, Some(&node.to_string()), None).await?;
    Ok(db)
}

// The isolated pool has one connection, so the worker uses the observed handle.
async fn cancel_on_write(
    db: &DatabaseConnection,
    table: &'static str,
    operation: SqliteOperation,
    token: CancellationToken,
) -> Result<Arc<AtomicUsize>> {
    let writes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&writes);
    let mut connection = db.get_sqlite_connection_pool().acquire().await?;
    connection
        .lock_handle()
        .await?
        .set_update_hook(move |write| {
            if write.table == table && write.operation == operation {
                observed.fetch_add(1, Ordering::Relaxed);
                token.cancel();
            }
        });
    Ok(writes)
}

#[tokio::test]
async fn cleanup_cancellation_finishes_only_the_started_removal() -> Result<()> {
    let node = Uuid::new_v4();
    let root = tempfile::tempdir()?;
    let fsio = FsIo::new();
    let db = single_connection_database(node).await?;
    let library = fixtures::open_library(db.clone(), node, None).await?;
    let store = library.record_store();
    let names = ["one.ogg", "two.ogg"];
    fixtures::scan_audio_fixtures(&fsio, &db, &node.to_string(), root.path(), &store, &names)
        .await?;
    let files = media_files::Entity::find().all(&db).await?;
    assert_eq!(files.len(), 2);
    let mut tracks = Vec::new();
    for file in files {
        let key = ObjectKey {
            collection: Collection::Tracks,
            id: file.source_uuid.parse()?,
        };
        assert!(
            store
                .get_on(&db, &key)
                .await?
                .is_some_and(|row| row.value.is_some())
        );
        tracks.push((file.id, key));
    }
    for name in names {
        fs::remove_file(root.path().join(name))?;
    }
    // Keep the root nonempty so the ordinary missing-file cleanup starts.
    fs::create_dir(root.path().join("other-media"))?;

    let token = CancellationToken::new();
    let deletions =
        cancel_on_write(&db, "media_files", SqliteOperation::Delete, token.clone()).await?;
    scan_audio_library(
        &fsio,
        &db,
        &node.to_string(),
        root.path(),
        ScanOptions {
            cleanup: true,
            force: false,
            missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
            cancel_token: Some(token.clone()),
        },
        |_, _| {},
        &store,
    )
    .await?;

    assert!(
        token.is_cancelled(),
        "missing-file cleanup never deleted a row"
    );
    let remaining = media_files::Entity::find().all(&db).await?;
    assert_eq!(
        remaining.len(),
        1,
        "cleanup removed a later row after cancellation"
    );
    assert_eq!(deletions.load(Ordering::Relaxed), 1);
    for (file_id, key) in tracks {
        let live = store
            .get_on(&db, &key)
            .await?
            .is_some_and(|row| row.value.is_some());
        assert_eq!(live, remaining[0].id == file_id);
    }
    Ok(())
}

#[tokio::test]
async fn duplicate_mark_cancellation_preserves_the_previous_result_and_audio() -> Result<()> {
    let node = Uuid::new_v4();
    let root = tempfile::tempdir()?;
    let fsio = FsIo::new();
    let db = single_connection_database(node).await?;
    let library = fixtures::open_library(db.clone(), node, None).await?;
    let store = library.record_store();
    let names = ["one.ogg", "two.ogg", "three.ogg", "four.ogg"];
    fixtures::scan_audio_fixtures(&fsio, &db, &node.to_string(), root.path(), &store, &names)
        .await?;
    let files = media_files::Entity::find().all(&db).await?;
    assert_eq!(files.len(), 4);

    // Two unrelated pairs of an original and its re-encode, similar enough for 0.85 only.
    let (first, second) = (fingerprint(1, 64), fingerprint(2, 64));
    let fingerprints = [
        noisy_copy(&first, 2, 4),
        first,
        noisy_copy(&second, 2, 4),
        second,
    ];
    for (file, fingerprint) in files.iter().zip(fingerprints) {
        assign_computed_fingerprint(
            &db,
            &store,
            file,
            ComputedFingerprint {
                algorithm: "chromaprint".into(),
                configuration: "rusty-chromaprint-0.3.0/default".into(),
                format_version: 1,
                bytes: fingerprint.into_iter().flat_map(u32::to_le_bytes).collect(),
                is_duplicated: 0,
            },
        )
        .await?;
    }
    let groups = compare_fingerprints(&db, 0.85, |_, _| {}, None)
        .await?
        .expect("comparison was not cancelled");
    assert_eq!(
        mark_duplicate_files(&db, &groups, |_, _| {}, None, &store).await?,
        2
    );
    let before = media_file_fingerprint::Entity::find()
        .order_by_asc(media_file_fingerprint::Column::Id)
        .all(&db)
        .await?;
    let head = causal_progress::head_on(&db, store.namespace()).await?;
    let audio = fs::read(root.path().join(names[0]))?;

    let token = CancellationToken::new();
    let publications =
        cancel_on_write(&db, "sync_journal", SqliteOperation::Insert, token.clone()).await?;
    let groups = compare_fingerprints(&db, 0.95, |_, _| {}, None)
        .await?
        .expect("comparison was not cancelled");
    mark_duplicate_files(&db, &groups, |_, _| {}, Some(&token), &store).await?;

    assert!(
        token.is_cancelled(),
        "duplicate marking never journaled a change"
    );
    assert_eq!(
        get_duplicate_files(&db).await?.len(),
        2,
        "cancelled marking changed the previously committed result"
    );
    assert_eq!(publications.load(Ordering::Relaxed), 1);
    assert_eq!(
        media_file_fingerprint::Entity::find()
            .order_by_asc(media_file_fingerprint::Column::Id)
            .all(&db)
            .await?,
        before
    );
    assert_eq!(
        causal_progress::head_on(&db, store.namespace())
            .await?
            .sequence,
        head.sequence
    );
    for name in names {
        assert_eq!(fs::read(root.path().join(name))?, audio);
    }
    Ok(())
}

#[tokio::test]
async fn cancelling_during_the_walk_ends_the_scan_promptly() -> Result<()> {
    let node = Uuid::new_v4();
    let root = tempfile::tempdir()?;
    let db = single_connection_database(node).await?;
    let library = fixtures::open_library(db.clone(), node, None).await?;
    let store = library.record_store();
    let fsio = slow_walks(Duration::from_millis(50), 60);
    let token = CancellationToken::new();
    let actor = node.to_string();
    let scan = scan_audio_library(
        &fsio,
        &db,
        &actor,
        root.path(),
        ScanOptions {
            cleanup: true,
            force: false,
            missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
            cancel_token: Some(token.clone()),
        },
        |_, _| {},
        &store,
    );
    tokio::pin!(scan);
    tokio::select! {
        _ = &mut scan => panic!("the walk finished before the cancel arrived"),
        _ = tokio::time::sleep(Duration::from_millis(150)) => {}
    }
    token.cancel();
    let started = Instant::now();
    let scanned = (&mut scan).await?;
    let elapsed = started.elapsed();
    assert_eq!(scanned, 0);
    assert!(
        elapsed <= Duration::from_millis(400),
        "the scan kept running for {elapsed:?} after the cancel"
    );
    Ok(())
}

#[tokio::test]
async fn a_cancelled_walk_leaves_cleanup_rows_untouched() -> Result<()> {
    let node = Uuid::new_v4();
    let root = tempfile::tempdir()?;
    let fsio = FsIo::new();
    let db = single_connection_database(node).await?;
    let library = fixtures::open_library(db.clone(), node, None).await?;
    let store = library.record_store();
    let names = ["one.ogg", "two.ogg"];
    fixtures::scan_audio_fixtures(&fsio, &db, &node.to_string(), root.path(), &store, &names)
        .await?;
    for name in names {
        fs::remove_file(root.path().join(name))?;
    }

    let token = CancellationToken::new();
    token.cancel();
    let slow = slow_walks(Duration::from_millis(10), 4);
    let scanned = scan_audio_library(
        &slow,
        &db,
        &node.to_string(),
        root.path(),
        ScanOptions {
            cleanup: true,
            force: false,
            missing_host_file: MissingHostFilePolicy::RemoveEverywhere,
            cancel_token: Some(token),
        },
        |_, _| {},
        &store,
    )
    .await?;

    assert_eq!(scanned, 0);
    let remaining = media_files::Entity::find().all(&db).await?;
    assert_eq!(
        remaining.len(),
        2,
        "a cancelled walk let cleanup remove rows for files it never listed"
    );
    Ok(())
}
