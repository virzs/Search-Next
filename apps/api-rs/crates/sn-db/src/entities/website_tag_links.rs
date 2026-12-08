//! 网站与标签的关联的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 在网站与标签间建立多对多关联。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "website_tag_links")]
pub struct Model {
    /// 关联的网站主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub website_id: Uuid,
    /// 关联的标签主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub tag_id: Uuid,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 tag_id 关联网站标签。
    #[sea_orm(
        belongs_to = "super::website_tags::Entity",
        from = "Column::TagId",
        to = "super::website_tags::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    WebsiteTags,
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

impl Related<super::website_tags::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WebsiteTags.def()
    }
}

impl Related<super::websites::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Websites.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
