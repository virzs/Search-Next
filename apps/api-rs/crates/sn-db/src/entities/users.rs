//! 本地用户账号的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存本地账号、可选密码哈希及会话与授权版本。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "users")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 登录用户名。
    #[sea_orm(column_type = "Text")]
    pub username: String,
    /// 账号邮箱，以小写形式存储。
    #[sea_orm(column_type = "Text")]
    pub email: String,
    /// 用户昵称。
    #[sea_orm(column_type = "Text", nullable)]
    pub nickname: Option<String>,
    /// 本地密码哈希，纯外部登录账号可以为空。
    #[sea_orm(column_type = "Text", nullable)]
    pub password_hash: Option<String>,
    /// 头像访问地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub avatar_url: Option<String>,
    /// 对应头像的资源标识。
    pub avatar_resource_id: Option<Uuid>,
    /// 账号状态，0 为未验证，1 为正常，2 为禁用。
    pub status: i16,
    /// 账号类型，0 为管理员，1 为普通用户。
    pub user_type: i16,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 账号的会话版本，撤销已有会话时递增。
    pub session_version: i32,
    /// 授权快照版本，用于判定 Redis 缓存是否有效。
    pub rbac_version: i64,
    /// 当前积分余额。
    pub integral: i32,
    /// 创建记录的用户标识。
    pub created_by: Option<Uuid>,
    /// 最近更新记录的用户标识。
    pub updated_by: Option<Uuid>,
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
    /// 通过 user_id 反查ComfyUI 图像生成任务。
    #[sea_orm(has_many = "super::ai_comfy_jobs::Entity")]
    AiComfyJobs,
    /// 通过 user_id 查询本人的 AI 凭据。
    #[sea_orm(has_many = "super::user_ai_keys::Entity")]
    UserAiKeys,
    /// 通过 user_id 反查用户 AI 搜索记录。
    #[sea_orm(has_many = "super::ai_search_records::Entity")]
    AiSearchRecords,
    /// 通过 created_by 反查应用发布版本。
    #[sea_orm(has_many = "super::app_versions::Entity")]
    AppVersions,
    /// 通过 user_id 反查用户积分流水。
    #[sea_orm(has_many = "super::integral_logs::Entity")]
    IntegralLogs,
    /// 通过 creator_id 反查用户邀请码。
    #[sea_orm(has_many = "super::invitation_codes::Entity")]
    InvitationCodes,
    /// 通过 user_id 反查邀请码兑换记录。
    #[sea_orm(has_many = "super::invitation_redemptions::Entity")]
    InvitationRedemptions,
    /// 通过 published_by 反查法务文档草稿与发布修订。
    #[sea_orm(has_many = "super::legal_documents::Entity")]
    LegalDocuments,
    /// 通过 user_id 反查广播消息的个人已读回执。
    #[sea_orm(has_many = "super::message_reads::Entity")]
    MessageReads,
    /// 通过 user_id 反查站内消息。
    #[sea_orm(has_many = "super::messages::Entity")]
    Messages,
    /// 通过 created_by 反查Web 与管理端发布记录。
    #[sea_orm(has_many = "super::release_publications::Entity")]
    ReleasePublications,
    /// 通过 avatar_resource_id 关联文件资源与图片变体。
    #[sea_orm(
        belongs_to = "super::resources::Entity",
        from = "Column::AvatarResourceId",
        to = "super::resources::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    Resources,
    /// 通过 created_by 反查系统公告。
    #[sea_orm(has_many = "super::system_notices::Entity")]
    SystemNotices,
    /// 通过 user_id 反查用户桌面备份。
    #[sea_orm(has_many = "super::user_data_syncs::Entity")]
    UserDataSyncs,
    /// 通过 user_id 反查用户个人桌面布局。
    #[sea_orm(has_many = "super::user_desktop_configs::Entity")]
    UserDesktopConfigs,
    /// 通过 user_id 反查用户法务确认记录。
    #[sea_orm(has_many = "super::user_legal_confirmations::Entity")]
    UserLegalConfirmations,
    /// 通过 user_id 反查外部登录身份与本地账号的绑定。
    #[sea_orm(has_many = "super::user_oauth_identities::Entity")]
    UserOauthIdentities,
    /// 通过 user_id 反查用户的角色分配。
    #[sea_orm(has_many = "super::user_roles::Entity")]
    UserRoles,
    /// 通过 created_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "Entity",
        from = "Column::CreatedBy",
        to = "Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    CreatedBy,
    /// 通过 updated_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "Entity",
        from = "Column::UpdatedBy",
        to = "Column::Id",
        on_update = "NoAction",
        on_delete = "NoAction"
    )]
    UpdatedBy,
    /// 通过 created_by 反查网站标签。
    #[sea_orm(has_many = "super::website_tags::Entity")]
    WebsiteTags,
}

impl Related<super::ai_comfy_jobs::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AiComfyJobs.def()
    }
}

impl Related<super::user_ai_keys::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserAiKeys.def()
    }
}

impl Related<super::ai_search_records::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AiSearchRecords.def()
    }
}

impl Related<super::app_versions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppVersions.def()
    }
}

impl Related<super::integral_logs::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::IntegralLogs.def()
    }
}

impl Related<super::invitation_codes::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::InvitationCodes.def()
    }
}

impl Related<super::invitation_redemptions::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::InvitationRedemptions.def()
    }
}

impl Related<super::legal_documents::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::LegalDocuments.def()
    }
}

impl Related<super::message_reads::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::MessageReads.def()
    }
}

impl Related<super::release_publications::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::ReleasePublications.def()
    }
}

impl Related<super::resources::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Resources.def()
    }
}

impl Related<super::system_notices::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::SystemNotices.def()
    }
}

impl Related<super::user_data_syncs::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserDataSyncs.def()
    }
}

impl Related<super::user_desktop_configs::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserDesktopConfigs.def()
    }
}

impl Related<super::user_legal_confirmations::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserLegalConfirmations.def()
    }
}

impl Related<super::user_oauth_identities::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserOauthIdentities.def()
    }
}

impl Related<super::user_roles::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserRoles.def()
    }
}

impl Related<super::website_tags::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WebsiteTags.def()
    }
}

impl Related<super::messages::Entity> for Entity {
    fn to() -> RelationDef {
        super::message_reads::Relation::Messages.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::message_reads::Relation::Users.def().rev())
    }
}

impl Related<super::roles::Entity> for Entity {
    fn to() -> RelationDef {
        super::user_roles::Relation::Roles.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::user_roles::Relation::Users.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
