//! SeaORM entity for persisted audio analysis failure records.

use sea_orm::entity::prelude::*;

use super::media_files::{Column as MediaFilesColumn, Entity as MediaFilesEntity};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "media_analysis_failures")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub file_id: i32,
    pub source_hash: String,
    pub source_size: i64,
    pub analysis_version: i32,
    pub error_kind: String,
    pub failed_at: String,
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
