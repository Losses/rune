use sea_orm_migration::prelude::*;

use super::m20230701_000001_create_media_files_table::MediaFiles;

#[derive(DeriveMigrationName)]
pub struct Migration;

const UNIQUE_INDEX_NAME: &str = "idx_media_analysis_semantic_tone_file_version";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(MediaAnalysisSemanticTone::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::Id)
                            .integer()
                            .not_null()
                            .auto_increment()
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::FileId)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::AnalysisVersion)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::SourceHash)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::SourceSize)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::SourceUuid)
                            .text()
                            .not_null()
                            .default("local"),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::ModelSha256)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::Bpm)
                            .double()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::BpmConfidence)
                            .double()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::FeelHz)
                            .double()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::KeyId)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::TonesJson)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::ChannelsJson)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::TagsJson)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::EmbeddingDim)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::EmbeddingBlob)
                            .blob()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(MediaAnalysisSemanticTone::UpdatedAt)
                            .text()
                            .not_null(),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_media_analysis_semantic_tone_file_id")
                            .from(
                                MediaAnalysisSemanticTone::Table,
                                MediaAnalysisSemanticTone::FileId,
                            )
                            .to(MediaFiles::Table, MediaFiles::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name(UNIQUE_INDEX_NAME)
                    .table(MediaAnalysisSemanticTone::Table)
                    .col(MediaAnalysisSemanticTone::FileId)
                    .col(MediaAnalysisSemanticTone::AnalysisVersion)
                    .unique()
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(UNIQUE_INDEX_NAME)
                    .table(MediaAnalysisSemanticTone::Table)
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .if_exists()
                    .table(MediaAnalysisSemanticTone::Table)
                    .to_owned(),
            )
            .await?;

        Ok(())
    }
}

#[derive(DeriveIden)]
enum MediaAnalysisSemanticTone {
    Table,
    Id,
    FileId,
    AnalysisVersion,
    SourceHash,
    SourceSize,
    SourceUuid,
    ModelSha256,
    Bpm,
    BpmConfidence,
    FeelHz,
    KeyId,
    TonesJson,
    ChannelsJson,
    TagsJson,
    EmbeddingDim,
    EmbeddingBlob,
    UpdatedAt,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database, Statement};
    use sea_orm_migration::{MigrationTrait, MigratorTrait};

    #[tokio::test]
    async fn media_analysis_semantic_tone_migrates_idempotently_and_drops_cleanly() {
        let _ = crate::initialize_node_id("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::Migrator::up(&db, None).await.unwrap();

        let manager = SchemaManager::new(&db);
        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();

        let table_exists: i64 = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'media_analysis_semantic_tone'".to_owned(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index(0)
            .unwrap();
        assert_eq!(table_exists, 1);

        Migration.down(&manager).await.unwrap();
        let after_drop: i64 = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'media_analysis_semantic_tone'".to_owned(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index(0)
            .unwrap();
        assert_eq!(after_drop, 0);
    }
}
