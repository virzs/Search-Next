//! 网站目录的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存站点地址、目录、归属、公开状态和点击量。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "websites")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 业务记录保存的访问地址。
    #[sea_orm(column_type = "Text")]
    pub url: String,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 分类或内容的图标。
    #[sea_orm(column_type = "Text", nullable)]
    pub icon: Option<String>,
    /// 站点或内容的主题颜色。
    #[sea_orm(column_type = "Text", nullable)]
    pub theme_color: Option<String>,
    /// 所属分类标识。
    pub classify_id: Option<Uuid>,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 是否允许公开展示。
    pub is_public: bool,
    /// 累计点击次数。
    pub click_count: i64,
    /// 展示排序值。
    pub sort_order: i32,
    /// 记录所属账号。
    pub owner_user_id: Option<Uuid>,
    /// 创建记录的用户标识。
    pub created_by: Option<Uuid>,
    /// 最近更新记录的用户标识。
    pub updated_by: Option<Uuid>,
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
    CreatedBy,
    /// 通过 owner_user_id 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::OwnerUserId",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    OwnerUser,
    /// 通过 updated_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UpdatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    UpdatedBy,
    /// 通过 classify_id 关联网站分类。
    #[sea_orm(
        belongs_to = "super::website_classifies::Entity",
        from = "Column::ClassifyId",
        to = "super::website_classifies::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    WebsiteClassifies,
    /// 通过 website_id 反查手工网站合集的成员。
    #[sea_orm(has_many = "super::website_collection_items::Entity")]
    WebsiteCollectionItems,
    /// 通过 website_id 反查网站与标签的关联。
    #[sea_orm(has_many = "super::website_tag_links::Entity")]
    WebsiteTagLinks,
}

impl Related<super::website_classifies::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WebsiteClassifies.def()
    }
}

impl Related<super::website_collection_items::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WebsiteCollectionItems.def()
    }
}

impl Related<super::website_tag_links::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WebsiteTagLinks.def()
    }
}

impl Related<super::website_collections::Entity> for Entity {
    fn to() -> RelationDef {
        super::website_collection_items::Relation::WebsiteCollections.def()
    }
    fn via() -> Option<RelationDef> {
        Some(
            super::website_collection_items::Relation::Websites
                .def()
                .rev(),
        )
    }
}

impl Related<super::website_tags::Entity> for Entity {
    fn to() -> RelationDef {
        super::website_tag_links::Relation::WebsiteTags.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::website_tag_links::Relation::Websites.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
