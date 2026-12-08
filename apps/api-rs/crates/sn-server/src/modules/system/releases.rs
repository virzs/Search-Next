//! 从项目指定的 GitHub 仓库读取候选版本，并用 Redis 短期缓存。正式发布记录独立保存在 PostgreSQL。
use crate::modules::query as pg;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use sn_db::{entities::release_publications as entity, orm::SoftDeleteEntity};

use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
    modules::{Api, Paging, bad},
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id};
use sn_db::PageResponse;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 上游候选发布的摘要，保留 GitHub 的发布 ID 供正式登记。
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    github_release_id: i64,
    tag_name: String,
    title: String,
    content: String,
    release_url: String,
    release_published_at: Option<DateTime<Utc>>,
}
/// 从 GitHub Releases 响应中读取的字段，草稿不会列为候选。
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
struct GithubRelease {
    id: i64,
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    html_url: String,
    published_at: Option<DateTime<Utc>>,
    draft: bool,
}
/// 从 HTTPS GitHub 仓库地址中提取并校验 owner 和仓库名，用于构造固定 API 目标。
fn repository(url: &str) -> Result<(&str, &str), AppError> {
    let slug = url
        .trim()
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")
        .ok_or_else(|| bad("请配置 GitHub 仓库的 HTTPS 地址"))?;
    let (owner, repo) = slug
        .strip_suffix(".git")
        .unwrap_or(slug)
        .split_once('/')
        .ok_or_else(|| bad("仓库地址缺少仓库名"))?;
    if [owner, repo].iter().any(|v| {
        v.is_empty()
            || *v == "."
            || *v == ".."
            || !v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    }) {
        return Err(bad("GitHub 仓库地址无效"));
    }
    Ok((owner, repo))
}
/// 按仓库查缓存，未命中时读取 GitHub Releases 并排除草稿。
#[utoipa::path(
    get,
    path = "/system/versions/release-candidates",
    tag = "releases",
    operation_id = "releases_candidates",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<Candidate>)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"查询候选发布版本","legacy":"system.version.manage"})))
)]
async fn candidates(
    State(state): State<AppState>,
    _grants: UserPermissions,
) -> Api<Vec<Candidate>> {
    let p = super::project::current(&state).await?;
    let url = p.release_config["repositoryUrl"]
        .as_str()
        .ok_or_else(|| bad("请先配置发布仓库地址"))?;
    let (owner, repo) = repository(url)?;
    let key = format!("release:candidates:{owner}/{repo}");
    if let Some(v) = state.cache.get(&key).await?
        && let Ok(data) = serde_json::from_str(&v)
    {
        return Ok(Json(data));
    }
    let response = state
        .http
        .get(format!(
            "https://api.github.com/repos/{owner}/{repo}/releases"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| AppError::Unavailable("GitHub Releases 请求失败".into()))?;
    if !response.status().is_success() {
        return Err(AppError::Unavailable(format!(
            "GitHub Releases 返回 HTTP {}",
            response.status().as_u16()
        )));
    }
    let rows: Vec<GithubRelease> = response
        .json()
        .await
        .map_err(|_| AppError::Unavailable("GitHub Releases 返回格式无效".into()))?;
    let data: Vec<_> = rows
        .into_iter()
        .filter(|v| !v.draft)
        .map(|v| Candidate {
            github_release_id: v.id,
            title: v.name.unwrap_or_else(|| v.tag_name.clone()),
            tag_name: v.tag_name,
            content: v.body.unwrap_or_default(),
            release_url: v.html_url,
            release_published_at: v.published_at,
        })
        .collect();
    state
        .cache
        .set_ex(
            &key,
            &serde_json::to_string(&data).map_err(|_| AppError::Internal)?,
            120,
        )
        .await?;
    Ok(Json(data))
}
/// 已登记的 Web 或管理端发布记录，保留上游版本和本地发布时间。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Publication {
    id: Uuid,
    component: String,
    github_release_id: i64,
    tag_name: String,
    version: String,
    title: String,
    content: String,
    release_url: String,
    release_published_at: Option<DateTime<Utc>>,
    published_at: DateTime<Utc>,
    created_by: Uuid,
}
impl TryFrom<entity::Model> for Publication {
    type Error = AppError;
    fn try_from(model: entity::Model) -> Result<Self, Self::Error> {
        Ok(Self {
            id: model.id,
            component: model.component,
            github_release_id: model.github_release_id,
            tag_name: model.tag_name,
            version: model.version,
            title: model.title,
            content: model.content,
            release_url: model.release_url,
            release_published_at: model.release_published_at.map(|t| t.to_utc()),
            published_at: model.published_at.to_utc(),
            created_by: model.created_by.ok_or(AppError::Internal)?,
        })
    }
}

/// 将上游发布登记到目标组件时所需的内容及来源资料。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct PublicationInput {
    component: String,
    #[validate(range(min = 1))]
    github_release_id: i64,
    #[validate(length(min = 1))]
    tag_name: String,
    #[validate(length(min = 1))]
    version: String,
    #[validate(length(min = 1))]
    title: String,
    content: String,
    #[validate(url)]
    release_url: String,
    release_published_at: Option<DateTime<Utc>>,
}
/// 按 web 或 admin 限定发布记录的查询范围。
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
struct Component {
    component: Option<String>,
}
/// 对同一组件筛选条件计算发布记录总数并分页读取。
async fn page(
    state: &AppState,
    paging: Paging,
    filter: Component,
) -> Api<PageResponse<Publication>> {
    let mut query = entity::Entity::active();
    if let Some(value) = filter.component {
        query = query.filter(entity::Column::Component.eq(value));
    }
    pg::entity_page(
        state,
        &paging,
        query
            .order_by_desc(entity::Column::PublishedAt)
            .order_by_desc(entity::Column::Id),
    )
    .await
}
/// 管理端分页查询已登记的发布记录。
#[utoipa::path(
    get,
    path = "/system/versions/release-publications",
    tag = "releases",
    operation_id = "releases_list",
    params(Paging,Component),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Publication>)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"查询发布记录列表","legacy":"system.version.manage"})))
)]
async fn list(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filter): ApiQuery<Component>,
) -> Api<PageResponse<Publication>> {
    page(&state, paging, filter).await
}
/// 公开分页展示正式发布记录，可按组件筛选。
#[utoipa::path(
    get,
    path = "/system/versions/release-publications/public",
    tag = "releases",
    operation_id = "releases_public",
    params(Paging,Component),
    responses((status = 200, body = PageResponse<Publication>))
)]
async fn public(
    State(state): State<AppState>,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filter): ApiQuery<Component>,
) -> Api<PageResponse<Publication>> {
    page(&state, paging, filter).await
}
/// 获取目标组件最近一次正式发布的信息。
#[utoipa::path(
    get,
    path = "/system/versions/release-publications/latest",
    tag = "releases",
    operation_id = "releases_latest",
    params(Component),
    responses((status = 200, body = Option<Publication>))
)]
async fn latest(
    State(state): State<AppState>,
    ApiQuery(filter): ApiQuery<Component>,
) -> Api<Option<Publication>> {
    let mut query = entity::Entity::active();
    if let Some(value) = filter.component {
        query = query.filter(entity::Column::Component.eq(value));
    }
    let row = query
        .order_by_desc(entity::Column::PublishedAt)
        .order_by_desc(entity::Column::Id)
        .one(state.db.orm())
        .await
        .map_err(pg::orm_error)?;
    Ok(Json(row.map(Publication::try_from).transpose()?))
}
/// 按主键读取发布记录详情，记录缺失时返回 404。
#[utoipa::path(
    get,
    path = "/system/versions/release-publications/{id}",
    tag = "releases",
    operation_id = "releases_detail",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Publication)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"查询发布记录详情","legacy":"system.version.manage"})))
)]
async fn detail(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Publication> {
    let row = entity::Entity::active()
        .filter(entity::Column::Id.eq(id))
        .one(state.db.orm())
        .await
        .map_err(pg::orm_error)?
        .ok_or(AppError::NotFound)?;
    Ok(Json(row.try_into()?))
}
/// 在事务内保存发布记录的字段，创建和更新共用相同的校验。
async fn write(
    state: &AppState,
    grants: UserPermissions,
    id: Option<Uuid>,
    input: PublicationInput,
) -> Api<Publication> {
    if !matches!(input.component.as_str(), "web" | "admin") {
        return Err(bad("组件须为 web 或 admin"));
    }
    let mut model = entity::ActiveModel {
        component: Set(input.component),
        github_release_id: Set(input.github_release_id),
        tag_name: Set(input.tag_name),
        version: Set(input.version),
        title: Set(input.title),
        content: Set(input.content),
        release_url: Set(input.release_url),
        release_published_at: Set(input.release_published_at.map(|t| t.fixed_offset())),
        ..Default::default()
    };
    let row = if let Some(id) = id {
        entity::Entity::update_many()
            .set(model)
            .filter(entity::Column::Id.eq(id))
            .filter(entity::Entity::active_condition())
            .exec_with_returning(state.db.orm())
            .await
            .map_err(pg::orm_error)?
            .pop()
            .ok_or(AppError::NotFound)?
    } else {
        let id = new_id();
        model.id = Set(id);
        model.created_by = Set(Some(grants.subject));
        model.insert(state.db.orm()).await.map_err(pg::orm_error)?
    };
    Ok(Json(row.try_into()?))
}
/// 校验输入后创建发布记录记录。
#[utoipa::path(
    post,
    path = "/system/versions/release-publications",
    tag = "releases",
    operation_id = "releases_create",
    request_body = PublicationInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Publication)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"新增发布记录","legacy":"system.version.manage"})))
)]
async fn create(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<PublicationInput>,
) -> Api<Publication> {
    write(&state, grants, None, input).await
}
/// 更新指定的发布记录记录，并返回保存后的状态。
#[utoipa::path(
    put,
    path = "/system/versions/release-publications/{id}",
    tag = "releases",
    operation_id = "releases_update",
    params(("id" = Uuid, Path)),
    request_body = PublicationInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Publication)),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"修改发布记录","legacy":"system.version.manage"})))
)]
async fn update(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<PublicationInput>,
) -> Api<Publication> {
    write(&state, grants, Some(id), input).await
}
/// 删除指定的发布记录记录，使其退出活跃集合。
#[utoipa::path(
    delete,
    path = "/system/versions/release-publications/{id}",
    tag = "releases",
    operation_id = "releases_delete",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"system.versions","name":"删除发布记录","legacy":"system.version.manage"})))
)]
async fn delete(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    pg::soft_delete::<entity::Entity>(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/system/versions` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(candidates))
        .routes(routes!(list))
        .routes(routes!(public))
        .routes(routes!(latest))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
}

#[cfg(test)]
mod tests {
    use super::GithubRelease;
    use serde_json::json;

    #[test]
    fn reads_github_release_wire_fields() {
        let release: GithubRelease=serde_json::from_value(json!({"id":42,"tag_name":"v1","name":null,"body":null,"html_url":"https://github.com/example/project/releases/tag/v1","published_at":"2026-01-01T00:00:00Z","draft":false})).unwrap();
        assert_eq!(release.tag_name, "v1");
        assert!(release.published_at.is_some());
    }
}
