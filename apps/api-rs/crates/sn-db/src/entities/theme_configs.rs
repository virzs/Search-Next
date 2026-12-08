//! 桌面主题配置的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 将明暗主题配置与分类、预览图关联。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "theme_configs")]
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
    /// 亮色模式下的主题配置。
    #[sea_orm(column_type = "JsonBinary")]
    pub light_config: Json,
    /// 暗色模式下的主题配置。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub dark_config: Option<Json>,
    /// 用于展示主题的预览图。
    #[sea_orm(column_type = "JsonBinary")]
    pub preview_images: Json,
    /// 内容所属的分类。
    pub category_id: Option<Uuid>,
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
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 category_id 关联桌面主题分类。
    #[sea_orm(
        belongs_to = "super::theme_categories::Entity",
        from = "Column::CategoryId",
        to = "super::theme_categories::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    ThemeCategories,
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

impl Related<super::theme_categories::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::ThemeCategories.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
