use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for index in indexes() {
            manager.create_index(index).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for name in INDEX_NAMES.iter().rev() {
            manager
                .drop_index(Index::drop().name(*name).to_owned())
                .await?;
        }
        Ok(())
    }
}

const INDEX_NAMES: [&str; 3] = [
    "music_metadata_credits_scope_artist",
    "idx_media_file_likes_liked",
    "idx_media_file_stats_played",
];

fn indexes() -> [IndexCreateStatement; 3] {
    [
        Index::create()
            .name("music_metadata_credits_scope_artist")
            .table(Alias::new("music_metadata_credits"))
            .col(Alias::new("scope"))
            .col(Alias::new("artist_id"))
            .and_where(Expr::col(Alias::new("artist_id")).is_not_null())
            .if_not_exists()
            .to_owned(),
        Index::create()
            .name("idx_media_file_likes_liked")
            .table(Alias::new("media_file_likes"))
            .col(Alias::new("track_uuid"))
            .and_where(Expr::col(Alias::new("liked")).eq(1))
            .if_not_exists()
            .to_owned(),
        Index::create()
            .name("idx_media_file_stats_played")
            .table(Alias::new("media_file_stats"))
            .col((Alias::new("played_through"), IndexOrder::Desc))
            .col(Alias::new("track_uuid"))
            .if_not_exists()
            .to_owned(),
    ]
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
    async fn query_hotpath_queries_use_indexes() {
        let db = fully_migrated_database().await;
        for (sql, index) in [
            (
                "SELECT file_id FROM music_metadata_credits WHERE scope = 2 AND artist_id IN ('a') AND artist_id IS NOT NULL",
                "music_metadata_credits_scope_artist",
            ),
            (
                "SELECT track_uuid FROM media_file_likes WHERE liked = 1",
                "idx_media_file_likes_liked",
            ),
            (
                "SELECT track_uuid FROM media_file_stats ORDER BY played_through DESC, track_uuid",
                "idx_media_file_stats_played",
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
    async fn the_indexes_apply_idempotently_and_drop_cleanly() {
        let db = fully_migrated_database().await;
        let manager = SchemaManager::new(&db);
        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        for name in INDEX_NAMES {
            assert_eq!(index_count(&db, name).await, 1, "index {name}");
        }
        Migration.down(&manager).await.unwrap();
        for name in INDEX_NAMES {
            assert_eq!(index_count(&db, name).await, 0, "index {name}");
        }
    }
}
