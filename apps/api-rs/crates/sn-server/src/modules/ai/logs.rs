//! 实时查询 Bifrost 日志。仅投影计量和诊断字段，避免原始请求头或密钥快照进入管理端。
use super::prelude::*;
use reqwest::Method;
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query)]
struct LogFilter {
    provider: Option<String>,
    model: Option<String>,
    status: Option<String>,
    search: Option<String>,
    start_time: Option<DateTime<Utc>>,
    end_time: Option<DateTime<Utc>>,
}
impl LogFilter {
    fn query(self) -> Vec<(String, String)> {
        [
            ("providers", self.provider),
            ("models", self.model),
            ("status", self.status),
            ("content_search", self.search),
            ("start_time", self.start_time.map(|x| x.to_rfc3339())),
            ("end_time", self.end_time.map(|x| x.to_rfc3339())),
        ]
        .into_iter()
        .filter_map(|(k, v)| Some((k.to_owned(), v?)))
        .collect()
    }
}
/// 日志详情只公开诊断信息，敏感的认证错误使用统一摘要。
fn diagnosis(v: &Value) -> Option<String> {
    let text = v.as_str()?;
    let lower = text.to_lowercase();
    if [
        "authorization",
        "bearer ",
        "api-key",
        "api_key",
        "api key",
        "sk-",
        "password",
        "secret",
        "access_token",
    ]
    .iter()
    .any(|key| lower.contains(key))
    {
        return Some("上游凭据或认证配置错误".into());
    }
    Some(text.chars().take(2048).collect())
}
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct LogRow {
    id: String,
    timestamp: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    status: Option<String>,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
    cost: Option<Decimal>,
    latency_ms: Option<f64>,
    error: Option<String>,
}
fn row(v: &Value) -> Result<LogRow, AppError> {
    let usage = v
        .get("token_usage")
        .or_else(|| v.get("usage"))
        .unwrap_or(&Value::Null);
    let field = |key: &str| v[key].as_str().map(str::to_owned);
    Ok(LogRow {
        id: field("id").ok_or(AppError::BadGateway)?,
        timestamp: field("timestamp").or_else(|| field("created_at")),
        provider: field("provider"),
        model: field("model"),
        status: field("status"),
        prompt_tokens: usage["prompt_tokens"].as_u64(),
        completion_tokens: usage["completion_tokens"].as_u64(),
        total_tokens: usage["total_tokens"].as_u64(),
        cost: super::bifrost::number(&v["cost"]),
        latency_ms: v["latency"].as_f64(),
        error: v
            .pointer("/error_details/error/message")
            .or_else(|| v.pointer("/error/message"))
            .and_then(diagnosis),
    })
}
/// 查询调用日志列表。
#[utoipa::path(
    get,
    path="/ai/request-logs",
    tag="ai.logs",
    operation_id="ai_logs_list",
    params(Paging,LogFilter),
    security(("bearerAuth"=[])),
    responses((status=200,body=PageResponse<LogRow>)),
    extensions(("x-rbac" = json!({"group":"ai.logs","name":"查询调用日志列表","legacy":"ai.manage"})))
)]
async fn list(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiQuery(p): ApiQuery<Paging>,
    ApiQuery(f): ApiQuery<LogFilter>,
) -> Api<PageResponse<LogRow>> {
    let mut query = f.query();
    query.extend([
        ("limit".into(), p.limit().to_string()),
        ("offset".into(), p.offset().to_string()),
    ]);
    let value = s
        .bifrost
        .management(Method::GET, &["api", "logs"], &query, None)
        .await?;
    let data = super::bifrost::json_array(value.get("logs"))?;
    let total = value
        .pointer("/pagination/total_count")
        .or_else(|| value.pointer("/pagination/total"))
        .or_else(|| value.get("total"))
        .and_then(Value::as_i64)
        .unwrap_or(data.len() as i64);
    Ok(p.result(data.iter().map(row).collect::<Result<Vec<_>, _>>()?, total))
}
/// 查询调用汇总。
#[utoipa::path(
    get,
    path="/ai/request-logs/dashboard",
    tag="ai.logs",
    operation_id="ai_logs_dashboard",
    params(LogFilter),
    security(("bearerAuth"=[])),
    responses((status=200,body=Value)),
    extensions(("x-rbac" = json!({"group":"ai.logs","name":"查询调用汇总","legacy":"ai.manage"})))
)]
async fn dashboard(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiQuery(f): ApiQuery<LogFilter>,
) -> Api<Value> {
    let value = s
        .bifrost
        .management(Method::GET, &["api", "logs", "dashboard"], &f.query(), None)
        .await?;
    Ok(Json(
        value
            .pointer("/overview/stats")
            .unwrap_or(&value["overview"])
            .clone(),
    ))
}
/// 查看调用追踪。
#[utoipa::path(
    get,
    path="/ai/request-logs/{id}/trace",
    tag="ai.logs",
    operation_id="ai_logs_trace",
    params(("id"=String,Path)),
    security(("bearerAuth"=[])),
    responses((status=200,body=Value)),
    extensions(("x-rbac" = json!({"group":"ai.logs","name":"查看调用追踪","legacy":"ai.manage"})))
)]
async fn trace(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiPath(id): ApiPath<String>,
) -> Api<Value> {
    super::bifrost::identifier(&id)?;
    let v = s.bifrost.get(&["api", "logs", &id, "trace"]).await?;
    Ok(Json(trace_fields(&v)))
}
/// Trace 可以含嵌套调用；保留树形关系和错误信息，舍弃请求体、响应体及自由元数据。
fn trace_fields(v: &Value) -> Value {
    match v {
        Value::Array(list) => Value::Array(list.iter().map(trace_fields).collect()),
        Value::Object(obj) => Value::Object(
            obj.iter()
                .filter_map(|(k, x)| {
                    let child = match k.as_str() {
                        "message" | "fail_reason" => Value::String(diagnosis(x)?),
                        "trace" | "nodes" | "edges" | "attempts" | "children" | "root"
                        | "steps" | "spans" | "events" | "error" | "error_details" | "request"
                        | "retries" | "fallbacks" | "usage" | "token_usage" => trace_fields(x),
                        "id" | "request_id" | "log_id" | "root_id" | "parent_request_id"
                        | "parent_id" | "chain_length" | "final_status" | "truncated_chain"
                        | "attempt" | "triggered_rotation" | "latency_ms" | "fallback_index"
                        | "number_of_retries" | "status_code" | "trace_id" | "provider"
                        | "model" | "status" | "timestamp" | "latency" | "cost" | "type"
                        | "kind" | "code" | "prompt_tokens" | "completion_tokens"
                        | "total_tokens"
                            if !x.is_array() && !x.is_object() =>
                        {
                            x.clone()
                        }
                        _ => return None,
                    };
                    Some((k.clone(), child))
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(dashboard))
        .routes(routes!(trace))
}
