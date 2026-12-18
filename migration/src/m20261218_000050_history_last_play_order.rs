//! Retain the winning playback instant when combining full and partial months.
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Rollup version 2 rebuilds old months on demand from the original events.
        manager
            .alter_table(
                Table::alter()
                    .table(Alias::new("history_monthly_track_rollups"))
                    .add_column(
                        ColumnDef::new(Alias::new("last_play_order"))
                            .text()
                            .not_null()
                            .default(""),
                    )
                    .to_owned(),
            )
            .await?;
        // A downgrade followed by an upgrade can leave a current version
        // marker beside newly empty order keys. Invalidate only that marker.
        manager
            .exec_stmt(
                Query::delete()
                    .from_table(Alias::new("history_rollup_meta"))
                    .and_where(Expr::col(Alias::new("key")).eq("rollup_version"))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(Alias::new("history_monthly_track_rollups"))
                    .drop_column(Alias::new("last_play_order"))
                    .to_owned(),
            )
            .await
    }
}
