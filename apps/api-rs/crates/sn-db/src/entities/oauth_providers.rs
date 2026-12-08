//! OAuth 与 OIDC 身份提供商的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存 OAuth 或 OIDC 的客户端注册配置，密钥密文和脱敏预览分别持久化。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "oauth_providers")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 活跃服务商编码按大小写折叠后唯一。
    #[sea_orm(column_type = "Text")]
    pub code: String,
    /// 用户界面展示的名称。
    #[sea_orm(column_type = "Text")]
    pub display_name: String,
    /// 登录协议，仅允许 oauth2 或 oidc。
    #[sea_orm(column_type = "Text")]
    pub protocol: String,
    /// 分类或内容的图标。
    #[sea_orm(column_type = "Text", nullable)]
    pub icon: Option<String>,
    /// 外部服务商分配的客户端标识。
    #[sea_orm(column_type = "Text")]
    pub client_id: String,
    /// 使用 OAuth 专属密钥加密的客户端秘密凭据。
    #[sea_orm(column_type = "Text")]
    pub client_secret_encrypted: String,
    /// 供后台辨认凭据的脱敏预览。
    #[sea_orm(column_type = "Text")]
    pub client_secret_preview: String,
    /// OIDC 发行方地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub issuer_url: Option<String>,
    /// 发起授权请求的端点。
    #[sea_orm(column_type = "Text", nullable)]
    pub auth_url: Option<String>,
    /// 用于交换令牌的端点。
    #[sea_orm(column_type = "Text", nullable)]
    pub token_url: Option<String>,
    /// 取得用户资料的端点。
    #[sea_orm(column_type = "Text", nullable)]
    pub userinfo_url: Option<String>,
    /// 向提供商申请的授权范围。
    #[sea_orm(column_type = "Array(RcOrArc::new(ColumnType::Text))")]
    pub scopes: Vec<String>,
    /// 是否在授权码交换流程中启用 PKCE。
    pub pkce_enabled: bool,
    /// 首次外部登录是否允许自动建号。
    pub auto_register: bool,
    /// 是否启用此记录。
    pub enabled: bool,
    /// 展示排序值。
    pub sort_order: i32,
    /// 提供商的额外协议配置。
    #[sea_orm(column_type = "JsonBinary")]
    pub extra_config: Json,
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
    /// 通过 provider_id 反查外部登录身份与本地账号的绑定。
    #[sea_orm(has_many = "super::user_oauth_identities::Entity")]
    UserOauthIdentities,
    /// 通过 created_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::CreatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    CreatedBy,
    /// 通过 updated_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::UpdatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    UpdatedBy,
}

impl Related<super::user_oauth_identities::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserOauthIdentities.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
