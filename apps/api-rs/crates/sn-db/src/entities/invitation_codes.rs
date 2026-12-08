//! 用户邀请码的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 限定邀请码可授予的角色、可用次数及截止时间。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "invitation_codes")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 稳定的业务编码。
    #[sea_orm(column_type = "Text", unique)]
    pub code: String,
    /// 签发邀请码的用户。
    pub creator_id: Uuid,
    /// 关联的角色标识。
    pub role_id: Uuid,
    /// 邀请码可兑换的次数上限。
    pub max_uses: i32,
    /// 已兑换的次数。
    pub use_count: i32,
    /// 当前业务状态。
    pub status: i16,
    /// 凭据或邀请码的到期时间，空值表示无固定到期时间。
    pub expires_at: Option<DateTimeWithTimeZone>,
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
    /// 通过 invitation_code_id 反查邀请码兑换记录。
    #[sea_orm(has_many = "super::invitation_redemptions::Entity")]
    InvitationRedemptions,
    /// 通过 role_id 关联用户角色。
    #[sea_orm(
        belongs_to = "super::roles::Entity",
        from = "Column::RoleId",
        to = "super::roles::Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    Roles,
    /// 通过 creator_id 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::CreatorId",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    Users,
}

impl Related<super::invitation_redemptions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::InvitationRedemptions.def()
    }
}

impl Related<super::roles::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Roles.def()
    }
}

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Users.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
