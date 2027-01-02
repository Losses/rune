//! Isolated integration test ensuring `readings_outdated` and `refresh_readings` respond to
//! real external dictionary source changes without mutating global dictionary state under sibling
//! test binaries.

use anyhow::Result;
use database::actions::readings::{readings_outdated, refresh_readings};
use database::actions::utils::generate_group_name;
use database::entities::{collection_readings, portable_artists};
use database::test_fixtures::fixtures;
use migration::catalog_identity::{self, ParentKind};
use name_reading::{
    DictionarySource, RULES_VERSION, active_dictionary_source, build_test_dictionary_dir,
    current_rules_version, current_rules_version_and_generation, dictionary_generation,
    set_external_dictionary_dir,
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
    let _guard = ExternalDictGuard;
    set_external_dictionary_dir(None);

    let db = fixtures::memory_database(Uuid::new_v4()).await?;
    add_artist(&db, "椎名").await?;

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

    // Build and activate a real loadable external Lindera dictionary; its hashed rules version
    // differs from baseline and immediately invalidates previously saved readings.
    let (ver_before, gen_before) = current_rules_version_and_generation();
    assert_eq!(ver_before, baseline_ver);
    assert_eq!(gen_before, dictionary_generation());

    let ext_root = TempDir::new()?;
    build_test_dictionary_dir(ext_root.path(), "シイナガワ").expect("build real test dict");
    let ext_dict = ext_root.path().join("dict");
    set_external_dictionary_dir(Some(ext_dict.clone()));

    let (ext_ver, gen_after) = current_rules_version_and_generation();
    assert_ne!(gen_after, gen_before);
    assert_eq!(ext_ver, current_rules_version());
    assert!(ext_ver >= 1000);
    assert_ne!(ext_ver, baseline_ver);
    assert!(readings_outdated(&db).await?);

    // Refreshing loads the real external dictionary and stamps every saved row with `ext_ver`.
    refresh_readings(&db).await?;
    assert_eq!(
        active_dictionary_source(),
        Some(DictionarySource::External(ext_dict))
    );
    let rows = collection_readings::Entity::find().all(&db).await?;
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row.rules_version == ext_ver));
    assert!(!readings_outdated(&db).await?);

    // Clearing the external override invalidates external-stamped rows again.
    set_external_dictionary_dir(None);
    assert!(readings_outdated(&db).await?);

    Ok(())
}
