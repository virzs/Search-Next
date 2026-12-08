//! Bifrost 管理服务商与密钥池，本站数据库只保存开放策略。管理响应使用白名单字段。
use super::{
    bifrost::{identifier, json_array, validated_key},
    prelude::*,
};
use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::Method;
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter, Set};
use sn_db::entities::{
    ai_model_policies, ai_provider_policies as policy, system_settings, user_ai_keys,
};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

mod presets;
use presets::{PRESETS, ProviderPreset};

#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderInput {
    provider: Option<String>,
    base_provider_type: Option<String>,
    base_url: Option<String>,
    display_name: Option<String>,
    enabled: Option<bool>,
    allow_byok: Option<bool>,
    sort_order: Option<i32>,
    description: Option<String>,
}
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolKeyInput {
    name: Option<String>,
    value: Option<String>,
    models: Option<Vec<String>>,
    weight: Option<f64>,
    enabled: Option<bool>,
}
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Status {
    current_version: Option<String>,
    latest_version: Option<String>,
    release_url: Option<String>,
    has_update: bool,
    version_checked_at: Option<String>,
    connected: bool,
    latency_ms: u64,
    base_url: String,
    allow_direct_keys: bool,
    message: String,
}

/// 只公开密钥预览和选路参数。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct KeyView {
    id: String,
    name: String,
    models: Vec<String>,
    weight: f64,
    enabled: bool,
    key_preview: String,
}
/// 配置中的自由请求头、代理凭据和证书不属于可展示的服务商资料。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ProviderView {
    provider: String,
    display_name: Option<String>,
    base_provider_type: String,
    base_url: Option<String>,
    custom_provider_config: Option<CustomConfig>,
    enabled: bool,
    allow_byok: bool,
    sort_order: i32,
    description: String,
    key_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    keys: Option<Vec<KeyView>>,
}
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct CustomConfig {
    base_provider_type: String,
    is_key_less: bool,
}
fn view(remote: &Value, local: Option<&policy::Model>) -> Result<ProviderView, AppError> {
    let name = remote["name"].as_str().ok_or(AppError::BadGateway)?;
    let custom = remote
        .pointer("/custom_provider_config/base_provider_type")
        .and_then(Value::as_str);
    let base_url = remote
        .pointer("/network_config/base_url")
        .and_then(Value::as_str)
        .filter(|url| super::endpoint(url).is_ok())
        .map(str::to_owned);
    Ok(ProviderView {
        provider: name.into(),
        display_name: local.and_then(|p| p.display_name.clone()),
        base_provider_type: custom.unwrap_or(name).into(),
        base_url,
        custom_provider_config: custom.map(|base| CustomConfig {
            base_provider_type: base.into(),
            is_key_less: remote
                .pointer("/custom_provider_config/is_key_less")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        enabled: local.is_some_and(|p| p.enabled),
        allow_byok: local.is_some_and(|p| p.allow_byok),
        sort_order: local.map_or(0, |p| p.sort_order),
        description: local.map(|p| p.description.clone()).unwrap_or_default(),
        key_count: 0,
        keys: None,
    })
}
fn safe_key(v: &Value) -> Result<KeyView, AppError> {
    let secret = v["value"]
        .as_str()
        .or_else(|| v.pointer("/value/value").and_then(Value::as_str))
        .unwrap_or("");
    Ok(KeyView {
        id: v["id"].as_str().ok_or(AppError::BadGateway)?.into(),
        name: v["name"].as_str().unwrap_or("").into(),
        models: v["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        weight: v["weight"].as_f64().unwrap_or(1.0),
        enabled: v["enabled"].as_bool().unwrap_or(true),
        key_preview: crate::crypto::preview(secret),
    })
}
async fn keys(s: &AppState, p: &str) -> Result<Vec<KeyView>, AppError> {
    let v = s.bifrost.get(&["api", "providers", p, "keys"]).await?;
    json_array(v.get("keys"))?.iter().map(safe_key).collect()
}
async fn one(s: &AppState, p: &str) -> Api<ProviderView> {
    identifier(p)?;
    let path = ["api", "providers", p];
    let (remote, keys) = tokio::try_join!(s.bifrost.get(&path), keys(s, p))?;
    let local = policy::Entity::find_by_id(p)
        .one(s.db.orm())
        .await
        .map_err(super::db)?;
    let mut row = view(&remote, local.as_ref())?;
    row.key_count = keys.len();
    row.keys = Some(keys);
    Ok(Json(row))
}
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
struct StatusQuery {
    refresh: Option<bool>,
}
/// 查看网关状态。
#[utoipa::path(
    get,
    path="/ai/status",
    tag="ai.providers",
    operation_id="ai_status", params(StatusQuery),
    security(("bearerAuth"=[])),
    responses((status=200,body=Status)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"查看网关状态","legacy":"ai.manage"})))
)]
async fn status(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiQuery(q): ApiQuery<StatusQuery>,
) -> Json<Status> {
    let probe = async {
        let start = Instant::now();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            s.bifrost.direct_enabled(),
        )
        .await
        .unwrap_or_else(|_| Err(super::bifrost::unavailable()));
        (result, start.elapsed().as_millis() as u64)
    };
    let ((result, latency_ms), version, release) = tokio::join!(
        probe,
        s.bifrost.version(),
        super::bifrost::latest_release(&s, q.refresh.unwrap_or(false))
    );
    let current_version = version.ok().flatten();
    Json(Status {
        has_update: current_version
            .as_deref()
            .zip(release.as_ref())
            .is_some_and(|(v, r)| super::bifrost::is_newer_version(v, &r.version)),
        current_version,
        latest_version: release.as_ref().map(|r| r.version.clone()),
        release_url: release.as_ref().map(|r| r.url.clone()),
        version_checked_at: release.map(|r| r.checked_at),
        connected: result.is_ok(),
        latency_ms,
        base_url: s.bifrost.base_url().into(),
        message: if result.is_ok() {
            "已连接".into()
        } else {
            "Bifrost 无法连接，请检查地址和管理凭据".into()
        },
        allow_direct_keys: result.unwrap_or(false),
    })
}
const SEEDED: &str = "ai_providers_default_seeded";
const SEED_PENDING: &str = "ai_providers_default_seed_pending";

fn recommended_presets() -> impl Iterator<Item = &'static ProviderPreset> {
    PRESETS.iter().filter(|preset| preset.recommended)
}

fn preset_config(preset: &ProviderPreset, enabled: bool, allow_byok: bool) -> ProviderInput {
    ProviderInput {
        provider: Some(preset.provider.into()),
        base_provider_type: Some(preset.base_provider_type.into()),
        base_url: preset.base_url.map(str::to_owned),
        display_name: Some(preset.display_name.into()),
        enabled: Some(enabled),
        allow_byok: Some(allow_byok),
        sort_order: Some(preset.sort_order),
        description: Some(preset.description.into()),
    }
}

async fn has_setting(db: &impl ConnectionTrait, key: &str) -> Result<bool, AppError> {
    system_settings::Entity::find()
        .filter(system_settings::Column::Key.eq(key))
        .filter(system_settings::Column::DeletedAt.is_null())
        .one(db)
        .await
        .map(|row| row.is_some())
        .map_err(super::db)
}

async fn set_seed_flag(tx: &DatabaseTransaction, key: &str) -> Result<(), AppError> {
    use system_settings::Column as C;
    system_settings::Entity::insert(system_settings::ActiveModel {
        id: Set(new_id()),
        key: Set(key.into()),
        value: Set(json!({"version": 1})),
        deleted_at: Set(None),
        ..Default::default()
    })
    .on_conflict(
        OnConflict::column(C::Key)
            .update_columns([C::Value, C::DeletedAt])
            .to_owned(),
    )
    .exec_without_returning(tx)
    .await
    .map_err(super::db)?;
    Ok(())
}

/// 首次确认网关为空后保存待办状态。中途断线时可以补齐缺项，已有部署只记录完成标记。
async fn ensure_default_providers_seeded(s: &AppState) -> Result<Value, AppError> {
    let path = ["api", "providers"];
    if has_setting(s.db.orm(), SEEDED).await? {
        return s.bifrost.get(&path).await;
    }
    loop {
        let tx = s.db.begin_orm_tx().await.map_err(super::db)?;
        tx.execute_unprepared("SELECT pg_advisory_xact_lock(5152011)")
            .await
            .map_err(super::db)?;
        if has_setting(&tx, SEEDED).await? {
            tx.commit().await.map_err(super::db)?;
            return s.bifrost.get(&path).await;
        }
        let mut remote = s.bifrost.get(&path).await?;
        let names = provider_names(&remote)?;
        if has_setting(&tx, SEED_PENDING).await? {
            for preset in recommended_presets().filter(|preset| !names.contains(preset.provider)) {
                let config = preset_config(preset, false, false);
                match write_config(s, preset.provider, &config, true).await {
                    Ok(()) | Err(AppError::Conflict(_)) => {}
                    Err(error) => return Err(error),
                }
            }
            remote = s.bifrost.get(&path).await?;
            let configured = provider_names(&remote)?;
            if !recommended_presets().all(|preset| configured.contains(preset.provider)) {
                return Err(AppError::BadGateway);
            }
            system_settings::Entity::delete_many()
                .filter(system_settings::Column::Key.eq(SEED_PENDING))
                .exec(&tx)
                .await
                .map_err(super::db)?;
        } else if names.is_empty() {
            // 先提交默认关闭的本地策略，再向网关写入，进程重启也能继续。
            for preset in recommended_presets() {
                write_policy(&tx, preset.provider, &preset_config(preset, false, false)).await?;
            }
            set_seed_flag(&tx, SEED_PENDING).await?;
            tx.commit().await.map_err(super::db)?;
            continue;
        }
        set_seed_flag(&tx, SEEDED).await?;
        tx.commit().await.map_err(super::db)?;
        return Ok(remote);
    }
}

/// 查询服务商列表。
#[utoipa::path(
    get,
    path="/ai/providers",
    tag="ai.providers",
    operation_id="ai_providers_list",
    params(Paging,Filters),
    security(("bearerAuth"=[])),
    responses((status=200,body=PageResponse<ProviderView>)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"查询服务商列表","legacy":"ai.manage"})))
)]
async fn list(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiQuery(paging): ApiQuery<Paging>,
    ApiQuery(filters): ApiQuery<Filters>,
) -> Api<PageResponse<ProviderView>> {
    let value = ensure_default_providers_seeded(&s).await?;
    let local: HashMap<_, _> = policy::Entity::find()
        .all(s.db.orm())
        .await
        .map_err(super::db)?
        .into_iter()
        .map(|x| (x.provider.clone(), x))
        .collect();
    let mut data = Vec::new();
    for remote in json_array(value.get("providers"))? {
        let name = remote["name"].as_str().ok_or(AppError::BadGateway)?;
        let row = view(remote, local.get(name))?;
        if filters.enabled.is_none_or(|x| row.enabled == x)
            && filters.search.as_ref().is_none_or(|q| {
                format!(
                    "{} {}",
                    row.provider,
                    row.display_name.as_deref().unwrap_or("")
                )
                .to_lowercase()
                .contains(&q.to_lowercase())
            })
        {
            data.push(row)
        }
    }
    data.sort_by(|a, b| (a.sort_order, &a.provider).cmp(&(b.sort_order, &b.provider)));
    let total = data.len() as i64;
    let page = data
        .into_iter()
        .skip(paging.offset() as usize)
        .take(paging.limit() as usize);
    // 只读取当前页的数量。单独查看密钥池需要详情接口权限。
    let rows = stream::iter(page)
        .map(|mut row| {
            let s = &s;
            async move {
                row.key_count = keys(s, &row.provider).await?.len();
                Ok::<_, AppError>(row)
            }
        })
        .buffered(6)
        .try_collect()
        .await?;
    Ok(paging.result(rows, total))
}
#[derive(Serialize, ToSchema)]
struct ProviderPresetView {
    #[serde(flatten)]
    preset: &'static ProviderPreset,
    exists: bool,
}

#[derive(Serialize, ToSchema)]
struct ProviderPresetList {
    items: Vec<ProviderPresetView>,
}

#[derive(Default, Deserialize, ToSchema, Validate)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct BatchPresetInput {
    providers: Vec<String>,
    enabled: bool,
    allow_byok: bool,
}

#[derive(Default, Serialize, ToSchema)]
struct BatchPresetResult {
    created: Vec<String>,
    skipped: Vec<String>,
    total: usize,
}

fn provider_names(value: &Value) -> Result<HashSet<&str>, AppError> {
    json_array(value.get("providers"))?
        .iter()
        .map(|row| row["name"].as_str().ok_or(AppError::BadGateway))
        .collect()
}

#[utoipa::path(
    get, path="/ai/providers/presets", tag="ai.providers", operation_id="ai_providers_presets",
    security(("bearerAuth"=[])), responses((status=200,body=ProviderPresetList)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"查看常见服务商模板","legacy":"ai.manage"})))
)]
async fn list_presets(State(s): State<AppState>, _: UserPermissions) -> Api<ProviderPresetList> {
    let remote = s.bifrost.get(&["api", "providers"]).await?;
    let existing = provider_names(&remote)?;
    let items = PRESETS
        .iter()
        .map(|preset| ProviderPresetView {
            preset,
            exists: existing.contains(preset.provider),
        })
        .collect();
    Ok(Json(ProviderPresetList { items }))
}

#[utoipa::path(
    post, path="/ai/providers/presets/batch", tag="ai.providers", operation_id="ai_providers_presets_batch",
    request_body=BatchPresetInput, security(("bearerAuth"=[])), responses((status=200,body=BatchPresetResult)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"批量创建常见服务商","legacy":"ai.manage"})))
)]
async fn batch_presets(
    State(s): State<AppState>,
    _: UserPermissions,
    AiJson(input): AiJson<BatchPresetInput>,
) -> Api<BatchPresetResult> {
    let selected: Vec<_> = if input.providers.is_empty() {
        recommended_presets().collect()
    } else {
        let mut seen = HashSet::new();
        input
            .providers
            .iter()
            .filter(|p| seen.insert(p.as_str()))
            .map(|p| {
                PRESETS
                    .iter()
                    .find(|item| item.provider == p)
                    .ok_or_else(|| bad("未知的服务商模板"))
            })
            .collect::<Result<_, _>>()?
    };
    let remote = s.bifrost.get(&["api", "providers"]).await?;
    let existing = provider_names(&remote)?;
    let mut result = BatchPresetResult {
        total: selected.len(),
        ..Default::default()
    };
    for preset in selected {
        let p = preset.provider;
        if existing.contains(p) {
            result.skipped.push(p.into());
            continue;
        }
        let config = preset_config(preset, input.enabled, input.allow_byok);
        // 每项单独提交。先写未提交的策略，网关创建失败或冲突时随事务回滚。
        let tx = s.db.begin_orm_tx().await.map_err(super::db)?;
        write_policy(&tx, p, &config).await?;
        match write_config(&s, p, &config, true).await {
            Ok(()) => {
                tx.commit().await.map_err(super::db)?;
                result.created.push(p.into());
            }
            Err(AppError::Conflict(_)) => result.skipped.push(p.into()),
            Err(error) => return Err(error),
        }
    }
    Ok(Json(result))
}

/// 查看服务商及密钥池。
#[utoipa::path(
    get,
    path="/ai/providers/{provider}",
    tag="ai.providers",
    operation_id="ai_providers_detail",
    params(("provider"=String,Path)),
    security(("bearerAuth"=[])),
    responses((status=200,body=ProviderView)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"查看服务商及密钥池","legacy":"ai.manage"})))
)]
async fn detail(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiPath(p): ApiPath<String>,
) -> Api<ProviderView> {
    one(&s, &p).await
}
async fn write_config(
    s: &AppState,
    p: &str,
    input: &ProviderInput,
    create: bool,
) -> Result<(), AppError> {
    identifier(p)?;
    if create && p == "presets" {
        return Err(bad("presets 是保留的服务商标识"));
    }
    if input.provider.as_ref().is_some_and(|x| x != p) {
        return Err(bad("服务商标识不可修改"));
    }
    let mut settings = json!({});
    if let Some(url) = &input.base_url {
        if !url.is_empty() {
            super::endpoint(url)?;
        }
        settings["network_config"] = json!({"base_url":url});
    }
    if let Some(base) = &input.base_provider_type
        && base != p
    {
        identifier(base)?;
        settings["custom_provider_config"] = json!({"base_provider_type":base});
    }
    if create {
        settings["provider"] = json!(p);
        s.bifrost
            .management(Method::POST, &["api", "providers"], &[], Some(settings))
            .await?;
    } else {
        let old = s.bifrost.get(&["api", "providers", p]).await?;
        if settings.as_object().is_some_and(|x| !x.is_empty()) {
            // Bifrost 的 PUT 按配置段更新，保留既有网络参数。
            if let Some(net) = old["network_config"].as_object()
                && settings.get("network_config").is_some()
            {
                let mut merged = net.clone();
                merged.insert(
                    "base_url".into(),
                    settings["network_config"]["base_url"].clone(),
                );
                settings["network_config"] = Value::Object(merged);
            }
            for field in [
                "concurrency_and_buffer_size",
                "custom_provider_config",
                "proxy_config",
                "send_back_raw_request",
                "send_back_raw_response",
                "store_raw_request_response",
                "ignore_provider_cost",
                "openai_config",
                "prompt_cache",
                "injected_tools",
                "passthrough",
            ] {
                if settings.get(field).is_none()
                    && let Some(value) = old.get(field)
                {
                    settings[field] = value.clone();
                }
            }
            s.bifrost
                .management(Method::PUT, &["api", "providers", p], &[], Some(settings))
                .await?;
        }
    }
    Ok(())
}

async fn write_policy(
    tx: &sea_orm::DatabaseTransaction,
    p: &str,
    input: &ProviderInput,
) -> Result<(), AppError> {
    let old = policy::Entity::find_by_id(p)
        .one(tx)
        .await
        .map_err(super::db)?;
    let row = policy::ActiveModel {
        provider: Set(p.to_owned()),
        display_name: Set(input
            .display_name
            .clone()
            .or_else(|| old.as_ref().and_then(|x| x.display_name.clone()))),
        enabled: Set(input
            .enabled
            .unwrap_or_else(|| old.as_ref().is_none_or(|v| v.enabled))),
        allow_byok: Set(input
            .allow_byok
            .unwrap_or_else(|| old.as_ref().is_some_and(|v| v.allow_byok))),
        sort_order: Set(input
            .sort_order
            .unwrap_or_else(|| old.as_ref().map_or(0, |v| v.sort_order))),
        description: Set(input
            .description
            .clone()
            .unwrap_or_else(|| old.map(|v| v.description).unwrap_or_default())),
        ..Default::default()
    };
    use policy::Column as C;
    policy::Entity::insert(row)
        .on_conflict(
            OnConflict::column(C::Provider)
                .update_columns([
                    C::DisplayName,
                    C::Enabled,
                    C::AllowByok,
                    C::SortOrder,
                    C::Description,
                ])
                .to_owned(),
        )
        .exec(tx)
        .await
        .map_err(super::db)?;
    Ok(())
}

async fn save(s: &AppState, p: String, input: ProviderInput, create: bool) -> Api<ProviderView> {
    write_config(s, &p, &input, create).await?;
    let tx = s.db.begin_orm_tx().await.map_err(super::db)?;
    write_policy(&tx, &p, &input).await?;
    tx.commit().await.map_err(super::db)?;
    one(s, &p).await
}
/// 新增服务商。
#[utoipa::path(
    post,
    path="/ai/providers",
    tag="ai.providers",
    operation_id="ai_providers_create",
    request_body=ProviderInput,
    security(("bearerAuth"=[])),
    responses((status=200,body=ProviderView)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"新增服务商","legacy":"ai.manage"})))
)]
async fn create(
    State(s): State<AppState>,
    _: UserPermissions,
    AiJson(input): AiJson<ProviderInput>,
) -> Api<ProviderView> {
    let p = input
        .provider
        .clone()
        .ok_or_else(|| bad("请填写服务商标识"))?;
    save(&s, p, input, true).await
}
/// 修改服务商。
#[utoipa::path(
    put,
    path="/ai/providers/{provider}",
    tag="ai.providers",
    operation_id="ai_providers_update",
    params(("provider"=String,Path)),
    request_body=ProviderInput,
    security(("bearerAuth"=[])),
    responses((status=200,body=ProviderView)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"修改服务商","legacy":"ai.manage"})))
)]
async fn update(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiPath(p): ApiPath<String>,
    AiJson(input): AiJson<ProviderInput>,
) -> Api<ProviderView> {
    save(&s, p, input, false).await
}
/// 删除服务商。
#[utoipa::path(
    delete,
    path="/ai/providers/{provider}",
    tag="ai.providers",
    operation_id="ai_providers_delete",
    params(("provider"=String,Path)),
    security(("bearerAuth"=[])),
    responses((status=204,description="已删除")),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"删除服务商","legacy":"ai.manage"})))
)]
async fn delete(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiPath(p): ApiPath<String>,
) -> Result<StatusCode, AppError> {
    identifier(&p)?;
    match s
        .bifrost
        .management(Method::DELETE, &["api", "providers", &p], &[], None)
        .await
    {
        Ok(_) | Err(AppError::NotFound) => {}
        Err(e) => return Err(e),
    }
    let tx = s.db.begin_orm_tx().await.map_err(super::db)?;
    policy::Entity::delete_by_id(&p)
        .exec(&tx)
        .await
        .map_err(super::db)?;
    ai_model_policies::Entity::delete_many()
        .filter(ai_model_policies::Column::Provider.eq(&p))
        .exec(&tx)
        .await
        .map_err(super::db)?;
    user_ai_keys::Entity::delete_many()
        .filter(user_ai_keys::Column::Provider.eq(&p))
        .exec(&tx)
        .await
        .map_err(super::db)?;
    tx.commit().await.map_err(super::db)?;
    Ok(StatusCode::NO_CONTENT)
}
async fn pool_write(s: &AppState, p: &str, id: Option<&str>, input: PoolKeyInput) -> Api<KeyView> {
    identifier(p)?;
    let mut path = vec!["api", "providers", p, "keys"];
    let mut body = json!({});
    if let Some(id) = id {
        identifier(id)?;
        path.push(id)
    } else if input.value.is_none() {
        return Err(bad("请输入密钥值"));
    }
    if let Some(key) = input.value {
        body["value"] = json!({"value":validated_key(&key)?,"from_env":false})
    }
    if let Some(name) = input.name {
        body["name"] = json!(name)
    }
    if let Some(models) = input.models {
        body["models"] = json!(models)
    }
    if let Some(weight) = input.weight {
        if weight < 0.0 {
            return Err(bad("权重须为非负数"));
        }
        body["weight"] = json!(weight)
    }
    if let Some(enabled) = input.enabled {
        body["enabled"] = json!(enabled)
    }
    let saved = s
        .bifrost
        .management(
            if id.is_some() {
                Method::PUT
            } else {
                Method::POST
            },
            &path,
            &[],
            Some(body),
        )
        .await?;
    Ok(Json(safe_key(saved.get("key").unwrap_or(&saved))?))
}
/// 新增服务商密钥。
#[utoipa::path(
    post,
    path="/ai/providers/{provider}/keys",
    tag="ai.providers",
    operation_id="ai_provider_keys_create",
    params(("provider"=String,Path)),
    request_body=PoolKeyInput,
    security(("bearerAuth"=[])),
    responses((status=200,body=KeyView)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"新增服务商密钥","legacy":"ai.manage"})))
)]
async fn add_key(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiPath(p): ApiPath<String>,
    AiJson(i): AiJson<PoolKeyInput>,
) -> Api<KeyView> {
    pool_write(&s, &p, None, i).await
}
/// 修改服务商密钥。
#[utoipa::path(
    put,
    path="/ai/providers/{provider}/keys/{keyId}",
    tag="ai.providers",
    operation_id="ai_provider_keys_update",
    params(("provider"=String,Path),("keyId"=String,Path)),
    request_body=PoolKeyInput,
    security(("bearerAuth"=[])),
    responses((status=200,body=KeyView)),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"修改服务商密钥","legacy":"ai.manage"})))
)]
async fn edit_key(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiPath((p, id)): ApiPath<(String, String)>,
    AiJson(i): AiJson<PoolKeyInput>,
) -> Api<KeyView> {
    pool_write(&s, &p, Some(&id), i).await
}
/// 删除服务商密钥。
#[utoipa::path(
    delete,
    path="/ai/providers/{provider}/keys/{keyId}",
    tag="ai.providers",
    operation_id="ai_provider_keys_delete",
    params(("provider"=String,Path),("keyId"=String,Path)),
    security(("bearerAuth"=[])),
    responses((status=204,description="已删除")),
    extensions(("x-rbac" = json!({"group":"ai.providers","name":"删除服务商密钥","legacy":"ai.manage"})))
)]
async fn delete_key(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiPath((p, id)): ApiPath<(String, String)>,
) -> Result<StatusCode, AppError> {
    identifier(&p)?;
    identifier(&id)?;
    s.bifrost
        .management(
            Method::DELETE,
            &["api", "providers", &p, "keys", &id],
            &[],
            None,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(status))
        .routes(routes!(list))
        .routes(routes!(list_presets))
        .routes(routes!(batch_presets))
        .routes(routes!(detail))
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .routes(routes!(add_key))
        .routes(routes!(edit_key))
        .routes(routes!(delete_key))
}
