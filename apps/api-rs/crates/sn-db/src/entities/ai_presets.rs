//! AI 提示词预设的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 将提示词、采样设置和上下文限制保存为可复用的预设。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "ai_presets")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 预设的系统提示词。
    #[sea_orm(column_type = "Text")]
    pub system_prompt: String,
    /// 可选的用户提示词模板。
    #[sea_orm(column_type = "Text", nullable)]
    pub user_prompt: Option<String>,
    /// 生成采样温度。
    #[sea_orm(column_type = "Double")]
    pub temperature: f64,
    /// 生成内容的 token 上限。
    pub max_tokens: i32,
    /// 预设保留的上下文条数。
    pub max_context: i32,
    /// 是否使用流式响应。
    pub stream: bool,
    /// 业务配置的 JSON 值。
    #[sea_orm(column_type = "JsonBinary")]
    pub config: Json,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text")]
    pub description: String,
    /// 用于展示或筛选的标签集合。
    #[sea_orm(column_type = "Array(RcOrArc::new(ColumnType::Text))")]
    pub tags: Vec<String>,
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
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
