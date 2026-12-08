//! 外部搜索服务配置的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存搜索服务的协议、连接配置、默认状态和用量。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "search_providers")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 用户界面展示的名称。
    #[sea_orm(column_type = "Text")]
    pub display_name: String,
    /// 服务商协议或适配器类型。
    #[sea_orm(column_type = "Text")]
    pub provider_type: String,
    /// 上游服务的基础地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub base_url: Option<String>,
    /// 业务配置的 JSON 值。
    #[sea_orm(column_type = "JsonBinary")]
    pub config: Json,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 是否为当前范围的默认项。
    pub is_default: bool,
    /// 累计发起的检索次数。
    pub usage_count: i64,
    /// 创建时间，省略时由 PostgreSQL 填写。
    pub created_at: DateTimeWithTimeZone,
    /// 最近一次更新记录的时间。
    pub updated_at: DateTimeWithTimeZone,
    /// 软删除时间，NULL 表示记录仍然有效。
    pub deleted_at: Option<DateTimeWithTimeZone>,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
