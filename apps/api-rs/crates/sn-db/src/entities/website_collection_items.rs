//! 手工网站合集的成员的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 将网站加入指定的手工合集并记录顺序。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "website_collection_items")]
pub struct Model {
    /// 所属合集主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub collection_id: Uuid,
    /// 关联的网站主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub website_id: Uuid,
    /// 展示排序值。
    pub sort_order: i32,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 collection_id 关联网站合集。
    #[sea_orm(
        belongs_to = "super::website_collections::Entity",
        from = "Column::CollectionId",
        to = "super::website_collections::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    WebsiteCollections,
    /// 通过 website_id 关联网站目录。
    #[sea_orm(
        belongs_to = "super::websites::Entity",
        from = "Column::WebsiteId",
        to = "super::websites::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Websites,
}

impl Related<super::website_collections::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WebsiteCollections.def()
    }
}

impl Related<super::websites::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Websites.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
