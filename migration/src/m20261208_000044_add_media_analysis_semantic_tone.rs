use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::Statement;

#[derive(DeriveMigrationName)]
pub struct Migration;

const CREATE_TABLE_SQL: &str = "\
CREATE TABLE IF NOT EXISTS media_analysis_semantic_tone (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id INTEGER NOT NULL REFERENCES media_files(id) ON DELETE CASCADE,
    analysis_version INTEGER NOT NULL,
    source_hash TEXT NOT NULL,
    source_size BIGINT NOT NULL,
    source_uuid TEXT NOT NULL DEFAULT 'local',
    model_sha256 TEXT NOT NULL,
    bpm REAL NOT NULL,
    bpm_confidence REAL NOT NULL,
    feel_hz REAL NOT NULL,
    key_id INTEGER NOT NULL DEFAULT 0,
    tones_json TEXT NOT NULL,
    channels_json TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    embedding_dim INTEGER NOT NULL,
    embedding_blob BLOB NOT NULL,
    updated_at TEXT NOT NULL
)";

const CREATE_UNIQUE_INDEX_SQL: &str = "\
CREATE UNIQUE INDEX IF NOT EXISTS idx_media_analysis_semantic_tone_file_version
    ON media_analysis_semantic_tone(file_id, analysis_version)";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        db.execute_raw(Statement::from_string(backend, CREATE_TABLE_SQL.to_owned()))
            .await?;
        db.execute_raw(Statement::from_string(
            backend,
            CREATE_UNIQUE_INDEX_SQL.to_owned(),
        ))
        .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        db.execute_raw(Statement::from_string(
            backend,
            "DROP INDEX IF EXISTS idx_media_analysis_semantic_tone_file_version".to_owned(),
        ))
        .await?;
        db.execute_raw(Statement::from_string(
            backend,
            "DROP TABLE IF EXISTS media_analysis_semantic_tone".to_owned(),
        ))
        .await?;
        Ok(())
    }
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
