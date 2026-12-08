//! 在登录、注册和管理端之间共享项目设置。公开响应单独构造，验证码服务的秘密密钥只在服务端使用。
use crate::modules::public_cache::PublicCache;
use crate::modules::query as pg;
use sea_orm::sea_query::{Alias, Asterisk, Expr, ExprTrait, Func, OnConflict, Query, SimpleExpr};
use sn_db::entities::projects as projects_table;
use sn_db::entities::projects::Column as ProjectColumn;

use crate::extractors::ApiPath;
use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
    modules::{Api, bad},
};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sn_core::{error::AppError, new_id};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 注册入口的展示信息和强制校验策略，缺省值也适用于已有配置。
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RegisterConfig {
    pub title: Option<String>,
    pub sub_title: Option<String>,
    pub register_disabled_tip: Option<String>,
    pub allow_register: bool,
    pub force_email_captcha: bool,
    pub force_invitation_code: bool,
}
impl Default for RegisterConfig {
    fn default() -> Self {
        Self {
            title: None,
            sub_title: None,
            register_disabled_tip: None,
            allow_register: true,
            force_email_captcha: false,
            force_invitation_code: false,
        }
    }
}
/// 控制后台登录的角色集合，与账号管理员身份及超级管理员角色共同判断。
#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct AdminAccess {
    pub login_role_ids: Vec<Uuid>,
}
impl AdminAccess {
    /// 根据账号类型、超管标记和允许登录的角色 ID 判断后台准入。
    pub(crate) fn allows(&self, user_type: i16, grants: &UserPermissions) -> bool {
        user_type == 0
            || grants.is_super_admin
            || grants
                .roles
                .iter()
                .any(|role| self.login_role_ids.contains(&role.id))
    }
}
/// 站点人机验证的完整服务端设置，包括向验证服务提交的秘密密钥。
#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Turnstile {
    pub enabled: bool,
    pub site_key: Option<String>,
    pub secret_key: Option<String>,
}
/// 从数据库读取的完整站点配置，管理端及认证逻辑使用其中不同部分。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub login_config: Value,
    #[sqlx(json)]
    pub register_config: RegisterConfig,
    #[sqlx(json)]
    pub turnstile_config: Turnstile,
    #[sqlx(json)]
    pub admin_access: AdminAccess,
    pub release_config: Value,
    pub site_config: Value,
}
/// 读取当前活跃项目，供各业务模块共用同一组策略。
pub async fn current(state: &AppState) -> Result<Project, AppError> {
    Ok(project_query().one(&state.db.pool).await?)
}
/// 公开投影与管理读取共用当前项目的选择条件。
fn project_query() -> pg::Built {
    pg::build(
        Query::select()
            .column(Asterisk)
            .from(projects_table::Entity)
            .and_where(Expr::col(ProjectColumn::DeletedAt).is_null()),
    )
}
/// 公开人机验证开关与站点公钥，显式限定可序列化字段。
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct PublicTurnstile {
    enabled: bool,
    site_key: Option<String>,
}
/// 登录和注册页面可读取的站点信息，采用独立的公开字段集合。
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct PublicProject {
    name: String,
    description: Option<String>,
    login: Value,
    register: RegisterConfig,
    turnstile: PublicTurnstile,
    site: Value,
}
/// 按公开模型组装站点信息，只投影客户端需要的人机验证字段。
#[utoipa::path(
    get,
    path = "/system/project/public",
    tag = "project",
    operation_id = "project_public",
    responses((status = 200, body = PublicProject))
)]
async fn public(State(state): State<AppState>) -> Api<PublicProject> {
    PublicCache::Project
        .read(&state, |db| {
            Box::pin(async move {
                let p = project_query().one::<Project>(&mut *db).await?;
                Ok(PublicProject {
                    name: p.name,
                    description: p.description,
                    login: p.login_config,
                    register: p.register_config,
                    site: p.site_config,
                    turnstile: PublicTurnstile {
                        enabled: p.turnstile_config.enabled,
                        site_key: p.turnstile_config.site_key,
                    },
                })
            })
        })
        .await
}
/// 按主键读取站点配置详情，记录缺失时返回 404。
#[utoipa::path(
    get,
    path = "/system/project",
    tag = "project",
    operation_id = "project_detail",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Project)),
    extensions(("x-rbac" = json!({"group":"system.project","name":"查询站点设置","legacy":"system.project.manage"})))
)]
async fn detail(State(state): State<AppState>, _grants: UserPermissions) -> Api<Project> {
    Ok(Json(current(&state).await?))
}
/// 新建或更新项目的可选字段，未提供的设置沿用现有配置。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectSettings {
    #[validate(length(min = 1, max = 200))]
    name: Option<String>,
    description: Option<String>,
    login_config: Option<Value>,
    register_config: Option<RegisterConfig>,
    turnstile_config: Option<Turnstile>,
    admin_access: Option<AdminAccess>,
    release_config: Option<Value>,
    site_config: Option<Value>,
}
/// 在事务内保存站点配置的字段，创建和更新共用相同的校验。
async fn write(
    state: &AppState,
    _grants: UserPermissions,
    id: Option<Uuid>,
    input: ProjectSettings,
) -> Api<Project> {
    if input.turnstile_config.as_ref().is_some_and(|t| {
        t.enabled
            && (t.site_key.as_deref().unwrap_or("").is_empty()
                || t.secret_key.as_deref().unwrap_or("").is_empty())
    }) {
        return Err(bad("启用人机验证需要站点密钥和服务端密钥"));
    }
    if [
        &input.login_config,
        &input.release_config,
        &input.site_config,
    ]
    .iter()
    .any(|input| input.as_ref().is_some_and(|j| !j.is_object()))
    {
        return Err(bad("项目配置须为 JSON 对象"));
    }
    let mut tx = state.db.pool.begin().await?;
    if id.is_none() {
        pg::build(
            pg::insert(
                projects_table::Entity,
                [(ProjectColumn::Id, Expr::value(new_id()))],
            )
            .on_conflict(OnConflict::new().do_nothing().to_owned()),
        )
        .execute(&mut *tx)
        .await?;
    }
    let p = pg::build(
        Query::update()
            .table(projects_table::Entity)
            .value(
                ProjectColumn::Name,
                Func::coalesce([
                    Expr::value(input.name),
                    SimpleExpr::from(Expr::col(ProjectColumn::Name)),
                ]),
            )
            .value(
                ProjectColumn::Description,
                Func::coalesce([
                    Expr::value(input.description),
                    SimpleExpr::from(Expr::col(ProjectColumn::Description)),
                ]),
            )
            .value(
                ProjectColumn::LoginConfig,
                Func::coalesce([
                    Expr::value(input.login_config),
                    SimpleExpr::from(Expr::col(ProjectColumn::LoginConfig)),
                ]),
            )
            .value(
                ProjectColumn::RegisterConfig,
                Func::coalesce([
                    Expr::value(input.register_config.map(|input| json!(input))),
                    SimpleExpr::from(Expr::col(ProjectColumn::RegisterConfig)),
                ]),
            )
            .value(
                ProjectColumn::TurnstileConfig,
                Func::coalesce([
                    Expr::value(input.turnstile_config.map(|input| json!(input))),
                    SimpleExpr::from(Expr::col(ProjectColumn::TurnstileConfig)),
                ]),
            )
            .value(
                ProjectColumn::AdminAccess,
                Func::coalesce([
                    Expr::value(input.admin_access.map(|input| json!(input))),
                    SimpleExpr::from(Expr::col(ProjectColumn::AdminAccess)),
                ]),
            )
            .value(
                ProjectColumn::ReleaseConfig,
                Func::coalesce([
                    Expr::value(input.release_config),
                    SimpleExpr::from(Expr::col(ProjectColumn::ReleaseConfig)),
                ]),
            )
            .value(
                ProjectColumn::SiteConfig,
                Func::coalesce([
                    Expr::value(input.site_config),
                    SimpleExpr::from(Expr::col(ProjectColumn::SiteConfig)),
                ]),
            )
            .and_where(Expr::col(ProjectColumn::DeletedAt).is_null())
            .and_where(
                Expr::value(id.to_owned())
                    .cast_as(Alias::new("uuid"))
                    .is_null()
                    .or(Expr::col(ProjectColumn::Id).eq(id.to_owned())),
            )
            .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    PublicCache::Project.commit(state, tx).await?;
    Ok(Json(p))
}
/// 保存当前项目设置，与按 ID 更新的入口共用写入逻辑。
#[utoipa::path(
    post,
    path = "/system/project",
    tag = "project",
    operation_id = "project_configure",
    request_body = ProjectSettings,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Project)),
    extensions(("x-rbac" = json!({"group":"system.project","name":"保存站点设置","legacy":"system.project.manage"})))
)]
async fn configure(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<ProjectSettings>,
) -> Api<Project> {
    write(&state, grants, None, input).await
}
/// 更新指定的站点配置记录，并返回保存后的状态。
#[utoipa::path(
    put,
    path = "/system/project/{id}",
    tag = "project",
    operation_id = "project_update",
    params(("id" = Uuid, Path)),
    request_body = ProjectSettings,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Project)),
    extensions(("x-rbac" = json!({"group":"system.project","name":"修改站点设置","legacy":"system.project.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<ProjectSettings>,
) -> Api<Project> {
    write(&state, grants, Some(id), input).await
}

/// 挂载 `/system/project` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(public))
        .routes(routes!(detail))
        .routes(routes!(configure))
        .routes(routes!(update))
}
