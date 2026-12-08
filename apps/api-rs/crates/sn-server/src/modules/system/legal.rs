//! 分开保存可编辑草稿、已发布修订与用户确认。发布和确认共用事务级咨询锁，避免用户确认已被替换的修订。
use crate::modules::query as pg;
use sea_orm::sea_query::Alias;
use sea_orm::sea_query::{Asterisk, Expr, ExprTrait, Func, Order, Query};
use sn_db::entities::legal_documents::Column as DocumentColumn;
use sn_db::entities::{legal_documents, user_legal_confirmations};

use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
use crate::{
    AppState,
    extractors::{AuthUser, UserPermissions, ValidatedJson},
    modules::{Api, Paging, Tx, bad},
};
use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sn_core::{error::AppError, new_id};
use sn_db::PageResponse;
use std::collections::BTreeMap;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 一条草稿或发布修订，包含多语言正文及用于确认判断的版本。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Document {
    id: Uuid,
    doc_type: String,
    status: String,
    #[sqlx(json)]
    title: BTreeMap<String, String>,
    #[sqlx(json)]
    content: BTreeMap<String, String>,
    change_summary: Option<String>,
    consent_version: i32,
    requires_reconfirmation: bool,
    published_at: Option<DateTime<Utc>>,
    published_by: Option<Uuid>,
    updated_at: DateTime<Utc>,
}
/// 用户对某类文档的确认记录，保留首次和最近确认的信息。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Confirmation {
    pub doc_type: String,
    revision_id: Uuid,
    pub consent_version: i32,
    first_confirmed_at: DateTime<Utc>,
    last_confirmed_at: DateTime<Utc>,
    confirmation_count: i32,
    first_source: String,
    last_source: String,
    locale: String,
}
/// 按用户读取已保存的确认记录，供用户详情展示。
pub async fn records(state: &AppState, id: Uuid) -> Result<Vec<Confirmation>, AppError> {
    Ok(pg::build(
        Query::select()
            .column(Asterisk)
            .from(user_legal_confirmations::Entity)
            .and_where(Expr::col(user_legal_confirmations::Column::UserId).eq(id))
            .and_where(Expr::col(user_legal_confirmations::Column::DeletedAt).is_null())
            .order_by(user_legal_confirmations::Column::DocType, Order::Asc),
    )
    .all(&state.db.pool)
    .await?)
}
/// 校验文档类别，仅允许服务条款与隐私政策。
fn kind(v: &str) -> Result<&str, AppError> {
    if matches!(v, "terms" | "privacy") {
        Ok(v)
    } else {
        Err(bad("协议类型无效"))
    }
}
/// 已发布文档的版本摘要，供客户端发现更新。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Revision {
    doc_type: String,
    revision_id: Uuid,
    consent_version: i32,
    requires_reconfirmation: bool,
    published_at: DateTime<Utc>,
}
/// 公共版本和用户确认状态共用同一条 DISTINCT ON 投影，每类只取最高的已发布版本。
fn latest_revisions() -> sea_orm::sea_query::SelectStatement {
    use legal_documents::Column as C;
    Query::select()
        .distinct_on([C::DocType])
        .column(C::DocType)
        .expr_as(Expr::col(C::Id), Alias::new("revision_id"))
        .columns([C::ConsentVersion, C::RequiresReconfirmation, C::PublishedAt])
        .from(legal_documents::Entity)
        .and_where(Expr::col(C::Status).eq(pg::literal("published")))
        .and_where(Expr::col(C::DeletedAt).is_null())
        .order_by(C::DocType, Order::Asc)
        .order_by(C::ConsentVersion, Order::Desc)
        .to_owned()
}
/// 列出各类文档当前的公开修订及确认版本。
#[utoipa::path(
    get,
    path = "/system/legal-documents/public/versions",
    tag = "legal",
    operation_id = "legal_versions",
    responses((status = 200, body = Vec<Revision>))
)]
async fn versions(State(state): State<AppState>) -> Api<Vec<Revision>> {
    Ok(Json(
        pg::build(&latest_revisions()).all(&state.db.pool).await?,
    ))
}
/// 按文档类型读取公开发布的正文。
#[utoipa::path(
    get,
    path = "/system/legal-documents/public/{docType}",
    tag = "legal",
    operation_id = "legal_public",
    params(("docType" = String, Path)),
    responses((status = 200, body = Document))
)]
async fn public(State(state): State<AppState>, ApiPath(t): ApiPath<String>) -> Api<Document> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(legal_documents::Entity)
                .and_where(Expr::col(DocumentColumn::DocType).eq(kind(&t)?))
                .and_where(Expr::col(DocumentColumn::Status).eq(pg::literal("published")))
                .and_where(Expr::col(DocumentColumn::DeletedAt).is_null())
                .order_by(DocumentColumn::ConsentVersion, Order::Desc)
                .limit(1),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 对照当前发布修订与用户确认版本得到的确认状态。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ConsentStatus {
    doc_type: String,
    revision_id: Uuid,
    consent_version: i32,
    confirmed: bool,
}
/// 返回当前用户对已发布文档的确认状态。
#[utoipa::path(
    get,
    path = "/system/legal-documents/confirmation-status",
    tag = "legal",
    operation_id = "legal_status",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<ConsentStatus>)),
    extensions(("x-access" = json!("self-service")))
)]
async fn status(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
) -> Api<Vec<ConsentStatus>> {
    use legal_documents::Column as D;
    use user_legal_confirmations::Column as C;
    let latest = Alias::new("latest");
    let kind = || Expr::col((latest.clone(), D::DocType));
    let threshold = pg::subquery(
        Query::select()
            .expr(Expr::col(D::ConsentVersion).max())
            .from(legal_documents::Entity)
            .and_where(Expr::col(D::DocType).eq(kind()))
            .and_where(Expr::col(D::Status).eq(pg::literal("published")))
            .and_where(Expr::col(D::DeletedAt).is_null())
            .and_where(Expr::col(D::RequiresReconfirmation).eq(true))
            .to_owned(),
    );
    let confirmed = Expr::col((user_legal_confirmations::Entity, C::ConsentVersion))
        .gte(Func::coalesce([threshold, Expr::value(1)]));
    let mut query = Query::select();
    query
        .from_subquery(latest_revisions(), latest.clone())
        .column((latest.clone(), Asterisk))
        .expr_as(
            Func::coalesce([confirmed, Expr::value(false)]),
            Alias::new("confirmed"),
        )
        .left_join(
            user_legal_confirmations::Entity,
            Expr::col((user_legal_confirmations::Entity, C::DocType))
                .eq(kind())
                .and(Expr::col(C::UserId).eq(claims.sub))
                .and(Expr::col(C::DeletedAt).is_null()),
        )
        .order_by((latest, D::DocType), Order::Asc);
    Ok(Json(pg::build(&query).all(&state.db.pool).await?))
}
/// 一项确认所对应的文档和修订，由服务端核对当前版本。
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsentItem {
    doc_type: String,
    revision_id: Uuid,
}
/// 用户提交的一组法务确认以及可选语言。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct Consent {
    #[validate(length(min = 1, max = 2))]
    legal_confirmations: Vec<ConsentItem>,
    locale: Option<String>,
}
/// 取得法务模块共用的事务级咨询锁，让发布、草稿修改与用户确认按顺序执行。
async fn lock(tx: &mut Tx<'_>) -> Result<(), AppError> {
    // 发布、草稿保存与用户确认跨多行，使用同一事务锁串行确定生效版本。
    sqlx::query("SELECT pg_advisory_xact_lock(5152010)")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
/// 在调用方事务内核对修订并维护首次、最近及累计确认信息，注册流程也可复用。
pub async fn confirm_items(
    tx: &mut Tx<'_>,
    id: Uuid,
    items: &[ConsentItem],
    locale: &str,
    source: &str,
) -> Result<(), AppError> {
    if items.is_empty() {
        return Ok(());
    }
    if items.len() > 2 || locale.is_empty() || locale.len() > 32 {
        return Err(bad("确认记录或语言无效"));
    }
    lock(tx).await?;
    for item in items {
        let (revision, version): (Uuid, i32) = pg::build(
            Query::select()
                .columns([DocumentColumn::Id, DocumentColumn::ConsentVersion])
                .from(legal_documents::Entity)
                .and_where(Expr::col(DocumentColumn::DocType).eq(kind(&item.doc_type)?))
                .and_where(Expr::col(DocumentColumn::Status).eq(pg::literal("published")))
                .and_where(Expr::col(DocumentColumn::DeletedAt).is_null())
                .order_by(DocumentColumn::ConsentVersion, Order::Desc)
                .limit(1),
        )
        .one(&mut **tx)
        .await?;
        if revision != item.revision_id {
            return Err(AppError::Conflict("协议版本已更新，请重新确认".into()));
        }
        use sea_orm::sea_query::{Keyword, OnConflict, SimpleExpr};
        use user_legal_confirmations::Column as C;
        let excluded_revision = Expr::col((Alias::new("excluded"), C::RevisionId));
        let conflict = OnConflict::columns([C::UserId, C::DocType])
            .value(C::DeletedAt, SimpleExpr::Keyword(Keyword::Null))
            .update_columns([C::RevisionId, C::ConsentVersion, C::LastSource, C::Locale])
            .value(C::LastConfirmedAt, Expr::current_timestamp())
            .value(
                C::ConfirmationCount,
                Expr::col((user_legal_confirmations::Entity, C::ConfirmationCount)).add(1),
            )
            .action_and_where(
                Expr::col((user_legal_confirmations::Entity, C::DeletedAt))
                    .is_not_null()
                    .or(Expr::col((user_legal_confirmations::Entity, C::RevisionId))
                        .ne(excluded_revision)),
            )
            .to_owned();
        pg::build(
            pg::insert(
                user_legal_confirmations::Entity,
                [
                    (C::Id, Expr::value(new_id())),
                    (C::UserId, Expr::value(id)),
                    (C::DocType, Expr::value(item.doc_type.clone())),
                    (C::RevisionId, Expr::value(revision)),
                    (C::ConsentVersion, Expr::value(version)),
                    (C::FirstSource, Expr::value(source)),
                    (C::LastSource, Expr::value(source)),
                    (C::Locale, Expr::value(locale)),
                ],
            )
            .on_conflict(conflict),
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}
/// 为当前用户保存一组确认记录，任一项无效时整组回滚。
#[utoipa::path(
    post,
    path = "/system/legal-documents/confirmations",
    tag = "legal",
    operation_id = "legal_confirm",
    request_body = Consent,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Vec<Confirmation>)),
    extensions(("x-access" = json!("self-service")))
)]
async fn confirm(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ValidatedJson(input): ValidatedJson<Consent>,
) -> Api<Vec<Confirmation>> {
    let mut tx = state.db.pool.begin().await?;
    confirm_items(
        &mut tx,
        claims.sub,
        &input.legal_confirmations,
        input.locale.as_deref().unwrap_or("zh-CN"),
        "in_app",
    )
    .await?;
    tx.commit().await?;
    Ok(Json(records(&state, claims.sub).await?))
}
/// 读取指定类型的活跃草稿，尚未编辑时允许为空。
#[utoipa::path(
    get,
    path = "/system/legal-documents/{docType}/draft",
    tag = "legal",
    operation_id = "legal_draft",
    params(("docType" = String, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Option<Document>)),
    extensions(("x-rbac" = json!({"group":"system.legal","name":"读取协议与隐私草稿","legacy":"system.legal.manage"})))
)]
async fn draft(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(t): ApiPath<String>,
) -> Api<Option<Document>> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(legal_documents::Entity)
                .and_where(Expr::col(DocumentColumn::DocType).eq(kind(&t)?))
                .and_where(Expr::col(DocumentColumn::Status).eq(pg::literal("draft")))
                .and_where(Expr::col(DocumentColumn::DeletedAt).is_null()),
        )
        .optional(&state.db.pool)
        .await?,
    ))
}
/// 草稿的多语言标题、正文与变更摘要。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct DraftInput {
    title: BTreeMap<String, String>,
    content: BTreeMap<String, String>,
    change_summary: Option<String>,
}
/// 保存指定类型的草稿，同一类型仅保留一个活跃草稿。
#[utoipa::path(
    put,
    path = "/system/legal-documents/{docType}/draft",
    tag = "legal",
    operation_id = "legal_save",
    params(("docType" = String, Path)),
    request_body = DraftInput,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Document)),
    extensions(("x-rbac" = json!({"group":"system.legal","name":"保存协议与隐私草稿","legacy":"system.legal.manage"})))
)]
async fn save(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(t): ApiPath<String>,
    ValidatedJson(input): ValidatedJson<DraftInput>,
) -> Api<Document> {
    if input.title.is_empty()
        || input.title.keys().ne(input.content.keys())
        || input
            .title
            .values()
            .chain(input.content.values())
            .any(|state| state.trim().is_empty())
    {
        return Err(bad("请为各语言填写标题和正文"));
    }
    let mut tx = state.db.pool.begin().await?;
    lock(&mut tx).await?;
    // 冲突条件与每种文档仅有一份活跃草稿的局部索引对应，已发布历史不参与覆盖。
    let doc = sqlx::query_as("
        INSERT INTO legal_documents(id,
                        doc_type, status, title, content, change_summary)
        VALUES($1,$2,'draft',$3,$4,$5) ON CONFLICT(doc_type)
        WHERE status = 'draft'
            AND deleted_at IS NULL DO
            UPDATE
            SET title = excluded.title,content = excluded.content,change_summary = excluded.change_summary RETURNING *
    ")
        .bind(new_id())
        .bind(kind(&t)?)
        .bind(sqlx::types::Json(input.title))
        .bind(sqlx::types::Json(input.content))
        .bind(input.change_summary)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(doc))
}
/// 发布时指定本次变更是否需要用户重新确认。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct Publish {
    requires_reconfirmation: bool,
}
/// 在文档锁保护下发布草稿，将同类文档的最高确认版本加一，并单独记录本次是否要求重新确认。
#[utoipa::path(
    post,
    path = "/system/legal-documents/{docType}/publish",
    tag = "legal",
    operation_id = "legal_publish",
    params(("docType" = String, Path)),
    request_body = Publish,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Document)),
    extensions(("x-rbac" = json!({"group":"system.legal","name":"发布协议与隐私","legacy":"system.legal.manage"})))
)]
async fn publish(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(t): ApiPath<String>,
    ValidatedJson(input): ValidatedJson<Publish>,
) -> Api<Document> {
    let mut tx = state.db.pool.begin().await?;
    lock(&mut tx).await?;
    let doc = pg::build(
        Query::update()
            .table(legal_documents::Entity)
            .value(DocumentColumn::Status, pg::literal("published"))
            .value(DocumentColumn::PublishedAt, Expr::current_timestamp())
            .value(DocumentColumn::PublishedBy, Expr::value(grants.subject))
            .value(
                DocumentColumn::RequiresReconfirmation,
                Expr::value(input.requires_reconfirmation),
            )
            .value(
                DocumentColumn::ConsentVersion,
                pg::subquery(
                    Query::select()
                        .expr(
                            Func::coalesce([
                                Expr::col(DocumentColumn::ConsentVersion).max(),
                                Expr::value(0),
                            ])
                            .add(1),
                        )
                        .from(legal_documents::Entity)
                        .and_where(Expr::col(DocumentColumn::DocType).eq(kind(&t)?))
                        .and_where(Expr::col(DocumentColumn::Status).eq(pg::literal("published")))
                        .to_owned(),
                ),
            )
            .and_where(Expr::col(DocumentColumn::DocType).eq(kind(&t)?))
            .and_where(Expr::col(DocumentColumn::Status).eq(pg::literal("draft")))
            .and_where(Expr::col(DocumentColumn::DeletedAt).is_null())
            .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(doc))
}
/// 按页列出指定类型的已发布修订。
#[utoipa::path(
    get,
    path = "/system/legal-documents/{docType}/history",
    tag = "legal",
    operation_id = "legal_history",
    params(("docType" = String, Path),Paging),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Document>)),
    extensions(("x-rbac" = json!({"group":"system.legal","name":"查询协议与隐私历史","legacy":"system.legal.manage"})))
)]
async fn history(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath(t): ApiPath<String>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<Document>> {
    kind(&t)?;
    pg::page(
        &state,
        &paging,
        Query::select()
            .column(Asterisk)
            .from(legal_documents::Entity)
            .and_where(Expr::col(DocumentColumn::DocType).eq(t))
            .and_where(Expr::col(DocumentColumn::Status).eq(pg::literal("published")))
            .and_where(Expr::col(DocumentColumn::DeletedAt).is_null())
            .order_by(DocumentColumn::ConsentVersion, Order::Desc)
            .to_owned(),
    )
    .await
}
/// 同时按类型与修订 ID 读取历史正文。
#[utoipa::path(
    get,
    path = "/system/legal-documents/{docType}/history/{revisionId}",
    tag = "legal",
    operation_id = "legal_revision",
    params(("docType" = String, Path),("revisionId" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, body = Document)),
    extensions(("x-rbac" = json!({"group":"system.legal","name":"查询协议与隐私修订详情","legacy":"system.legal.manage"})))
)]
async fn revision(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ApiPath((t, id)): ApiPath<(String, Uuid)>,
) -> Api<Document> {
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(legal_documents::Entity)
                .and_where(Expr::col(DocumentColumn::DocType).eq(kind(&t)?))
                .and_where(Expr::col(DocumentColumn::Id).eq(id))
                .and_where(Expr::col(DocumentColumn::Status).eq(pg::literal("published")))
                .and_where(Expr::col(DocumentColumn::DeletedAt).is_null()),
        )
        .one(&state.db.pool)
        .await?,
    ))
}

/// 挂载 `/system/legal-documents` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(versions))
        .routes(routes!(public))
        .routes(routes!(status))
        .routes(routes!(confirm))
        .routes(routes!(draft))
        .routes(routes!(save))
        .routes(routes!(publish))
        .routes(routes!(history))
        .routes(routes!(revision))
}
