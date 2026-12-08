//! 外部登录身份与本地账号的绑定的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 将外部服务商的稳定身份标识绑定到本地用户，保留资料快照和最近登录时间。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "user_oauth_identities")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 所属本地账号，物理删除账号时级联清除身份绑定。
    pub user_id: Uuid,
    /// 可选的服务商外键，物理删除服务商时置空。
    pub provider_id: Option<Uuid>,
    /// 绑定时保存的提供商编码，删除提供商记录后仍可追溯。
    #[sea_orm(column_type = "Text")]
    pub provider_code: String,
    /// 提供商侧的稳定身份标识，按原值匹配。
    #[sea_orm(column_type = "Text")]
    pub provider_subject: String,
    /// 提供商报告的邮箱。
    #[sea_orm(column_type = "Text", nullable)]
    pub provider_email: Option<String>,
    /// 提供商报告的用户名。
    #[sea_orm(column_type = "Text", nullable)]
    pub provider_username: Option<String>,
    /// 外部服务商提供的头像地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub avatar_url: Option<String>,
    /// 提供商返回的原始资料，仅供服务端使用。
    #[sea_orm(column_type = "JsonBinary")]
    pub raw_profile: Json,
    /// 通过此身份最近登录的时间。
    pub last_login_at: Option<DateTimeWithTimeZone>,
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
    /// 通过 provider_id 关联OAuth 与 OIDC 身份提供商。
    #[sea_orm(
        belongs_to = "super::oauth_providers::Entity",
        from = "Column::ProviderId",
        to = "super::oauth_providers::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    OauthProviders,
    /// 通过 user_id 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UserId",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Users,
}

impl Related<super::oauth_providers::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::OauthProviders.def()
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
