//! 搜索引擎模板的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存搜索跳转、联想建议和图标模板。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "search_engines")]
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
    /// 搜索跳转地址模板。
    #[sea_orm(column_type = "Text")]
    pub search_url: String,
    /// 搜索建议接口的地址模板。
    #[sea_orm(column_type = "Text", nullable)]
    pub suggest_url: Option<String>,
    /// 用于解析搜索建议的配置代码。
    #[sea_orm(column_type = "Text")]
    pub jsonp_code: String,
    /// 是否向用户提供此项。
    pub is_enabled: bool,
    /// 分类或内容的图标。
    #[sea_orm(column_type = "Text", nullable)]
    pub icon: Option<String>,
    /// 展示排序值。
    pub sort_order: i32,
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
