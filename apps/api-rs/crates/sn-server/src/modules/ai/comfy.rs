//! 将图像生成任务登记入库后投递给 ComfyUI 中继。回调以共享密钥鉴权，任务状态和中继心跳分别维护。
use crate::modules::query as pg;
use sea_orm::sea_query::{Asterisk, Expr, Query};
use sea_orm::{ColumnTrait as _, QueryFilter as _, QueryOrder as _, QuerySelect as _};
use sn_db::entities::ai_comfy_jobs;
use sn_db::entities::ai_comfy_jobs::Column as JobColumn;
use sn_db::orm::SoftDeleteEntity as _;

use super::prelude::*;
use axum::{extract::FromRequestParts, http::request::Parts};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// 使用中继共享密钥鉴权的回调身份，仅用于中继上报接口。
struct Relay;
impl FromRequestParts<AppState> for Relay {
    type Rejection = AppError;
    /// 比较共享密钥时使用固定时间比较，避免普通字符串比较在首个不匹配字节处提前结束。
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let secret = state
            .config
            .comfyui_relay_secret
            .as_ref()
            .ok_or_else(|| AppError::Unavailable("尚未配置 ComfyUI relay 凭据".into()))?;
        let provided = parts
            .headers
            .get("x-relay-secret")
            .and_then(|v| v.to_str().ok())
            .or_else(|| {
                parts
                    .headers
                    .get("authorization")
                    .and_then(|h| h.to_str().ok())
                    .and_then(|h| h.split_once(' '))
                    .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
                    .map(|(_, token)| token)
            })
            .ok_or(AppError::Unauthorized)?;
        if !bool::from(
            Sha256::digest(secret.as_bytes()).ct_eq(&Sha256::digest(provided.as_bytes())),
        ) {
            return Err(AppError::Unauthorized);
        }
        Ok(Self)
    }
}
/// 文生图与图生图的生成参数，图生图还需提交图像输入。
#[derive(Deserialize, Serialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImagePrompt {
    #[validate(length(max = 16000))]
    prompt: Option<String>,
    #[serde(alias = "negative_prompt")]
    negative_prompt: Option<String>,
    #[validate(range(min = 1, max = 8192))]
    width: Option<u32>,
    #[validate(range(min = 1, max = 8192))]
    height: Option<u32>,
    #[validate(range(min = 1, max = 200))]
    steps: Option<u32>,
    cfg: Option<f64>,
    seed: Option<i64>,
    #[serde(alias = "sampler_name")]
    sampler_name: Option<String>,
    image: Option<String>,
    #[validate(range(min = 0.0, max = 1.0))]
    strength: Option<f64>,
}
/// 图像生成任务的所属用户、状态、输入及处理结果。
#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Job {
    id: Uuid,
    user_id: Option<Uuid>,
    job_type: String,
    status: String,
    prompt_payload: Value,
    result_payload: Option<Value>,
    error_message: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}
/// 先建立任务记录，再请求中继执行。投递失败时记录失败以供查询。
async fn submit(state: AppState, user: Uuid, kind: &'static str, input: ImagePrompt) -> Api<Job> {
    if kind == "text2image" && input.prompt.as_deref().unwrap_or("").trim().is_empty() {
        return Err(bad("文生图需要 prompt"));
    }
    if kind == "image2image" && input.image.as_deref().unwrap_or("").trim().is_empty() {
        return Err(bad("图生图需要 image"));
    }
    let secret = state
        .config
        .comfyui_relay_secret
        .as_deref()
        .ok_or_else(|| AppError::Unavailable("尚未配置 ComfyUI relay 凭据".into()))?;
    let base = super::endpoint(&state.config.comfyui_relay_url)?;
    super::credential_transport(&base)?;
    let callback = super::endpoint(&state.config.comfyui_callback_url)?;
    let id = new_id();
    let mut params = json!({"prompt":input.prompt.unwrap_or_default(),"negative_prompt":input.negative_prompt.unwrap_or_default(),"width":input.width.unwrap_or(512),"height":input.height.unwrap_or(512),"steps":input.steps.unwrap_or(20),"cfg":input.cfg.unwrap_or(7.0),"seed":input.seed.unwrap_or(-1),"sampler_name":input.sampler_name.unwrap_or_else(||"euler".into())});
    if kind == "image2image" {
        params["image"] = json!(input.image);
        params["strength"] = json!(input.strength.unwrap_or(0.6));
    }
    pg::build(&pg::insert(
        ai_comfy_jobs::Entity,
        [
            (JobColumn::Id, Expr::value(id)),
            (JobColumn::UserId, Expr::value(user)),
            (JobColumn::JobType, Expr::value(kind)),
            (JobColumn::PromptPayload, Expr::value(params.to_owned())),
        ],
    ))
    .execute(&state.db.pool)
    .await?;
    let endpoint = format!(
        "{}/relay/comfyui/{kind}",
        base.as_str().trim_end_matches('/')
    );
    let result=state.http.post(endpoint).header("x-relay-secret",secret)
        .json(&json!({"jobId":id,"params":params,"callbackBaseUrl":callback.as_str().trim_end_matches('/')})).send().await;
    match result {
        Ok(response) if response.status().is_success() => {}
        Err(error) if !error.is_connect() => {
            // 请求可能已被中继接收。保留任务，允许认证回调确认最终状态。
            pg::build(
                Query::update()
                    .table(ai_comfy_jobs::Entity)
                    .value(JobColumn::ErrorMessage, pg::literal("投递结果待中继确认"))
                    .and_where(Expr::col(JobColumn::Id).eq(id))
                    .and_where(Expr::col(JobColumn::Status).eq(pg::literal("queued"))),
            )
            .execute(&state.db.pool)
            .await?;
        }
        _ => {
            let updated = pg::build(
                Query::update()
                    .table(ai_comfy_jobs::Entity)
                    .value(JobColumn::Status, pg::literal("failed"))
                    .value(JobColumn::ErrorMessage, pg::literal("任务投递失败"))
                    .and_where(Expr::col(JobColumn::Id).eq(id))
                    .and_where(Expr::col(JobColumn::Status).eq(pg::literal("queued"))),
            )
            .execute(&state.db.pool)
            .await?;
            if updated.rows_affected() > 0 {
                return Err(AppError::Unavailable("ComfyUI 任务投递失败".into()));
            }
        }
    }
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(ai_comfy_jobs::Entity)
                .and_where(Expr::col(JobColumn::Id).eq(id)),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 为当前用户创建文生图任务。
#[utoipa::path(
    post, path="/ai/comfyui/text2image", tag="comfyui", operation_id="comfyui_text",
    request_body=ImagePrompt,
    security(("bearerAuth"=[])),
    responses((status=200,body=Job)),
    extensions(("x-access" = json!("self-service")))
)]
async fn text(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    AiJson(input): AiJson<ImagePrompt>,
) -> Api<Job> {
    state
        .ai_tasks
        .clone()
        .spawn(submit(state, claims.sub, "text2image", input))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 校验图像输入并为当前用户创建图生图任务。
#[utoipa::path(
    post, path="/ai/comfyui/image2image", tag="comfyui", operation_id="comfyui_image",
    request_body=ImagePrompt,
    security(("bearerAuth"=[])),
    responses((status=200,body=Job)),
    extensions(("x-access" = json!("self-service")))
)]
async fn image(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    AiJson(input): AiJson<ImagePrompt>,
) -> Api<Job> {
    state
        .ai_tasks
        .clone()
        .spawn(submit(state, claims.sub, "image2image", input))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 查询本人任务，具有 AI 管理权限时可查看其他用户任务。
#[utoipa::path(
    get, path="/ai/comfyui/job/{id}", tag="comfyui", operation_id="comfyui_job",
    params(("id" = Uuid, Path)),
    security(("bearerAuth"=[])),
    responses((status=200,body=Job)),
    extensions(("x-access" = json!("self-service")))
)]
async fn job(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> Api<Job> {
    let grants = UserPermissions::for_user(&state, claims.sub).await?;
    Ok(Json(
        pg::build(
            Query::select()
                .column(Asterisk)
                .from(ai_comfy_jobs::Entity)
                .and_where(Expr::col(JobColumn::Id).eq(id))
                .and_where(Expr::col(JobColumn::DeletedAt).is_null())
                .and_where(Expr::col(JobColumn::UserId).eq(claims.sub).or(Expr::value(
                    super::super::rbac::catalog::directory().can_view_ai_jobs(&grants),
                ))),
        )
        .one(&state.db.pool)
        .await?,
    ))
}
/// 队列视图中的任务摘要，供进度展示。
#[derive(sea_orm::FromQueryResult, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct QueueEntry {
    id: Uuid,
    user_id: Option<Uuid>,
    job_type: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}
/// 分页列出等待及执行中的任务，普通用户仅可见自己的任务。
#[utoipa::path(
    get, path="/ai/comfyui/queue", tag="comfyui", operation_id="comfyui_queue",
    params(Paging),
    security(("bearerAuth"=[])),
    responses((status=200,body=PageResponse<QueueEntry>)),
    extensions(("x-rbac" = json!({"group":"ai.comfyui","name":"查看 AI 绘图队列","userDefault":true})))
)]
async fn queue(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<QueueEntry>> {
    let admin = super::super::rbac::catalog::directory().can_view_ai_jobs(&grants);
    use ai_comfy_jobs::Column as C;
    let mut query = ai_comfy_jobs::Entity::active()
        .select_only()
        .columns([
            C::Id,
            C::UserId,
            C::JobType,
            C::Status,
            C::CreatedAt,
            C::UpdatedAt,
        ])
        .filter(C::Status.is_in(["queued", "running"]));
    if !admin {
        query = query.filter(C::UserId.eq(grants.subject));
    }
    pg::projection_page(
        &state,
        &paging,
        query.order_by_desc(C::CreatedAt).order_by_desc(C::Id),
    )
    .await
}
/// 中继上报的任务状态、结果或失败原因。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    #[serde(alias = "id")]
    job_id: Uuid,
    status: String,
    result_payload: Option<Value>,
    output_urls: Option<Vec<String>>,
    prompt_id: Option<String>,
    #[validate(range(min = 0.0, max = 100.0))]
    progress: Option<f64>,
    #[serde(alias = "error")]
    error_message: Option<String>,
}
/// 在事务内检查状态迁移，允许终态重复通知，防止已完成任务回退。
#[utoipa::path(
    post, path="/ai/comfyui/relay/job/update", tag="comfyui", operation_id="comfyui_update",
    request_body=Update,
    security(("relaySecret"=[])),
    responses((status=200,body=Job)),
    extensions(("x-access" = json!("relay")))
)]
async fn update(
    State(state): State<AppState>,
    _: Relay,
    AiJson(input): AiJson<Update>,
) -> Api<Job> {
    let status = if input.status == "error" {
        "failed"
    } else {
        &input.status
    };
    if !matches!(status, "queued" | "running" | "completed" | "failed") {
        return Err(bad("任务状态无效"));
    }
    let mut tx = state.db.pool.begin().await?;
    let old: Job = pg::build(
        Query::select()
            .column(Asterisk)
            .from(ai_comfy_jobs::Entity)
            .and_where(Expr::col(JobColumn::Id).eq(input.job_id))
            .and_where(Expr::col(JobColumn::DeletedAt).is_null())
            .lock_exclusive(),
    )
    .one(&mut *tx)
    .await?;
    if matches!(old.status.as_str(), "completed" | "failed") {
        if old.status == status {
            return Ok(Json(old));
        }
        return Err(AppError::Conflict("任务已结束".into()));
    }
    if old.status == "running" && status == "queued" {
        return Err(AppError::Conflict("运行中的任务不能重新排队".into()));
    }
    let mut data = input
        .result_payload
        .or(old.result_payload)
        .unwrap_or_else(|| json!({}));
    if !data.is_object() {
        return Err(bad("resultPayload 须为对象"));
    }
    if let Some(urls) = input.output_urls {
        data["outputUrls"] = json!(urls)
    }
    if let Some(id) = input.prompt_id {
        data["promptId"] = json!(id)
    }
    if let Some(progress) = input.progress {
        data["progress"] = json!(progress)
    }
    let job = pg::build(
        Query::update()
            .table(ai_comfy_jobs::Entity)
            .value(JobColumn::Status, Expr::value(status))
            .value(JobColumn::ResultPayload, Expr::value(data))
            .value(JobColumn::ErrorMessage, Expr::value(input.error_message))
            .and_where(Expr::col(JobColumn::Id).eq(input.job_id))
            .returning_all(),
    )
    .one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(job))
}
/// 中继报告的连接状态，供短期健康记录使用。
#[derive(Deserialize, Serialize, Validate, ToSchema)]
struct Heartbeat {
    connected: bool,
}
/// 对外展示的中继健康信息。
#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Health {
    connected: bool,
    last_seen_at: Option<DateTime<Utc>>,
}
/// 验证中继身份后更新带有效期的健康记录。
#[utoipa::path(
    post, path="/ai/comfyui/relay/health", tag="comfyui", operation_id="comfyui_heartbeat",
    request_body=Heartbeat,
    security(("relaySecret"=[])),
    responses((status=200,body=Health)),
    extensions(("x-access" = json!("relay")))
)]
async fn heartbeat(
    State(state): State<AppState>,
    _: Relay,
    AiJson(input): AiJson<Heartbeat>,
) -> Api<Health> {
    let health = Health {
        connected: input.connected,
        last_seen_at: Some(Utc::now()),
    };
    state
        .cache
        .set_ex(
            "ai:comfy:health",
            &serde_json::to_string(&health).map_err(|_| AppError::Internal)?,
            90,
        )
        .await?;
    Ok(Json(health))
}
/// 为已登录用户读取最近的中继健康状态。
#[utoipa::path(
    get, path="/ai/comfyui/health", tag="comfyui", operation_id="comfyui_health",
    security(("bearerAuth"=[])),
    responses((status=200,body=Health)),
    extensions(("x-rbac" = json!({"group":"ai.comfyui","name":"查看 AI 绘图服务状态","userDefault":true})))
)]
async fn health(State(state): State<AppState>, _grants: UserPermissions) -> Api<Health> {
    Ok(Json(
        state
            .cache
            .get("ai:comfy:health")
            .await?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Health {
                connected: false,
                last_seen_at: None,
            }),
    ))
}

/// 挂载 `/ai/comfyui` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(text))
        .routes(routes!(image))
        .routes(routes!(job))
        .routes(routes!(queue))
        .routes(routes!(update))
        .routes(routes!(heartbeat))
        .routes(routes!(health))
}
