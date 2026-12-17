use sea_orm_migration::{prelude::*, sea_orm::TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const INDEX_NAME: &str = "idx_phe_skipped_date";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        replace_skip_index(manager, true).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        replace_skip_index(manager, false).await
    }
}

// The time and progress histograms read the same skipped events. Keep one
// partial index covering both columns and replace it atomically on upgrade.
async fn replace_skip_index(manager: &SchemaManager<'_>, with_duration: bool) -> Result<(), DbErr> {
    let transaction = manager.get_connection().begin().await?;
    let schema = SchemaManager::new(&transaction);
    let table = Alias::new("playback_history_events");
    schema
        .drop_index(
            Index::drop()
                .if_exists()
                .name(INDEX_NAME)
                .table(table.clone())
                .to_owned(),
        )
        .await?;
    let mut index = Index::create();
    index
        .name(INDEX_NAME)
        .table(table)
        .col(Alias::new("local_date"))
        .col(Alias::new("listened_ms"));
    if with_duration {
        index.col(Alias::new("track_duration_ms"));
    }
    index.and_where(Expr::col(Alias::new("outcome")).eq("skipped"));
    schema.create_index(index).await?;
    transaction.commit().await
}
