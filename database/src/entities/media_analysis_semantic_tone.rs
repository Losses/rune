//! SeaORM entity for the local-only `media_analysis_semantic_tone` table (Migration 44).

use sea_orm::entity::prelude::*;

use super::media_files::{Column as MediaFilesColumn, Entity as MediaFilesEntity};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "media_analysis_semantic_tone")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub file_id: i32,
    pub analysis_version: i32,
    pub source_hash: String,
    pub source_size: i64,
    pub source_uuid: String,
    pub model_sha256: String,
    pub bpm: f64,
    pub bpm_confidence: f64,
    pub feel_hz: f64,
    pub key_id: i32,
    pub tones_json: String,
    pub channels_json: String,
    pub tags_json: String,
    pub embedding_dim: i32,
    pub embedding_blob: Vec<u8>,
    pub updated_at: String,
    /// `full_285d`, `fallback_61d`, `custom_187d` or `unknown` (a row written before the column).
    pub extraction_mode: String,
    /// The vocabulary that named the tags; empty for a row written before the column.
    pub vocab_version: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "MediaFilesEntity",
        from = "Column::FileId",
        to = "MediaFilesColumn::Id"
    )]
    MediaFiles,
}

impl Related<super::media_files::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::MediaFiles.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
