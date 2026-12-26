//! How the names of artists and albums are read. Local to the device, not synchronized.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "collection_readings")]
pub struct Model {
    /// `album` or `artist`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub kind: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub source_uuid: String,
    pub group: String,
    pub sort_key: String,
    /// The version of the rules that made the row.
    pub rules_version: i32,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
