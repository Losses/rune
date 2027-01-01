//! Isolated integration test ensuring `readings_outdated` responds to dictionary source changes
//! without mutating global dictionary state under sibling test binaries.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

static GLOBAL_DICT_TEST_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

use anyhow::Result;
use database::actions::readings::{readings_outdated, refresh_readings};
use database::actions::utils::generate_group_name;
use database::entities::{collection_readings, portable_artists};
use database::test_fixtures::fixtures;
use migration::catalog_identity::{self, ParentKind};
use name_reading::{
    RULES_VERSION, current_rules_version, current_rules_version_and_generation,
    dictionary_generation, set_external_dictionary_dir,
};
use sea_orm::{DatabaseConnection, EntityTrait, Set, sea_query::OnConflict};
use tempfile::TempDir;
use uuid::Uuid;

struct ExternalDictGuard;

impl Drop for ExternalDictGuard {
    fn drop(&mut self) {
        set_external_dictionary_dir(None);
    }
}

fn seed_probeable_dictionary_dir(dir: &Path) {
    for name in [
        "metadata.json",
        "char_def.bin",
        "unk.bin",
        "matrix.mtx",
        "dict.trie",
        "dict.valsidx",
        "dict.vals",
        "dict.wordsidx",
        "dict.words",
    ] {
        fs::write(dir.join(name), b"stub").expect("write stub dict file");
    }
}

async fn add_artist(db: &DatabaseConnection, name: &str) -> Result<()> {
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
    Ok(())
}

#[tokio::test]
async fn switching_to_external_dictionary_marks_readings_outdated() -> Result<()> {
    let _serial = GLOBAL_DICT_TEST_LOCK.lock().await;
    let _guard = ExternalDictGuard;
    set_external_dictionary_dir(None);

    let db = fixtures::memory_database(Uuid::new_v4()).await?;
    add_artist(&db, "宇多田ヒカル").await?;

    // First simulate rows written when no dictionary was installed (`-RULES_VERSION`).
    refresh_readings(&db).await?;
    collection_readings::Entity::update_many()
        .set(collection_readings::ActiveModel {
            rules_version: Set(-RULES_VERSION),
            ..Default::default()
        })
        .exec(&db)
        .await?;
    assert!(readings_outdated(&db).await?);

    // Refresh under the baseline dictionary source.
    let baseline_ver = current_rules_version();
    refresh_readings(&db).await?;
    assert!(!readings_outdated(&db).await?);

    // Activate an external dictionary directory; its hashed rules version differs from baseline
    // and immediately invalidates previously saved readings.
    let (ver_before, gen_before) = current_rules_version_and_generation();
    assert_eq!(ver_before, baseline_ver);
    assert_eq!(gen_before, dictionary_generation());
    let ext_dir = TempDir::new()?;
    seed_probeable_dictionary_dir(ext_dir.path());
    set_external_dictionary_dir(Some(ext_dir.path().to_path_buf()));
    let (ext_ver, gen_after) = current_rules_version_and_generation();
    assert_ne!(gen_after, gen_before);
    assert_eq!(ext_ver, current_rules_version());
    assert!(ext_ver >= 1000);
    assert_ne!(ext_ver, baseline_ver);
    assert!(readings_outdated(&db).await?);

    // Refreshing records rows under the active dictionary rules version.
    refresh_readings(&db).await?;
    assert!(!readings_outdated(&db).await?);

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_readings_handles_mid_flight_dictionary_switches() -> Result<()> {
    let _serial = GLOBAL_DICT_TEST_LOCK.lock().await;
    let _guard = ExternalDictGuard;
    set_external_dictionary_dir(None);

    let db = fixtures::memory_database(Uuid::new_v4()).await?;
    let rows: Vec<_> = (0..2500)
        .map(|i| {
            let name = format!("東京事変{i}");
            portable_artists::ActiveModel {
                source_uuid: Set(catalog_identity::parent(ParentKind::Artist, &name).to_string()),
                group: Set(generate_group_name(&name)),
                name: Set(name),
                ..Default::default()
            }
        })
        .collect();
    for chunk in rows.chunks(200) {
        portable_artists::Entity::insert_many(chunk.to_vec())
            .exec_without_returning(&db)
            .await?;
    }

    // Continuous mid-flight dictionary switching discards torn batches so rows remain outdated.
    let started = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let started_flag = Arc::clone(&started);
    let stop_flag = Arc::clone(&stop);
    let switcher = std::thread::spawn(move || {
        started_flag.store(true, Ordering::Release);
        while !stop_flag.load(Ordering::Acquire) {
            set_external_dictionary_dir(None);
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    while !started.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    let changed = refresh_readings(&db).await?;
    stop.store(true, Ordering::Release);
    switcher.join().expect("join switcher");
    let saved_count = collection_readings::Entity::find().all(&db).await?.len();
    assert_eq!((changed, saved_count), (0, 0));
    assert!(readings_outdated(&db).await?);

    // A single mid-flight switch never produces mixed versions: either it retries and converges on
    // the post-switch version, or (if the switch fires after commit) saved rows keep the pre-switch
    // version so the next `readings_outdated` check detects it cleanly.
    let ext_dir = TempDir::new()?;
    seed_probeable_dictionary_dir(ext_dir.path());
    let ext_path = ext_dir.path().to_path_buf();
    let one_switch = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1));
        set_external_dictionary_dir(Some(ext_path));
    });
    refresh_readings(&db).await?;
    let gen_after_refresh = dictionary_generation();
    one_switch.join().expect("join one_switch");
    let versions: BTreeSet<i32> = collection_readings::Entity::find()
        .all(&db)
        .await?
        .into_iter()
        .map(|row| row.rules_version)
        .collect();
    assert_eq!(versions.len(), 1);
    if dictionary_generation() == gen_after_refresh {
        assert_eq!(versions.into_iter().next(), Some(current_rules_version()));
        assert!(!readings_outdated(&db).await?);
    } else {
        assert!(readings_outdated(&db).await?);
    }

    Ok(())
}
