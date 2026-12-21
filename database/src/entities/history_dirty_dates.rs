//! SeaORM entity for the `history_dirty_dates` table (Migration 46).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "history_dirty_dates")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub local_date: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
