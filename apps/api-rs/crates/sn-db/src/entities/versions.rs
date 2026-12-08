//! 客户端版本的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存客户端各平台版本、下载位置和升级要求。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "versions")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 该记录关联的版本号。
    #[sea_orm(column_type = "Text")]
    pub version: String,
    /// 发布目标平台。
    #[sea_orm(column_type = "Text")]
    pub platform: String,
    /// 标题。
    #[sea_orm(column_type = "Text")]
    pub title: String,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 客户端版本的下载地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub download_url: Option<String>,
    /// 是否要求客户端强制更新。
    pub force_update: bool,
    /// 可扩展的版本元数据。
    #[sea_orm(column_type = "JsonBinary")]
    pub metadata: Json,
    /// 对外发布的时间。
    pub published_at: Option<DateTimeWithTimeZone>,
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
