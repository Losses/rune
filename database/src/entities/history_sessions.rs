//! SeaORM entity for the `history_sessions` table (Migration 46).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "history_sessions")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub session_id: String,
    pub device_id: String,
    pub local_date: String,
    pub started_at: String,
    pub ended_at: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub skipped_plays: i32,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
