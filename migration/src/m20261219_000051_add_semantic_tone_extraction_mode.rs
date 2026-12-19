//! `media_analysis_semantic_tone.extraction_mode` and `.vocab_version`: which feature extraction
//! made a row (`full_285d`, `fallback_61d`, `custom_187d`) and which vocabulary named its tags.
//! A row written before this migration has neither recorded, and is `unknown`: its extraction is
//! never guessed from its tempo (a 5 s full 285-D clip also has a tempo of 0).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if !manager
            .has_column("media_analysis_semantic_tone", "extraction_mode")
            .await?
        {
            manager
                .alter_table(
                    Table::alter()
                        .table(MediaAnalysisSemanticTone::Table)
                        .add_column(
                            ColumnDef::new(MediaAnalysisSemanticTone::ExtractionMode)
                                .text()
                                .not_null()
                                .default("unknown"),
                        )
                        .to_owned(),
                )
                .await?;
        }
        if !manager
            .has_column("media_analysis_semantic_tone", "vocab_version")
            .await?
        {
            manager
                .alter_table(
                    Table::alter()
                        .table(MediaAnalysisSemanticTone::Table)
                        .add_column(
                            ColumnDef::new(MediaAnalysisSemanticTone::VocabVersion)
                                .text()
                                .not_null()
                                .default(""),
                        )
                        .to_owned(),
                )
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for (name, column) in [
            ("vocab_version", MediaAnalysisSemanticTone::VocabVersion),
            ("extraction_mode", MediaAnalysisSemanticTone::ExtractionMode),
        ] {
            if manager
                .has_column("media_analysis_semantic_tone", name)
                .await?
            {
                manager
                    .alter_table(
                        Table::alter()
                            .table(MediaAnalysisSemanticTone::Table)
                            .drop_column(column)
                            .to_owned(),
                    )
                    .await?;
            }
        }
        Ok(())
    }
}

#[derive(DeriveIden)]
enum MediaAnalysisSemanticTone {
    Table,
    ExtractionMode,
    VocabVersion,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::MigratorTrait;
    use sea_orm_migration::sea_orm::Database;

    #[tokio::test]
    async fn the_columns_are_added_once_and_dropped_cleanly() {
        let _ = crate::initialize_node_id("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::Migrator::up(&db, None).await.unwrap();
        let manager = SchemaManager::new(&db);
        Migration.up(&manager).await.unwrap();
        assert!(
            manager
                .has_column("media_analysis_semantic_tone", "extraction_mode")
                .await
                .unwrap()
        );
        assert!(
            manager
                .has_column("media_analysis_semantic_tone", "vocab_version")
                .await
                .unwrap()
        );
        Migration.down(&manager).await.unwrap();
        assert!(
            !manager
                .has_column("media_analysis_semantic_tone", "extraction_mode")
                .await
                .unwrap()
        );
        Migration.up(&manager).await.unwrap();
    }

    /// The three ways a database gets here: a new one (the whole migrator), an upstream one (up to
    /// `000047`, no columns) and a fork one (the columns and the old name recorded). Running the
    /// migration again changes nothing in any of them.
    #[tokio::test]
    async fn it_is_idempotent_on_every_upgrade_path() {
        let _ = crate::initialize_node_id("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::Migrator::up(&db, None).await.unwrap();
        let manager = SchemaManager::new(&db);
        // The columns are there once the migrator is done; two more runs add none.
        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        let count = |column: &'static str| {
            let manager = &manager;
            async move {
                manager
                    .has_column("media_analysis_semantic_tone", column)
                    .await
                    .unwrap()
            }
        };
        assert!(count("extraction_mode").await);
        assert!(count("vocab_version").await);
        // An upstream database has neither column: the migration adds them.
        Migration.down(&manager).await.unwrap();
        assert!(!count("extraction_mode").await);
        Migration.up(&manager).await.unwrap();
        assert!(count("extraction_mode").await);
        // A fork database has the columns and the old name recorded: the old name is a no-op that
        // sea-orm accepts, and the migration finds the columns there.
        let applied = crate::Migrator::get_applied_migrations(&db).await.unwrap();
        assert!(
            applied
                .iter()
                .any(|m| m.name() == "m20261213_000045_add_semantic_tone_extraction_mode")
        );
        crate::Migrator::up(&db, None).await.unwrap();
        assert!(count("vocab_version").await);
    }

    /// A fork database that ran its own `000045` (the columns are there and the fork's name is
    /// recorded) while the upstream `000045` to `000050` have not run: `Migrator::up` runs them,
    /// treats the fork name as a no-op and finds the columns already in place.
    #[tokio::test]
    async fn a_fork_database_with_the_columns_and_without_upstream_45_to_47_migrates() {
        use sea_orm::ConnectionTrait;
        let _ = crate::initialize_node_id("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".to_owned());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let steps = crate::Migrator::migrations()
            .iter()
            .position(|m| m.name() == "m20261208_000044_add_media_analysis_semantic_tone")
            .unwrap()
            + 1;
        crate::Migrator::up(&db, Some(steps as u32)).await.unwrap();
        let manager = SchemaManager::new(&db);
        assert!(
            !manager
                .has_column("media_analysis_semantic_tone", "extraction_mode")
                .await
                .unwrap()
        );
        // What the fork's own migration did: the two columns, and its name recorded.
        Migration.up(&manager).await.unwrap();
        db.execute_unprepared(
            "INSERT INTO seaql_migrations (version, applied_at) VALUES \
             ('m20261213_000045_add_semantic_tone_extraction_mode', 1)",
        )
        .await
        .unwrap();
        crate::Migrator::up(&db, None).await.unwrap();
        let applied: Vec<String> = crate::Migrator::get_applied_migrations(&db)
            .await
            .unwrap()
            .iter()
            .map(|m| m.name().to_owned())
            .collect();
        for name in [
            "m20261213_000045_add_semantic_tone_model_index",
            "m20261215_000046_add_playback_history",
            "m20261216_000047_add_media_files_file_name_index",
            "m20261219_000051_add_semantic_tone_extraction_mode",
        ] {
            assert!(applied.iter().any(|a| a == name), "{name} did not run");
        }
        assert!(
            manager
                .has_column("media_analysis_semantic_tone", "vocab_version")
                .await
                .unwrap()
        );
    }
}
