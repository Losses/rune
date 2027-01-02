use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const FAILURES_TABLE: &str = "media_analysis_failures";
const FAILURES_UNIQUE_INDEX: &str = "idx_media_analysis_failures_file_version_unique";
const ANALYSIS_UNIQUE_INDEX: &str = "idx_media_analysis_file_version_unique";

#[derive(DeriveIden)]
enum MediaAnalysisFailures {
    Table,
    Id,
    FileId,
    SourceHash,
    SourceSize,
    AnalysisVersion,
    ErrorKind,
    FailedAt,
}

#[derive(DeriveIden)]
enum MediaFiles {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Persist failed analysis attempts keyed by content identity so corrupted
        // or unreadable files are skipped until their content or analysis version changes.
        manager
            .create_table(
                Table::create()
                    .table(MediaAnalysisFailures::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(MediaAnalysisFailures::Id)
                            .integer()
                            .not_null()
                            .auto_increment()
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisFailures::FileId)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisFailures::SourceHash)
                            .string()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisFailures::SourceSize)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisFailures::AnalysisVersion)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisFailures::ErrorKind)
                            .string()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisFailures::FailedAt)
                            .string()
                            .not_null(),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from(MediaAnalysisFailures::Table, MediaAnalysisFailures::FileId)
                            .to(MediaFiles::Table, MediaFiles::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name(FAILURES_UNIQUE_INDEX)
                    .table(Alias::new(FAILURES_TABLE))
                    .col(MediaAnalysisFailures::FileId)
                    .col(MediaAnalysisFailures::AnalysisVersion)
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;

        // Deduplicate any pre-existing duplicate (file_id, analysis_version) rows,
        // keeping the latest row (highest id), before creating the unique index.
        manager
            .get_connection()
            .execute_unprepared(
                "DELETE FROM media_analysis \
                 WHERE id NOT IN ( \
                     SELECT MAX(id) \
                     FROM media_analysis \
                     GROUP BY file_id, analysis_version \
                 )",
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name(ANALYSIS_UNIQUE_INDEX)
                    .table(Alias::new("media_analysis"))
                    .col(Alias::new("file_id"))
                    .col(Alias::new("analysis_version"))
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(ANALYSIS_UNIQUE_INDEX)
                    .table(Alias::new("media_analysis"))
                    .to_owned(),
            )
            .await?;
        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(FAILURES_UNIQUE_INDEX)
                    .table(Alias::new(FAILURES_TABLE))
                    .to_owned(),
            )
            .await?;
        manager
            .drop_table(
                Table::drop()
                    .table(MediaAnalysisFailures::Table)
                    .if_exists()
                    .to_owned(),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Migrator, MigratorTrait};
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};

    async fn count_query(db: &DatabaseConnection, sql: &str) -> i64 {
        db.query_one_raw(Statement::from_string(db.get_database_backend(), sql))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index(0)
            .unwrap()
    }

    #[tokio::test]
    async fn deduplicates_analysis_rows_and_round_trips_up_down_up() {
        let _ = crate::initialize_node_id("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".into());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        Migrator::up(&db, None).await.unwrap();
        let manager = SchemaManager::new(&db);

        // Roll back migration 54 so we can insert pre-existing duplicate rows.
        Migration.down(&manager).await.unwrap();
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{FAILURES_TABLE}'"
                )
            )
            .await,
            0
        );
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{ANALYSIS_UNIQUE_INDEX}'"
                )
            )
            .await,
            0
        );
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{FAILURES_UNIQUE_INDEX}'"
                )
            )
            .await,
            0
        );

        db.execute_unprepared(
            "INSERT INTO media_files \
             (id, file_name, directory, extension, file_hash, last_modified, sample_rate, duration, source_uuid) \
             VALUES (1, 'dup.ogg', '', 'ogg', 'h', '2027', 44100, 1.0, 'uuid-file-1')",
        )
        .await
        .unwrap();

        db.execute_unprepared(
            "INSERT INTO media_analysis (id, file_id, analysis_version, source_uuid) VALUES \
             (10, 1, 2, 'uuid-old'), \
             (25, 1, 2, 'uuid-newest'), \
             (30, 1, 1, 'uuid-v1')",
        )
        .await
        .unwrap();

        // First up: deduplicates (1, 2) keeping MAX(id)=25, preserves (1, 1), creates table & unique indexes.
        Migration.up(&manager).await.unwrap();
        assert_eq!(
            count_query(&db, "SELECT COUNT(*) FROM media_analysis").await,
            2
        );
        assert_eq!(
            count_query(
                &db,
                "SELECT id FROM media_analysis WHERE file_id = 1 AND analysis_version = 2"
            )
            .await,
            25
        );
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{FAILURES_TABLE}'"
                )
            )
            .await,
            1
        );
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{ANALYSIS_UNIQUE_INDEX}'"
                )
            )
            .await,
            1
        );
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{FAILURES_UNIQUE_INDEX}'"
                )
            )
            .await,
            1
        );

        // Unique constraint enforces at most one row per (file_id, analysis_version).
        assert!(
            db.execute_unprepared(
                "INSERT INTO media_analysis (id, file_id, analysis_version, source_uuid) \
                 VALUES (40, 1, 2, 'uuid-dup')"
            )
            .await
            .is_err()
        );

        // Down -> up round-trip leaves schema cleanly intact.
        Migration.down(&manager).await.unwrap();
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{FAILURES_TABLE}'"
                )
            )
            .await,
            0
        );
        Migration.up(&manager).await.unwrap();
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{FAILURES_TABLE}'"
                )
            )
            .await,
            1
        );
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{ANALYSIS_UNIQUE_INDEX}'"
                )
            )
            .await,
            1
        );
        assert_eq!(
            count_query(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{FAILURES_UNIQUE_INDEX}'"
                )
            )
            .await,
            1
        );
    }
}
