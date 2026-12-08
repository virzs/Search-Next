//! 站点配置的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存站点展示、注册策略、后台登录资格及发布配置。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "projects")]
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
    /// 登录页展示配置。
    #[sea_orm(column_type = "JsonBinary")]
    pub login_config: Json,
    /// 注册入口的展示及验证策略。
    #[sea_orm(column_type = "JsonBinary")]
    pub register_config: Json,
    /// 人机验证配置，含服务端验证使用的凭据。
    #[sea_orm(column_type = "JsonBinary")]
    pub turnstile_config: Json,
    /// 允许进入管理端的角色等访问策略。
    #[sea_orm(column_type = "JsonBinary")]
    pub admin_access: Json,
    /// 发布来源及仓库设置。
    #[sea_orm(column_type = "JsonBinary")]
    pub release_config: Json,
    /// 站点主题和展示配置。
    #[sea_orm(column_type = "JsonBinary")]
    pub site_config: Json,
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
