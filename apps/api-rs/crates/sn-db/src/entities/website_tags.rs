//! 网站标签的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 定义网站可引用的标签，活跃名称按大小写折叠后唯一。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "website_tags")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 标签的展示颜色。
    #[sea_orm(column_type = "Text", nullable)]
    pub color: Option<String>,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 展示排序值。
    pub sort_order: i32,
    /// 创建记录的用户标识。
    pub created_by: Option<Uuid>,
    /// 创建时间，省略时由 PostgreSQL 填写。
    pub created_at: DateTimeWithTimeZone,
    /// 最近一次更新记录的时间。
    pub updated_at: DateTimeWithTimeZone,
    /// 软删除时间，NULL 表示记录仍然有效。
    pub deleted_at: Option<DateTimeWithTimeZone>,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 created_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::CreatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    Users,
    /// 通过 tag_id 反查网站与标签的关联。
    #[sea_orm(has_many = "super::website_tag_links::Entity")]
    WebsiteTagLinks,
}

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Users.def()
    }
}

impl Related<super::website_tag_links::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WebsiteTagLinks.def()
    }
}

impl Related<super::websites::Entity> for Entity {
    fn to() -> RelationDef {
        super::website_tag_links::Relation::Websites.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::website_tag_links::Relation::WebsiteTags.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
