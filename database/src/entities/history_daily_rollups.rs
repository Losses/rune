//! SeaORM entity for the `history_daily_rollups` table (Migration 46).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "history_daily_rollups")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub local_date: String,
    pub local_year: i32,
    pub local_month: i32,
    pub local_dow: i32,
    pub plays: i32,
    pub listened_ms: i64,
    pub completed_plays: i32,
    pub skipped_plays: i32,
    pub partial_plays: i32,
    pub top_album_uuid: Option<String>,
    pub top_track_key: Option<String>,
    pub hourly_plays_blob: Vec<u8>,
    pub source_counts_blob: Vec<u8>,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
