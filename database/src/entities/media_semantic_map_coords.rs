//! SeaORM entity for the `media_semantic_map_coords` table (Migration 46).

use sea_orm::entity::prelude::*;

use super::media_files::{Column as MediaFilesColumn, Entity as MediaFilesEntity};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "media_semantic_map_coords")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub file_id: i32,
    #[sea_orm(unique)]
    pub track_uuid: String,
    pub pipeline_sha256: String,
    pub projection_version: i32,
    pub taxonomy_version: i32,
    pub sector_id: String,
    pub sector_confidence: f64,
    pub coords_blob: Vec<u8>,
    pub sae_top_atoms_blob: Vec<u8>,
    pub sae_concepts_blob: Vec<u8>,
    pub neighbors_blob: Vec<u8>,
    pub updated_at: String,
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
