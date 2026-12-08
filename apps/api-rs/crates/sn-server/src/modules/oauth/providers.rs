//! 服务商配置的管理视图与公开投影。只有写入模型接受明文客户端密钥。
use super::{db, upstream};
use crate::modules::public_cache::PublicCache;
use crate::{
    AppState,
    extractors::{ApiPath, ApiQuery, UserPermissions, ValidatedJson},
    modules::{Api, Paging, bad},
};
use axum::{Json, extract::State, http::StatusCode};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id};
use sn_db::{
    PageQuery, PageResponse,
    entities::{oauth_providers, user_oauth_identities},
    orm::{SoftDeleteEntity, paginate},
};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 公开投影只选择编码、显示名称、协议和图标，查询时也不读取凭据列。
#[derive(Serialize, Deserialize, ToSchema, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
#[schema(as = OauthPublicProvider)]
struct PublicProvider {
    code: String,
    display_name: String,
    protocol: String,
    icon: Option<String>,
}

impl From<&oauth_providers::Model> for PublicProvider {
    fn from(model: &oauth_providers::Model) -> Self {
        Self {
            code: model.code.clone(),
            display_name: model.display_name.clone(),
            protocol: model.protocol.clone(),
            icon: model.icon.clone(),
        }
    }
}

/// 管理端可编辑的配置及密钥预览，序列化字段与存储模型独立。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = OauthProviderView)]
struct ProviderView {
    id: Uuid,
    #[serde(flatten)]
    public: PublicProvider,
    client_id: String,
    has_client_secret: bool,
    client_secret_preview: String,
    issuer_url: Option<String>,
    auth_url: Option<String>,
    token_url: Option<String>,
    userinfo_url: Option<String>,
    scopes: Vec<String>,
    pkce_enabled: bool,
    auto_register: bool,
    enabled: bool,
    sort_order: i32,
}
impl From<oauth_providers::Model> for ProviderView {
    fn from(model: oauth_providers::Model) -> Self {
        Self {
            id: model.id,
            public: (&model).into(),
            client_id: model.client_id,
            has_client_secret: !model.client_secret_encrypted.is_empty(),
            client_secret_preview: model.client_secret_preview,
            issuer_url: model.issuer_url,
            auth_url: model.auth_url,
            token_url: model.token_url,
            userinfo_url: model.userinfo_url,
            scopes: model.scopes,
            pkce_enabled: model.pkce_enabled,
            auto_register: model.auto_register,
            enabled: model.enabled,
            sort_order: model.sort_order,
        }
    }
}

/// 更新只应用提交的字段。空的密钥保留原凭据，空的可选地址清除原配置。
#[derive(Default, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = OauthProviderInput)]
struct ProviderInput {
    code: Option<String>,
    display_name: Option<String>,
    protocol: Option<String>,
    icon: Option<String>,
    client_id: Option<String>,
    #[schema(write_only)]
    client_secret: Option<String>,
    issuer_url: Option<String>,
    auth_url: Option<String>,
    token_url: Option<String>,
    userinfo_url: Option<String>,
    scopes: Option<Vec<String>>,
    pkce_enabled: Option<bool>,
    auto_register: Option<bool>,
    enabled: Option<bool>,
    sort_order: Option<i32>,
}
/// 允许本站资源及公开 HTTPS 图标。对历史记录也检查域名解析，防止列表暴露内部地址。
async fn valid_icon(value: &str) -> bool {
    if value.len() > 2048 || value.contains('\\') || value.chars().any(char::is_control) {
        return false;
    }
    if value.starts_with("/static/") {
        return !value.contains(['?', '#', '%'])
            && !value.split('/').any(|part| matches!(part, "." | ".."));
    }
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.query().is_none()
        && tokio::time::timeout(
            std::time::Duration::from_secs(3),
            crate::modules::tabs::outbound::PublicNetwork::default().client(&url),
        )
        .await
        .is_ok_and(|r| r.is_ok())
}
/// 更新时省略字段即保留原值，显式提交空字符串会清除可选配置。
fn optional(v: Option<String>, old: Option<String>) -> Option<String> {
    v.or(old).filter(|value| !value.trim().is_empty())
}
/// 准备新提供商的配置初值，默认启用 PKCE 并停用登录入口。
fn empty(actor: Uuid) -> oauth_providers::Model {
    let now = chrono::Utc::now().fixed_offset();
    oauth_providers::Model {
        id: new_id(),
        code: String::new(),
        display_name: String::new(),
        protocol: "oauth2".into(),
        icon: None,
        client_id: String::new(),
        client_secret_encrypted: String::new(),
        client_secret_preview: String::new(),
        issuer_url: None,
        auth_url: None,
        token_url: None,
        userinfo_url: None,
        scopes: vec![],
        pkce_enabled: true,
        auto_register: true,
        enabled: false,
        sort_order: 0,
        extra_config: serde_json::json!({}),
        created_by: Some(actor),
        updated_by: Some(actor),
        created_at: now,
        updated_at: now,
        deleted_at: None,
    }
}
/// 检查编码、协议、授权范围和地址。只有关键配置完整的提供商可以启用。
async fn validate(app: &AppState, model: &oauth_providers::Model) -> Result<(), AppError> {
    if model.code.is_empty()
        || model.code.len() > 64
        || !model.code.as_bytes()[0].is_ascii_lowercase()
        || !model
            .code
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
    {
        return Err(bad(
            "编码须以小写字母开头，只能包含小写字母、数字、连字符或下划线",
        ));
    }
    if model.display_name.trim().is_empty()
        || model.display_name.len() > 200
        || model.client_id.trim().is_empty()
        || model.client_id.len() > 1024
    {
        return Err(bad("请填写有效的名称和客户端 ID"));
    }
    if !matches!(model.protocol.as_str(), "oauth2" | "oidc") {
        return Err(bad("协议须为 oauth2 或 oidc"));
    }
    if let Some(icon) = &model.icon
        && !valid_icon(icon).await
    {
        return Err(bad("图标须使用本站静态路径或公开的 HTTPS 图片地址"));
    }
    if model.scopes.len() > 64
        || model.scopes.iter().any(|v| {
            v.is_empty()
                || v.len() > 256
                || !v.bytes().all(|b| matches!(b,0x21|0x23..=0x5b|0x5d..=0x7e))
        })
    {
        return Err(bad("授权范围格式无效"));
    }
    for addr in [
        &model.issuer_url,
        &model.auth_url,
        &model.token_url,
        &model.userinfo_url,
    ]
    .into_iter()
    .flatten()
    {
        upstream::endpoint(app, addr)?;
    }
    if model.issuer_url.as_deref().is_some_and(|v| v.contains('?')) {
        return Err(bad("Issuer 不能包含查询参数"));
    }
    if model.enabled {
        if model.protocol == "oidc" && model.issuer_url.is_none() {
            return Err(bad("启用 OIDC 前请填写 Issuer"));
        }
        if model.protocol == "oauth2"
            && (model.auth_url.is_none()
                || model.token_url.is_none()
                || model.userinfo_url.is_none())
        {
            return Err(bad("启用 OAuth2 前请补全授权、令牌和用户资料端点"));
        }
        if model.client_secret_encrypted.is_empty() && !model.pkce_enabled {
            return Err(bad("公共客户端须启用 PKCE"));
        }
    }
    Ok(())
}

/// 在提供商行锁内合并字段和更新密钥，已有关联身份时保护原来的身份命名空间。
async fn save(
    app: &AppState,
    id: Option<Uuid>,
    actor: Uuid,
    input: ProviderInput,
) -> Api<ProviderView> {
    let tx = app.db.begin_orm_tx().await.map_err(db)?;
    let old = if let Some(id) = id {
        oauth_providers::Entity::active()
            .filter(oauth_providers::Column::Id.eq(id))
            .lock_exclusive()
            .one(&tx)
            .await
            .map_err(db)?
            .ok_or(AppError::NotFound)?
    } else {
        empty(actor)
    };
    let mut model = old.clone();
    model.code.make_ascii_lowercase();
    if let Some(code) = input.code {
        model.code = code.trim().to_ascii_lowercase()
    }
    if let Some(v) = input.display_name {
        model.display_name = v.trim().to_owned()
    }
    if let Some(v) = input.protocol {
        model.protocol = v
    }
    if let Some(v) = input.client_id {
        model.client_id = v.trim().to_owned()
    }
    model.icon = optional(input.icon, model.icon);
    model.auth_url = optional(input.auth_url, model.auth_url);
    model.token_url = optional(input.token_url, model.token_url);
    model.userinfo_url = optional(input.userinfo_url, model.userinfo_url);
    model.issuer_url = optional(input.issuer_url, model.issuer_url);
    if let Some(v) = input.scopes {
        model.scopes = v
    }
    if let Some(v) = input.pkce_enabled {
        model.pkce_enabled = v
    }
    if let Some(v) = input.auto_register {
        model.auto_register = v
    }
    if let Some(v) = input.sort_order {
        model.sort_order = v
    }
    if let Some(v) = input.enabled {
        model.enabled = v
    }
    if let Some(secret) = input.client_secret.filter(|v| !v.trim().is_empty()) {
        if secret.len() > 8192 {
            return Err(bad("密钥过长"));
        }
        model.client_secret_encrypted = app.oauth_cipher.encrypt(&secret)?;
        model.client_secret_preview = crate::crypto::preview(&secret);
    }
    validate(app, &model).await?;
    if id.is_some() && !old.code.eq_ignore_ascii_case(&model.code) {
        return Err(bad("已创建的提供商编码不可更改"));
    }
    // 上游身份空间改变后，相同 sub 可能属于另一个人。有绑定时需创建独立的提供商。
    if id.is_some()
        && (old.protocol != model.protocol
            || old.issuer_url != model.issuer_url
            || old.auth_url != model.auth_url
            || old.token_url != model.token_url
            || old.userinfo_url != model.userinfo_url
            || old.client_id != model.client_id)
        && user_oauth_identities::Entity::active()
            .filter(user_oauth_identities::Column::ProviderId.eq(model.id))
            .one(&tx)
            .await
            .map_err(db)?
            .is_some()
    {
        return Err(AppError::Conflict(
            "该提供商已有绑定，请为新身份来源使用独立编码".into(),
        ));
    }
    let mut active = model.into_active_model().reset_all();
    active.updated_by = Set(Some(actor));
    let row = if id.is_some() {
        active.update(&tx).await
    } else {
        active.insert(&tx).await
    }
    .map_err(db)?;
    PublicCache::Providers.commit_orm(app, tx).await?;
    Ok(Json(row.into()))
}

/// 按展示顺序分页查询 OAuth 提供商，只返回密钥预览。
#[utoipa::path(get,path="/system/oauth-providers",tag="oauth",operation_id="oauth_providers_list",params(Paging),security(("bearerAuth"=[])),responses((status=200,body=PageResponse<ProviderView>)),
    extensions(("x-rbac" = json!({"group":"system.oauth","name":"查询 OAuth 提供商列表","legacy":"system.oauth.manage"})))
)]
async fn list(
    State(app): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(q): ApiQuery<Paging>,
) -> Api<PageResponse<ProviderView>> {
    let r = paginate(
        oauth_providers::Entity::active()
            .order_by_asc(oauth_providers::Column::SortOrder)
            .order_by_asc(oauth_providers::Column::Code),
        app.db.orm(),
        &PageQuery {
            page: q.page.unwrap_or(1),
            page_size: q.page_size.unwrap_or(20),
        },
    )
    .await
    .map_err(db)?;
    Ok(Json(PageResponse {
        data: r.data.into_iter().map(Into::into).collect(),
        page: r.page,
        page_size: r.page_size,
        total: r.total,
    }))
}
/// 列出可用于登录的提供商，客户端无需登录。
#[utoipa::path(get,path="/auth/oauth/providers",tag="oauth",operation_id="oauth_providers_public",responses((status=200,body=Vec<PublicProvider>)))]
async fn public(State(app): State<AppState>) -> Api<Vec<PublicProvider>> {
    use sea_orm::QueryTrait;
    let rows = PublicCache::Providers
        .read(&app, |db| {
            Box::pin(async move {
                use oauth_providers::Column as C;
                let query = oauth_providers::Entity::active()
                    .select_only()
                    .columns([C::Code, C::DisplayName, C::Protocol, C::Icon])
                    .filter(C::Enabled.eq(true))
                    .order_by_asc(C::SortOrder)
                    .order_by_asc(C::Code)
                    .into_query();
                Ok(crate::modules::query::build(&query)
                    .all::<PublicProvider>(db)
                    .await?)
            })
        })
        .await?
        .0;
    use futures_util::StreamExt;
    let rows = futures_util::stream::iter(rows)
        .map(|mut row| async move {
            if let Some(icon) = &row.icon
                && !valid_icon(icon).await
            {
                row.icon = None;
            }
            row
        })
        .buffered(8)
        .collect()
        .await;
    Ok(Json(rows))
}
/// 管理表单的预设初值，不含具体部署的客户端凭据。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = OauthProviderPreset)]
struct Preset {
    code: &'static str,
    display_name: &'static str,
    protocol: &'static str,
    scopes: Vec<&'static str>,
    issuer_url: Option<&'static str>,
    auth_url: Option<&'static str>,
    token_url: Option<&'static str>,
    userinfo_url: Option<&'static str>,
}
/// 获取 GitHub、Google 与通用 OIDC 的配置模板。
#[utoipa::path(get,path="/system/oauth-providers/presets",tag="oauth",operation_id="oauth_providers_presets",security(("bearerAuth"=[])),responses((status=200,body=Vec<Preset>)),
    extensions(("x-rbac" = json!({"group":"system.oauth","name":"读取 OAuth 提供商预设","legacy":"system.oauth.manage"})))
)]
async fn presets(_grants: UserPermissions) -> Api<Vec<Preset>> {
    Ok(Json(vec![
        Preset {
            code: "github",
            display_name: "GitHub",
            protocol: "oauth2",
            scopes: vec!["read:user", "user:email"],
            issuer_url: None,
            auth_url: Some("https://github.com/login/oauth/authorize"),
            token_url: Some("https://github.com/login/oauth/access_token"),
            userinfo_url: Some("https://api.github.com/user"),
        },
        Preset {
            code: "google",
            display_name: "Google",
            protocol: "oidc",
            scopes: vec!["openid", "email", "profile"],
            issuer_url: Some("https://accounts.google.com"),
            auth_url: None,
            token_url: None,
            userinfo_url: None,
        },
        Preset {
            code: "oidc",
            display_name: "OpenID Connect",
            protocol: "oidc",
            scopes: vec!["openid", "email", "profile"],
            issuer_url: None,
            auth_url: None,
            token_url: None,
            userinfo_url: None,
        },
    ]))
}
/// 按 ID 读取后台配置与脱敏预览。
#[utoipa::path(get,path="/system/oauth-providers/{id}",tag="oauth",operation_id="oauth_providers_detail",params(("id"=Uuid,Path)),security(("bearerAuth"=[])),responses((status=200,body=ProviderView)),
    extensions(("x-rbac" = json!({"group":"system.oauth","name":"查询 OAuth 提供商详情","legacy":"system.oauth.manage"})))
)]
async fn detail(
    State(app): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<ProviderView> {
    Ok(Json(
        oauth_providers::Entity::active()
            .filter(oauth_providers::Column::Id.eq(id))
            .one(app.db.orm())
            .await
            .map_err(db)?
            .ok_or(AppError::NotFound)?
            .into(),
    ))
}
/// 创建第三方身份提供商，对客户端密钥加密后写入。
#[utoipa::path(post,path="/system/oauth-providers",tag="oauth",operation_id="oauth_providers_create",request_body=ProviderInput,security(("bearerAuth"=[])),responses((status=200,body=ProviderView)),
    extensions(("x-rbac" = json!({"group":"system.oauth","name":"新增 OAuth 提供商","legacy":"system.oauth.manage"})))
)]
async fn create(
    State(app): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(v): ValidatedJson<ProviderInput>,
) -> Api<ProviderView> {
    save(&app, None, grants.subject, v).await
}
/// 更新提供商设置，未提交新密钥时保留已有密文。
#[utoipa::path(put,path="/system/oauth-providers/{id}",tag="oauth",operation_id="oauth_providers_update",request_body=ProviderInput,params(("id"=Uuid,Path)),security(("bearerAuth"=[])),responses((status=200,body=ProviderView)),
    extensions(("x-rbac" = json!({"group":"system.oauth","name":"修改 OAuth 提供商","legacy":"system.oauth.manage"})))
)]
async fn update(
    State(app): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(v): ValidatedJson<ProviderInput>,
) -> Api<ProviderView> {
    save(&app, Some(id), grants.subject, v).await
}

/// 在行锁内切换启用状态，启用时重新检查协议配置。
#[utoipa::path(put,path="/system/oauth-providers/{id}/toggle",tag="oauth",operation_id="oauth_providers_toggle",params(("id"=Uuid,Path)),security(("bearerAuth"=[])),responses((status=200,body=ProviderView)),
    extensions(("x-rbac" = json!({"group":"system.oauth","name":"切换 OAuth 提供商启用状态","legacy":"system.oauth.manage"})))
)]
async fn toggle(
    State(app): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<ProviderView> {
    let tx = app.db.begin_orm_tx().await.map_err(db)?;
    let mut model = oauth_providers::Entity::active()
        .filter(oauth_providers::Column::Id.eq(id))
        .lock_exclusive()
        .one(&tx)
        .await
        .map_err(db)?
        .ok_or(AppError::NotFound)?;
    model.enabled = !model.enabled;
    if model.enabled {
        validate(&app, &model).await?;
    }
    let enabled = model.enabled;
    let mut a = model.into_active_model();
    a.enabled = Set(enabled);
    a.updated_by = Set(Some(grants.subject));
    let row = a.update(&tx).await.map_err(db)?;
    PublicCache::Providers.commit_orm(&app, tx).await?;
    Ok(Json(row.into()))
}
/// 软删除提供商并关闭登录入口，保留既有身份绑定记录。
#[utoipa::path(delete,path="/system/oauth-providers/{id}",tag="oauth",operation_id="oauth_providers_delete",params(("id"=Uuid,Path)),security(("bearerAuth"=[])),responses((status=204,description="已删除")),
    extensions(("x-rbac" = json!({"group":"system.oauth","name":"删除 OAuth 提供商","legacy":"system.oauth.manage"})))
)]
async fn delete(
    State(app): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let tx = app.db.begin_orm_tx().await.map_err(db)?;
    let r = oauth_providers::Entity::update_many()
        .col_expr(
            oauth_providers::Column::DeletedAt,
            sea_orm::sea_query::Expr::current_timestamp().into(),
        )
        .col_expr(
            oauth_providers::Column::Enabled,
            sea_orm::sea_query::Expr::value(false),
        )
        .col_expr(
            oauth_providers::Column::UpdatedBy,
            sea_orm::sea_query::Expr::value(grants.subject),
        )
        .filter(oauth_providers::Column::Id.eq(id))
        .filter(oauth_providers::Entity::active_condition())
        .exec(&tx)
        .await
        .map_err(db)?;
    if r.rows_affected == 0 {
        return Err(AppError::NotFound);
    }
    PublicCache::Providers.commit_orm(&app, tx).await?;
    Ok(StatusCode::NO_CONTENT)
}
/// 注册提供商后台管理及公开列表路由。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(presets))
        .routes(routes!(detail, update, delete))
        .routes(routes!(toggle))
        .routes(routes!(public))
}
