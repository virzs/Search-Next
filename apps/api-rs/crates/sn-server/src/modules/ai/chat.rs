//! 将经过白名单校验的推理请求提交给 Bifrost，凭据归属与积分结算留在本站。
use super::{
    bifrost::{CatalogModel, number},
    models,
    prelude::*,
};
use axum::response::{IntoResponse, Response};
use rust_decimal::prelude::ToPrimitive;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use sn_db::entities::{user_ai_keys, users};
use std::time::Instant;

#[derive(Clone, Copy, Default, Deserialize, Serialize, ToSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CredentialMode {
    #[default]
    Platform,
    Byok,
}
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatInput {
    pub provider: String,
    pub model: String,
    pub messages: Vec<Value>,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub credential_mode: CredentialMode,
    pub preset_id: Option<Uuid>,
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
}
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlaygroundInput {
    provider: String,
    model: String,
    messages: Vec<Value>,
    #[serde(default)]
    stream: bool,
    preset_id: Option<Uuid>,
    temperature: Option<f64>,
    max_tokens: Option<u32>,
    direct_api_key: Option<String>,
}
/// 费用和令牌数可能位于不同 SSE 事件。显式的零美元费用也是有效报价。
#[derive(Default)]
pub(super) struct Meter {
    cost: Option<Decimal>,
    billed: bool,
    has_usage: bool,
    prompt: u64,
    completion: u64,
    total: u64,
}
impl Meter {
    pub(super) fn observe(&mut self, v: &Value) -> Result<(), AppError> {
        for pointer in [
            "/billed_usage/cost/total_cost",
            "/usage/billed_usage/cost/total_cost",
            "/extra_fields/billed_usage/cost/total_cost",
            "/cost/total_cost",
            "/cost",
            "/extra_fields/cost",
            "/usage/cost/total_cost",
            "/usage/cost",
        ] {
            if let Some(raw) = v
                .pointer(pointer)
                .filter(|v| !v.is_null() && !v.is_object())
            {
                let amount = number(raw)
                    .filter(|c| !c.is_sign_negative())
                    .ok_or(AppError::BadGateway)?;
                let billed = pointer.contains("/billed_usage/");
                if billed || !self.billed {
                    self.cost = Some(amount);
                    self.billed = billed;
                }
                break;
            }
        }
        if let Some(u) = v
            .get("usage")
            .or_else(|| v.get("billed_usage"))
            .filter(|u| u.is_object())
        {
            self.has_usage = true;
            self.prompt = u["prompt_tokens"].as_u64().unwrap_or(self.prompt);
            self.completion = u["completion_tokens"].as_u64().unwrap_or(self.completion);
            self.total = u["total_tokens"].as_u64().unwrap_or(self.total);
        }
        Ok(())
    }
    fn points(
        &self,
        model: &CatalogModel,
        rate: Decimal,
        multiplier: Decimal,
    ) -> Result<i32, AppError> {
        if multiplier.is_zero() {
            return Ok(0);
        }
        if self.cost.is_none() && !self.has_usage {
            return Err(AppError::BadGateway);
        }
        let priced = |n: u64, price: Option<Decimal>| {
            if n == 0 {
                Ok(Decimal::ZERO)
            } else {
                price
                    .filter(|x| !x.is_sign_negative())
                    .and_then(|x| x.checked_mul(Decimal::from(n)))
                    .ok_or(AppError::BadGateway)
            }
        };
        let cost = match self.cost {
            Some(c) => c,
            None => {
                if self.total > 0 && self.prompt == 0 && self.completion == 0 {
                    return Err(AppError::BadGateway);
                }
                priced(self.prompt, model.input_cost_per_token)?
                    .checked_add(priced(self.completion, model.output_cost_per_token)?)
                    .ok_or(AppError::BadGateway)?
            }
        };
        if cost.is_zero() && self.total == 0 && self.prompt == 0 && self.completion == 0 {
            return Ok(0);
        }
        cost.checked_mul(rate)
            .and_then(|v| v.checked_mul(multiplier))
            .and_then(|v| v.ceil().to_i32())
            .map(|v| v.max(1))
            .ok_or(AppError::BadGateway)
    }
}
pub(super) struct Call {
    pub user: Uuid,
    pub model: CatalogModel,
    pub multiplier: Decimal,
    pub bill: bool,
    pub search: Option<Uuid>,
    pub started: Instant,
}
/// 在余额行锁内应用已确认的费用。所有凭据模式共用同一个扣费判定。
async fn debit(
    tx: &mut crate::modules::Tx<'_>,
    c: &Call,
    m: &Meter,
    rate: Decimal,
) -> Result<(), AppError> {
    if c.bill {
        let points = m.points(&c.model, rate, c.multiplier)?;
        if points > 0
            && matches!(
                super::balances::charge_integral_atomic(
                    tx,
                    c.user,
                    points,
                    &format!("AI 对话 {}/{}", c.model.provider, c.model.model)
                )
                .await?,
                super::balances::Charge::Insufficient(_)
            )
        {
            return Err(AppError::PaymentRequired);
        }
    }
    Ok(())
}
/// 部分厂商会在失败响应中明确报告 billed_usage。错误文案不回显上游的敏感细节。
pub(super) async fn billed_failure(s: &AppState, c: &Call, value: &Value) -> Result<(), AppError> {
    if !c.bill || c.multiplier.is_zero() {
        return Ok(());
    }
    let Some(usage) = value
        .get("billed_usage")
        .or_else(|| value.pointer("/extra_fields/billed_usage"))
        .or_else(|| value.pointer("/error/billed_usage"))
        .filter(|v| v.is_object())
    else {
        return Ok(());
    };
    let mut meter = Meter::default();
    meter.observe(&json!({"billed_usage":usage,"usage":usage}))?;
    let mut tx = s.db.pool.begin().await?;
    debit(&mut tx, c, &meter, s.config.ai_points_per_usd).await?;
    tx.commit().await?;
    Ok(())
}
/// 搜索结果与积分流水共用事务。即使客户端放弃 SSE，也由后台消费者完成此事务。
pub(super) async fn settle(
    s: &AppState,
    c: &Call,
    m: &Meter,
    answer: Option<&str>,
) -> Result<(), AppError> {
    let mut tx = s.db.pool.begin().await?;
    debit(&mut tx, c, m, s.config.ai_points_per_usd).await?;
    if let Some(id) = c.search {
        let answer = answer
            .filter(|x| !x.is_empty())
            .ok_or(AppError::BadGateway)?;
        use sea_orm::sea_query::{Expr, Query};
        use sn_db::entities::ai_search_records::{Column as C, Entity};
        crate::modules::query::build(
            Query::update()
                .table(Entity)
                .value(C::Status, Expr::value("completed"))
                .value(C::Answer, Expr::value(answer.to_owned()))
                .value(
                    C::LatencyMs,
                    Expr::value(c.started.elapsed().as_millis().min(i32::MAX as u128) as i32),
                )
                .and_where(Expr::col(C::Id).eq(id))
                .and_where(Expr::col(C::UserId).eq(c.user))
                .and_where(Expr::col(C::Status).eq("running")),
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
pub(super) async fn run(
    s: AppState,
    user: Uuid,
    i: ChatInput,
    search: Option<Uuid>,
    admin: bool,
    temporary: Option<String>,
) -> Result<Response, AppError> {
    let selected = models::catalogue(&s, None, !admin, Some((&i.provider, &i.model)))
        .await?
        .into_iter()
        .find(|v| v.remote.provider == i.provider && v.remote.model == i.model)
        .ok_or(AppError::Forbidden)?;
    run_selected(s, user, i, search, admin, temporary, selected).await
}
/// AI 搜索和普通对话共享同一份经白名单确认的模型、价格快照与结算流程。
pub(super) async fn run_selected(
    s: AppState,
    user: Uuid,
    mut i: ChatInput,
    search: Option<Uuid>,
    admin: bool,
    temporary: Option<String>,
    selected: models::ModelView,
) -> Result<Response, AppError> {
    if i.messages.is_empty()
        || i.messages.len() > 512
        || i.messages
            .iter()
            .any(|m| !m.is_object() || !m["role"].is_string())
    {
        return Err(bad("对话消息格式无效"));
    }
    if i.temperature.is_some_and(|x| !(0.0..=2.0).contains(&x)) || i.max_tokens == Some(0) {
        return Err(bad("生成参数无效"));
    }
    let bill = !admin && i.credential_mode == CredentialMode::Platform;
    if bill && !selected.free {
        let balance = users::Entity::find_by_id(user)
            .select_only()
            .column(users::Column::Integral)
            .into_tuple::<i32>()
            .one(s.db.orm())
            .await
            .map_err(super::db)?
            .ok_or(AppError::Unauthorized)?;
        if balance <= 0 {
            return Err(AppError::PaymentRequired);
        }
    }
    let mut key = temporary;
    let mut used = None;
    if !admin && i.credential_mode == CredentialMode::Byok {
        if !selected.allow_byok {
            return Err(AppError::Forbidden);
        }
        let stored = user_ai_keys::Entity::find()
            .filter(user_ai_keys::Column::UserId.eq(user))
            .filter(user_ai_keys::Column::Provider.eq(&i.provider))
            .filter(user_ai_keys::Column::Enabled.eq(true))
            .one(s.db.orm())
            .await
            .map_err(super::db)?
            .ok_or_else(|| bad("请先绑定并启用该服务商的个人密钥"))?;
        key = Some(s.ai_user_cipher.decrypt(&stored.api_key_encrypted)?);
        used = Some((stored.id, stored.api_key_encrypted));
    }
    if let Some(id) = i.preset_id {
        let preset = records::detail::<Preset>(&s, id).await?.0;
        if !preset.enabled {
            return Err(bad("预设已停用"));
        }
        let keep = preset.max_context.max(1) as usize;
        let start = i.messages.len().saturating_sub(keep);
        i.messages.drain(..start);
        i.messages
            .insert(0, json!({"role":"system","content":preset.system_prompt}));
        i.temperature = i.temperature.or(Some(preset.temperature));
        i.max_tokens = i.max_tokens.or(Some(preset.max_tokens as u32));
    }
    let mut body = json!({"model":format!("{}/{}",i.provider,i.model),"messages":i.messages,"stream":i.stream});
    if let Some(t) = i.temperature {
        body["temperature"] = json!(t)
    }
    if let Some(n) = i.max_tokens {
        body["max_tokens"] = json!(n)
    }
    if i.stream {
        body["stream_options"] = json!({"include_usage":true});
    }
    let call = Call {
        user,
        model: selected.remote,
        multiplier: selected.cost_multiplier,
        bill,
        search,
        started: Instant::now(),
    };
    let res = s
        .bifrost
        .inference(&body, &i.provider, key.as_deref())
        .await?;
    if !res.status().is_success() {
        let status = res.status().as_u16();
        if let Ok(value) = super::read_json(res, 1024 * 1024).await {
            billed_failure(&s, &call, &value).await?;
        }
        return Err(match status {
            400 | 401 | 403 | 422 => bad("模型请求被拒，请检查凭据和模型参数"),
            429 => AppError::TooManyRequests,
            _ => super::bifrost::unavailable(),
        });
    }
    if let Some((id, ciphertext)) = used {
        let orm = s.db.orm().clone();
        s.ai_tasks.spawn(async move {
            use user_ai_keys::Column as K;
            if user_ai_keys::Entity::update_many()
                .col_expr(
                    K::LastUsedAt,
                    sea_orm::sea_query::Expr::current_timestamp().into(),
                )
                .filter(K::Id.eq(id))
                .filter(K::UserId.eq(user))
                .filter(K::ApiKeyEncrypted.eq(ciphertext))
                .exec(&orm)
                .await
                .is_err()
            {
                tracing::warn!("更新个人密钥使用时间失败")
            }
        });
    }
    if i.stream {
        if !res
            .headers()
            .get("content-type")
            .and_then(|s| s.to_str().ok())
            .is_some_and(|s| s.starts_with("text/event-stream"))
        {
            return Err(AppError::BadGateway);
        }
        return Ok(super::stream::forward(s, call, res));
    }
    let value = super::read_json(res, 16 * 1024 * 1024).await?;
    if value.get("error").is_some_and(|v| !v.is_null()) {
        billed_failure(&s, &call, &value).await?;
        return Err(AppError::BadGateway);
    }
    let mut meter = Meter::default();
    meter.observe(&value)?;
    settle(
        &s,
        &call,
        &meter,
        value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str),
    )
    .await?;
    Ok(Json(public_completion(value)).into_response())
}
/// Bifrost 可配置额外返回原始 HTTP 请求与响应，用户端只接收 OpenAI 对话字段。
pub(super) fn public_completion(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.retain(|k, _| {
            matches!(
                k.as_str(),
                "id" | "object"
                    | "created"
                    | "model"
                    | "choices"
                    | "usage"
                    | "system_fingerprint"
                    | "service_tier"
                    | "billed_usage"
                    | "cost"
            )
        });
    }
    value
}
/// 使用已开放模型对话。
#[utoipa::path(
    post,
    path="/ai/chat/completions",
    tag="ai.user",
    operation_id="ai_user_chat",
    request_body=ChatInput,
    security(("bearerAuth"=[])),
    responses((status=200,content((Value="application/json"),(String="text/event-stream")))),
    extensions(("x-rbac" = json!({"group":"ai.user","name":"使用已开放模型对话","userDefault":true})))
)]
async fn chat(
    State(s): State<AppState>,
    g: UserPermissions,
    AiJson(i): AiJson<ChatInput>,
) -> Result<Response, AppError> {
    s.ai_tasks
        .clone()
        .spawn(run(s, g.subject, i, None, false, None))
        .await
        .map_err(|_| AppError::Internal)?
}
/// 模型测试使用平台池但不扣普通用户额度，因此还需满足项目的后台登录条件。
async fn allow_playground(s: &AppState, g: &UserPermissions) -> Result<(), AppError> {
    if g.is_super_admin {
        return Ok(());
    }
    let user_type = users::Entity::find_by_id(g.subject)
        .select_only()
        .column(users::Column::UserType)
        .into_tuple::<i16>()
        .one(s.db.orm())
        .await
        .map_err(super::db)?
        .ok_or(AppError::Unauthorized)?;
    if user_type == 0
        || crate::modules::system::project::current(s)
            .await?
            .admin_access
            .allows(user_type, g)
    {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}
/// 查询模型测试可用模型。
#[utoipa::path(
    get,
    path="/ai/playground/models",
    tag="ai.playground",
    operation_id="ai_playground_models",
    security(("bearerAuth"=[])),
    responses((status=200,body=Vec<CatalogModel>)),
    extensions(("x-rbac" = json!({"group":"ai.playground","name":"查询模型测试可用模型","legacy":"ai.manage"})))
)]
async fn playground_models(
    State(s): State<AppState>,
    g: UserPermissions,
) -> Api<Vec<CatalogModel>> {
    allow_playground(&s, &g).await?;
    Ok(Json(s.bifrost.models(None).await?))
}
/// 发起模型测试对话。
#[utoipa::path(
    post,
    path="/ai/playground",
    tag="ai.playground",
    operation_id="ai_playground_chat",
    request_body=PlaygroundInput,
    security(("bearerAuth"=[])),
    responses((status=200,content((Value="application/json"),(String="text/event-stream")))),
    extensions(("x-rbac" = json!({"group":"ai.playground","name":"发起模型测试对话","legacy":"ai.manage"})))
)]
async fn playground(
    State(s): State<AppState>,
    g: UserPermissions,
    AiJson(i): AiJson<PlaygroundInput>,
) -> Result<Response, AppError> {
    allow_playground(&s, &g).await?;
    let input = ChatInput {
        provider: i.provider,
        model: i.model,
        messages: i.messages,
        stream: i.stream,
        preset_id: i.preset_id,
        temperature: i.temperature,
        max_tokens: i.max_tokens,
        credential_mode: CredentialMode::Platform,
    };
    s.ai_tasks
        .clone()
        .spawn(run(s, g.subject, input, None, true, i.direct_api_key))
        .await
        .map_err(|_| AppError::Internal)?
}
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(chat))
        .routes(routes!(playground_models))
        .routes(routes!(playground))
}
