//! 管理员桌面模板的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 管理员维护的布局模板，活跃模板可作为用户桌面的默认配置。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "admin_desktop_configs")]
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
    /// 业务配置的 JSON 值。
    #[sea_orm(column_type = "JsonBinary")]
    pub config: Json,
    /// 当前是否启用。
    pub is_active: bool,
    /// 展示排序值。
    pub sort_order: i32,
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
    /// 每次修改均递增的布局版本。
    pub version: i32,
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
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
