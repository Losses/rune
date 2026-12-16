use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const INDEX_NAME: &str = "idx_media_files_file_name";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name(INDEX_NAME)
                    .table(Alias::new("media_files"))
                    .col(Alias::new("file_name"))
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
                    .name(INDEX_NAME)
                    .table(Alias::new("media_files"))
                    .to_owned(),
            )
            .await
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
    async fn media_files_file_name_index_applies_idempotently_and_is_used_by_planner() {
        let db = fully_migrated_database().await;
        let manager = SchemaManager::new(&db);

        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        assert_eq!(index_count(&db, INDEX_NAME).await, 1);

        let sql = "SELECT id FROM media_files WHERE file_name IN ('track1.flac', 'track2.flac')";
        let plan = db
            .query_all_raw(Statement::from_string(
                db.get_database_backend(),
                format!("EXPLAIN QUERY PLAN {sql}"),
            ))
            .await
            .unwrap();
        assert!(
            plan.iter().any(|row| {
                row.try_get::<String>("", "detail")
                    .unwrap()
                    .contains(INDEX_NAME)
            }),
            "Expected query plan to use {INDEX_NAME}"
        );

        Migration.down(&manager).await.unwrap();
        assert_eq!(index_count(&db, INDEX_NAME).await, 0);
    }
}
