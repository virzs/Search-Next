//! 网关提供实时模型及参考价，本站只保存按服务商和模型匹配的开放范围与倍率。
use super::{bifrost::CatalogModel, prelude::*};
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect, Set};
use sn_db::entities::{
    ai_model_policies as policy, ai_provider_policies as providers, user_ai_keys,
};
use std::collections::{HashMap, HashSet};

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query)]
struct ModelFilter {
    provider: Option<String>,
    search: Option<String>,
    enabled: Option<bool>,
}
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyInput {
    provider: String,
    model: String,
    display_name: Option<String>,
    enabled: bool,
    allow_byok: bool,
    cost_multiplier: Decimal,
    #[serde(default)]
    sort_order: i32,
    #[serde(default)]
    description: String,
}
#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModelView {
    #[serde(flatten)]
    pub remote: CatalogModel,
    pub display_name: Option<String>,
    pub enabled: bool,
    pub allow_byok: bool,
    pub cost_multiplier: Decimal,
    pub sort_order: i32,
    pub description: String,
    pub provider_display_name: Option<String>,
    pub provider_enabled: bool,
    pub provider_allow_byok: bool,
    pub has_user_key: bool,
    pub free: bool,
}
/// 以真实服务商和模型目录为交集，陈旧或尚未配置的策略不会开放推理权限。
pub(super) async fn catalogue(
    s: &AppState,
    user: Option<Uuid>,
    open_only: bool,
    selector: Option<(&str, &str)>,
) -> Result<Vec<ModelView>, AppError> {
    let (remote, configured) = tokio::try_join!(
        s.bifrost.models(selector),
        s.bifrost.get(&["api", "providers"])
    )?;
    let names: HashSet<_> = super::bifrost::json_array(configured.get("providers"))?
        .iter()
        .filter_map(|v| v["name"].as_str())
        .collect();
    let mut provider_query = providers::Entity::find();
    let mut model_query = policy::Entity::find();
    if let Some((provider, model)) = selector {
        provider_query = provider_query.filter(providers::Column::Provider.eq(provider));
        model_query = model_query
            .filter(policy::Column::Provider.eq(provider))
            .filter(policy::Column::Model.eq(model));
    }
    let providers: HashMap<_, _> = provider_query
        .all(s.db.orm())
        .await
        .map_err(super::db)?
        .into_iter()
        .map(|p| (p.provider.clone(), p))
        .collect();
    let policies: HashMap<_, _> = model_query
        .all(s.db.orm())
        .await
        .map_err(super::db)?
        .into_iter()
        .map(|m| ((m.provider.clone(), m.model.clone()), m))
        .collect();
    let keys: HashSet<_> = if let Some(user) = user {
        user_ai_keys::Entity::find()
            .filter(user_ai_keys::Column::UserId.eq(user))
            .select_only()
            .column(user_ai_keys::Column::Provider)
            .into_tuple::<String>()
            .all(s.db.orm())
            .await
            .map_err(super::db)?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };
    let mut result = vec![];
    for m in remote {
        if !names.contains(m.provider.as_str()) {
            continue;
        }
        let p = providers.get(&m.provider);
        let local = policies.get(&(m.provider.clone(), m.model.clone()));
        if local.is_none()
            && (m.model == "container"
                || m.model.starts_with("container-")
                || m.model.starts_with("ft:"))
        {
            continue;
        }
        let provider_enabled = p.is_some_and(|p| p.enabled);
        let enabled = local.is_some_and(|l| l.enabled);
        if open_only && !(enabled && provider_enabled) {
            continue;
        }
        let multiplier = local.map_or(Decimal::ONE, |l| l.cost_multiplier);
        let provider_allow_byok = p.is_some_and(|p| p.allow_byok);
        let model_byok = local.is_none_or(|l| l.allow_byok);
        result.push(ModelView {
            display_name: local.and_then(|v| v.display_name.clone()),
            enabled,
            allow_byok: model_byok && (!open_only || provider_allow_byok),
            cost_multiplier: multiplier,
            sort_order: local.map_or(0, |l| l.sort_order),
            description: local.map(|x| x.description.clone()).unwrap_or_default(),
            provider_display_name: p.and_then(|p| p.display_name.clone()),
            provider_enabled,
            provider_allow_byok,
            has_user_key: keys.contains(&m.provider),
            free: multiplier.is_zero(),
            remote: m,
        });
    }
    result.sort_by(|a, b| {
        (
            !a.enabled,
            providers
                .get(&a.remote.provider)
                .map_or(0, |p| p.sort_order),
            a.sort_order,
            &a.remote.provider,
            &a.remote.model,
        )
            .cmp(&(
                !b.enabled,
                providers
                    .get(&b.remote.provider)
                    .map_or(0, |p| p.sort_order),
                b.sort_order,
                &b.remote.provider,
                &b.remote.model,
            ))
    });
    Ok(result)
}
/// 查询模型目录。
#[utoipa::path(
    get,
    path="/ai/models",
    tag="ai.models",
    operation_id="ai_models_list",
    params(Paging,ModelFilter),
    security(("bearerAuth"=[])),
    responses((status=200,body=PageResponse<ModelView>)),
    extensions(("x-rbac" = json!({"group":"ai.models","name":"查询模型目录","legacy":"ai.manage"})))
)]
async fn list(
    State(s): State<AppState>,
    _: UserPermissions,
    ApiQuery(p): ApiQuery<Paging>,
    ApiQuery(f): ApiQuery<ModelFilter>,
) -> Api<PageResponse<ModelView>> {
    let all = catalogue(&s, None, false, None)
        .await?
        .into_iter()
        .filter(|v| {
            f.provider.as_ref().is_none_or(|x| x == &v.remote.provider)
                && f.enabled.is_none_or(|x| x == v.enabled)
                && f.search.as_ref().is_none_or(|x| {
                    format!(
                        "{} {}",
                        v.remote.model,
                        v.display_name.as_deref().unwrap_or("")
                    )
                    .to_lowercase()
                    .contains(&x.to_lowercase())
                })
        })
        .collect();
    Ok(super::slice(p, all))
}
/// 配置模型开放范围与倍率。
#[utoipa::path(
    put,
    path="/ai/models/policy",
    tag="ai.models",
    operation_id="ai_model_policy",
    request_body=PolicyInput,
    security(("bearerAuth"=[])),
    responses((status=200,body=Value)),
    extensions(("x-rbac" = json!({"group":"ai.models","name":"配置模型开放范围与倍率","legacy":"ai.manage"})))
)]
async fn save(
    State(s): State<AppState>,
    _: UserPermissions,
    AiJson(i): AiJson<PolicyInput>,
) -> Api<Value> {
    if i.cost_multiplier.is_sign_negative()
        || i.cost_multiplier >= Decimal::from(1_000_000)
        || i.cost_multiplier.normalize().scale() > 4
    {
        return Err(bad("倍率须为非负数且最多四位小数"));
    }
    if !catalogue(&s, None, false, Some((&i.provider, &i.model)))
        .await?
        .iter()
        .any(|v| v.remote.provider == i.provider && v.remote.model == i.model)
    {
        return Err(bad("模型不在网关目录中"));
    }
    use policy::Column as C;
    let row = policy::ActiveModel {
        id: Set(new_id()),
        provider: Set(i.provider),
        model: Set(i.model),
        display_name: Set(i.display_name),
        enabled: Set(i.enabled),
        allow_byok: Set(i.allow_byok),
        cost_multiplier: Set(i.cost_multiplier),
        sort_order: Set(i.sort_order),
        description: Set(i.description),
        ..Default::default()
    };
    let saved = policy::Entity::insert(row)
        .on_conflict(
            OnConflict::columns([C::Provider, C::Model])
                .update_columns([
                    C::DisplayName,
                    C::Enabled,
                    C::AllowByok,
                    C::CostMultiplier,
                    C::SortOrder,
                    C::Description,
                ])
                .to_owned(),
        )
        .exec_with_returning(s.db.orm())
        .await
        .map_err(super::db)?;
    Ok(Json(
        json!({"id":saved.id,"enabled":saved.enabled,"costMultiplier":saved.cost_multiplier}),
    ))
}
/// 查询已开放模型。
#[utoipa::path(
    get,
    path="/ai/catalog",
    tag="ai.user",
    operation_id="ai_user_catalog",
    security(("bearerAuth"=[])),
    responses((status=200,body=Vec<ModelView>)),
    extensions(("x-rbac" = json!({"group":"ai.user","name":"查询已开放模型","userDefault":true})))
)]
async fn user_catalog(State(s): State<AppState>, g: UserPermissions) -> Api<Vec<ModelView>> {
    Ok(Json(catalogue(&s, Some(g.subject), true, None).await?))
}
#[derive(Serialize, ToSchema)]
struct SyncResult {
    synced: bool,
    message: &'static str,
}

#[utoipa::path(post, path="/ai/models/sync", tag="ai.models", operation_id="ai_models_sync",
    security(("bearerAuth"=[])), responses((status=200,body=SyncResult)),
    extensions(("x-rbac" = json!({"group":"ai.models","name":"同步模型与计价目录","legacy":"ai.manage"})))
)]
async fn sync(State(s): State<AppState>, _: UserPermissions) -> Api<SyncResult> {
    s.bifrost
        .management(
            reqwest::Method::POST,
            &["api", "pricing", "force-sync"],
            &[],
            None,
        )
        .await?;
    Ok(Json(SyncResult {
        synced: true,
        message: "模型与计价目录已同步",
    }))
}
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(sync))
        .routes(routes!(save))
        .routes(routes!(user_catalog))
}
