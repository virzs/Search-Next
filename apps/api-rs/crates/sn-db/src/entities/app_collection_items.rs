//! 手工应用合集的成员的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 在手工合集中关联一个应用，并保存其展示顺序。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "app_collection_items")]
pub struct Model {
    /// 所属合集主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub collection_id: Uuid,
    /// 对应的应用主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub app_id: Uuid,
    /// 展示排序值。
    pub sort_order: i32,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 collection_id 关联应用合集。
    #[sea_orm(
        belongs_to = "super::app_collections::Entity",
        from = "Column::CollectionId",
        to = "super::app_collections::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    AppCollections,
    /// 通过 app_id 关联应用目录。
    #[sea_orm(
        belongs_to = "super::apps::Entity",
        from = "Column::AppId",
        to = "super::apps::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Apps,
}

impl Related<super::app_collections::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppCollections.def()
    }
}

impl Related<super::apps::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Apps.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
