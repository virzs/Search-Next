//! 网站分类的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 网站分类通过可空父级主键组织层级。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "website_classifies")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 分类或内容的图标。
    #[sea_orm(column_type = "Text", nullable)]
    pub icon: Option<String>,
    /// 上一级记录的标识，根节点为空。
    pub parent_id: Option<Uuid>,
    /// 展示排序值。
    pub sort_order: i32,
    /// 是否启用此记录。
    pub enabled: bool,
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
    /// 通过 updated_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UpdatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    UpdatedBy,
    /// 通过 parent_id 关联网站分类。
    #[sea_orm(
        belongs_to = "Entity",
        from = "Column::ParentId",
        to = "Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    SelfRef,
    /// 通过 classify_id 反查网站目录。
    #[sea_orm(has_many = "super::websites::Entity")]
    Websites,
}

impl Related<super::websites::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Websites.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
