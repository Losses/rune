use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const INDEX_NAME: &str = "idx_media_files_cover_art_uuid";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name(INDEX_NAME)
                    .table(Alias::new("media_files"))
                    .col(Alias::new("cover_art_uuid"))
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
    use crate::{Migrator, MigratorTrait};
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};

    async fn index_count(db: &DatabaseConnection) -> i64 {
        let sql = format!(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = '{INDEX_NAME}'"
        );
        db.query_one_raw(Statement::from_string(db.get_database_backend(), sql))
            .await
            .unwrap()
            .unwrap()
            .try_get_by_index(0)
            .unwrap()
    }

    #[tokio::test]
    async fn cover_art_uuid_index_round_trips_up_down_up() {
        let _ = crate::initialize_node_id("cccccccc-cccc-4ccc-8ccc-cccccccccccc".into());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        Migrator::up(&db, None).await.unwrap();
        let manager = SchemaManager::new(&db);

        assert_eq!(index_count(&db).await, 1);

        let plan = db
            .query_all_raw(Statement::from_string(
                db.get_database_backend(),
                "EXPLAIN QUERY PLAN SELECT id FROM media_files WHERE cover_art_uuid = 'test-uuid'",
            ))
            .await
            .unwrap();
        let details: Vec<String> = plan
            .into_iter()
            .map(|row| row.try_get_by_index::<String>(3).unwrap())
            .collect();
        assert!(
            details.iter().any(|detail| detail.contains(INDEX_NAME)),
            "expected query plan to use {INDEX_NAME}, got {details:?}"
        );

        Migration.down(&manager).await.unwrap();
        assert_eq!(index_count(&db).await, 0);

        Migration.up(&manager).await.unwrap();
        assert_eq!(index_count(&db).await, 1);
    }
}
