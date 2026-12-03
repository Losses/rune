use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const INDEXES: &[(&str, &str, &[&str])] = &[(
    "idx_sync_download_jobs_path",
    "sync_download_jobs",
    &["directory", "file_name"],
)];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for &(name, table, columns) in INDEXES {
            let mut index = Index::create();
            index.name(name).table(Alias::new(table)).if_not_exists();
            for column in columns {
                index.col(Alias::new(*column));
            }
            manager.create_index(index.to_owned()).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for &(name, _, _) in INDEXES.iter().rev() {
            manager
                .drop_index(Index::drop().name(name).to_owned())
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm as sea_orm_migration_sea_orm;
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database, Statement};
    use sea_orm_migration::{MigrationTrait, MigratorTrait};

    async fn fully_migrated_database() -> sea_orm_migration_sea_orm::DatabaseConnection {
        let _ = crate::initialize_node_id("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::Migrator::up(&db, None).await.unwrap();
        db
    }

    async fn index_count(db: &sea_orm_migration_sea_orm::DatabaseConnection, name: &str) -> i64 {
        db.query_one_raw(Statement::from_string(
            db.get_database_backend(),
            format!("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{name}'"),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap()
    }

    #[tokio::test]
    async fn scan_hotpath_queries_use_indexes() {
        let db = fully_migrated_database().await;
        for (sql, index) in [
            (
                "SELECT id FROM sync_download_jobs WHERE directory = 'a' AND file_name = 'b'",
                "idx_sync_download_jobs_path",
            ),
            (
                "SELECT id FROM media_files WHERE content_hash = 'abc' AND content_size = 123",
                "music_metadata_file_digest",
            ),
            (
                "SELECT file_id FROM music_metadata_audio WHERE release_track_mbid = 'x'",
                "music_metadata_audio_release_track",
            ),
        ] {
            let plan = db
                .query_all_raw(Statement::from_string(
                    db.get_database_backend(),
                    format!("EXPLAIN QUERY PLAN {sql}"),
                ))
                .await
                .unwrap();
            assert!(
                plan.iter()
                    .any(|row| row.try_get::<String>("", "detail").unwrap().contains(index)),
                "Missing index in query plan for {sql}: {index}"
            );
        }
    }

    #[tokio::test]
    async fn the_index_applies_idempotently_and_drops_cleanly() {
        let db = fully_migrated_database().await;
        let manager = SchemaManager::new(&db);
        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        for &(name, _, _) in INDEXES {
            assert_eq!(index_count(&db, name).await, 1, "index {name}");
        }
        Migration.down(&manager).await.unwrap();
        for &(name, _, _) in INDEXES {
            assert_eq!(index_count(&db, name).await, 0, "index {name}");
        }
    }
}
