//! 用户角色的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 定义系统或自建角色，超级管理员标记参与权限判定。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "roles")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 稳定的业务编码。
    #[sea_orm(column_type = "Text")]
    pub code: String,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 是否为系统内置记录。
    pub is_system: bool,
    /// 是否授予超级管理员权限。
    pub is_super_admin: bool,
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
    /// 通过 role_id 反查用户邀请码。
    #[sea_orm(has_many = "super::invitation_codes::Entity")]
    InvitationCodes,
    /// 通过 role_id 反查角色的权限分配。
    #[sea_orm(has_many = "super::role_permissions::Entity")]
    RolePermissions,
    /// 通过 role_id 反查桌面配置与同步备份配额。
    #[sea_orm(has_many = "super::user_config_limits::Entity")]
    UserConfigLimits,
    /// 通过 role_id 反查用户的角色分配。
    #[sea_orm(has_many = "super::user_roles::Entity")]
    UserRoles,
}

impl Related<super::invitation_codes::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::InvitationCodes.def()
    }
}

impl Related<super::role_permissions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::RolePermissions.def()
    }
}

impl Related<super::user_config_limits::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserConfigLimits.def()
    }
}

impl Related<super::user_roles::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserRoles.def()
    }
}

impl Related<super::permissions::Entity> for Entity {
    fn to() -> RelationDef {
        super::role_permissions::Relation::Permissions.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::role_permissions::Relation::Roles.def().rev())
    }
}

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        super::user_roles::Relation::Users.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::user_roles::Relation::Roles.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
