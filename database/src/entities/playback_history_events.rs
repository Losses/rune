//! SeaORM entity for the `playback_history_events` table (Migration 46).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "playback_history_events")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[sea_orm(unique)]
    pub event_uuid: String,
    pub media_source_kind: String,
    pub track_key: String,
    pub content_hash: Option<String>,
    pub device_id: String,
    pub started_at: String,
    pub ended_at: String,
    pub local_tz_offset_min: i32,
    pub local_date: String,
    pub local_hour: i32,
    pub listened_ms: i64,
    pub track_duration_ms: i64,
    pub outcome: String,
    pub source_context: String,
    pub source_entity_uuid: Option<String>,
    pub session_id: String,
    pub snap_title: String,
    pub snap_artist: String,
    pub snap_album: String,
    pub ext_json: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
