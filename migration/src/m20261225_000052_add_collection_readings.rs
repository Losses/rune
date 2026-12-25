//! `collection_readings`: how the names of artists and albums are read, for the letter they are
//! listed under and their order. Each device works its own out from the names and tags it has, so
//! the table is not synchronized. The synchronized `group` stays the fallback of a name that has
//! no row.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(CollectionReadings::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(CollectionReadings::Kind).text().not_null())
                    .col(
                        ColumnDef::new(CollectionReadings::SourceUuid)
                            .text()
                            .not_null(),
                    )
                    .col(ColumnDef::new(CollectionReadings::Group).text().not_null())
                    .col(
                        ColumnDef::new(CollectionReadings::SortKey)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(CollectionReadings::RulesVersion)
                            .integer()
                            .not_null(),
                    )
                    .primary_key(
                        Index::create()
                            .col(CollectionReadings::Kind)
                            .col(CollectionReadings::SourceUuid),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(
                Table::drop()
                    .table(CollectionReadings::Table)
                    .if_exists()
                    .to_owned(),
            )
            .await
    }
}

#[derive(DeriveIden)]
enum CollectionReadings {
    Table,
    Kind,
    SourceUuid,
    Group,
    SortKey,
    RulesVersion,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::MigratorTrait;
    use sea_orm_migration::sea_orm::Database;

    #[tokio::test]
    async fn the_table_is_made_once_and_taken_away() {
        let _ = crate::initialize_node_id("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned());
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::Migrator::up(&db, None).await.unwrap();
        let manager = SchemaManager::new(&db);

        Migration.up(&manager).await.unwrap();
        assert!(manager.has_table("collection_readings").await.unwrap());

        Migration.down(&manager).await.unwrap();
        assert!(!manager.has_table("collection_readings").await.unwrap());
    }
}
