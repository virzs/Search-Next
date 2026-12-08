//! 桌面配置与同步备份配额的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 按角色定义桌面和备份配额，角色为空的记录提供全局默认值。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "user_config_limits")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 角色为空时表示全局默认配额。
    pub role_id: Option<Uuid>,
    /// 允许保留的个人桌面配置数。
    pub max_desktop_configs: i32,
    /// 允许保留的同步备份数。
    pub max_sync_backups: i32,
    /// 单次同步允许的最大字节数。
    pub max_sync_bytes: i64,
    /// 扩展配置。
    #[sea_orm(column_type = "JsonBinary")]
    pub extra: Json,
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
    /// 通过 role_id 关联用户角色。
    #[sea_orm(
        belongs_to = "super::roles::Entity",
        from = "Column::RoleId",
        to = "super::roles::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Roles,
}

impl Related<super::roles::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Roles.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
