//! 邀请码兑换记录的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 记录用户兑换指定邀请码的时间。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "invitation_redemptions")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 本次兑换使用的邀请码标识。
    pub invitation_code_id: Uuid,
    /// 关联的本地用户标识。
    pub user_id: Uuid,
    /// 成功兑换的时间。
    pub redeemed_at: DateTimeWithTimeZone,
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
    /// 通过 invitation_code_id 关联用户邀请码。
    #[sea_orm(
        belongs_to = "super::invitation_codes::Entity",
        from = "Column::InvitationCodeId",
        to = "super::invitation_codes::Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    InvitationCodes,
    /// 通过 user_id 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UserId",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    Users,
}

impl Related<super::invitation_codes::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::InvitationCodes.def()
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
