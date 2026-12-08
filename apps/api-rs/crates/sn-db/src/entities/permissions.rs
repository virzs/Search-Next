//! RBAC 权限树节点的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 以语义码标识权限或分组，父级主键定义权限树。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "permissions")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 授权检查使用的稳定权限码。
    #[sea_orm(column_type = "Text")]
    pub code: String,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 展示或维护用的说明。
    #[sea_orm(column_type = "Text", nullable)]
    pub description: Option<String>,
    /// 权限树节点类型，0 为分组，1 为可授权权限。
    pub node_type: i16,
    /// 上一级记录的标识，根节点为空。
    pub parent_id: Option<Uuid>,
    /// 关联的 HTTP 方法。
    #[sea_orm(column_type = "Text", nullable)]
    pub method: Option<String>,
    /// 关联的接口路径。
    #[sea_orm(column_type = "Text", nullable)]
    pub path: Option<String>,
    /// 是否为系统内置记录。
    pub is_system: bool,
    /// 展示排序值。
    pub sort_order: i32,
    /// 创建时间，省略时由 PostgreSQL 填写。
    pub created_at: DateTimeWithTimeZone,
    /// 最近一次更新记录的时间。
    pub updated_at: DateTimeWithTimeZone,
    /// 软删除时间，NULL 表示记录仍然有效。
    pub deleted_at: Option<DateTimeWithTimeZone>,
    /// 自动同步、历史内置或手工维护。
    #[sea_orm(column_type = "Text")]
    pub source: String,
    /// 下线接口仍可审计，但不再参与授权。
    pub is_stale: bool,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 parent_id 关联RBAC 权限树节点。
    #[sea_orm(
        belongs_to = "Entity",
        from = "Column::ParentId",
        to = "Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    SelfRef,
    /// 通过 permission_id 反查角色的权限分配。
    #[sea_orm(has_many = "super::role_permissions::Entity")]
    RolePermissions,
}

impl Related<super::role_permissions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::RolePermissions.def()
    }
}

impl Related<super::roles::Entity> for Entity {
    fn to() -> RelationDef {
        super::role_permissions::Relation::Roles.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::role_permissions::Relation::Permissions.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
