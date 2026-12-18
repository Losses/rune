//! SeaORM entity for the `history_monthly_track_rollups` table (migrations 46 and 50).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "history_monthly_track_rollups")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub year_month: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub track_key: String,
    pub plays: i32,
    pub listened_ms: i64,
    pub completed_plays: i32,
    pub skipped_plays: i32,
    pub first_local_date: String,
    pub first_started_at: String,
    pub last_play_order: String,
    pub snap_artist: String,
    pub snap_album: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
