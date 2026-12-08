//! 个人密钥只按当前会话的用户标识读取，接口投影排除密文和明文。
use super::{
    bifrost::{identifier, validated_key},
    prelude::*,
};
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set};
use sn_db::entities::{ai_provider_policies as providers, user_ai_keys as key};

#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    api_key: Option<String>,
    label: Option<String>,
    enabled: Option<bool>,
}
/// 个人凭据的公开投影，任何读写响应都只包含末尾预览。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct KeyView {
    id: Uuid,
    provider: String,
    label: String,
    key_preview: String,
    enabled: bool,
    last_used_at: Option<DateTime<Utc>>,
}
fn view(k: key::Model) -> KeyView {
    KeyView {
        id: k.id,
        provider: k.provider,
        label: k.label,
        key_preview: k.api_key_preview,
        enabled: k.enabled,
        last_used_at: k.last_used_at.map(|d| d.with_timezone(&Utc)),
    }
}
/// 查询我的服务商密钥。
#[utoipa::path(
    get,
    path="/ai/my-keys",
    tag="ai.user",
    operation_id="ai_user_keys",
    security(("bearerAuth"=[])),
    responses((status=200,body=Vec<KeyView>)),
    extensions(("x-rbac" = json!({"group":"ai.user","name":"查询我的服务商密钥","userDefault":true})))
)]
async fn list(State(s): State<AppState>, g: UserPermissions) -> Api<Vec<KeyView>> {
    Ok(Json(
        key::Entity::find()
            .filter(key::Column::UserId.eq(g.subject))
            .order_by_asc(key::Column::Provider)
            .all(s.db.orm())
            .await
            .map_err(super::db)?
            .into_iter()
            .map(view)
            .collect(),
    ))
}
/// 保存我的服务商密钥。
#[utoipa::path(
    put,
    path="/ai/my-keys/{provider}",
    tag="ai.user",
    operation_id="ai_user_key_put",
    params(("provider"=String,Path)),
    request_body=Input,
    security(("bearerAuth"=[])),
    responses((status=200,body=KeyView)),
    extensions(("x-rbac" = json!({"group":"ai.user","name":"保存我的服务商密钥","userDefault":true})))
)]
async fn save(
    State(s): State<AppState>,
    g: UserPermissions,
    ApiPath(p): ApiPath<String>,
    AiJson(i): AiJson<Input>,
) -> Api<KeyView> {
    identifier(&p)?;
    s.bifrost
        .get(&["api", "providers", &p])
        .await
        .map_err(|err| {
            if matches!(err, AppError::NotFound) {
                AppError::Forbidden
            } else {
                err
            }
        })?;
    let tx = s.db.begin_orm_tx().await.map_err(super::db)?;
    let permitted = providers::Entity::find_by_id(&p)
        .lock_shared()
        .one(&tx)
        .await
        .map_err(super::db)?
        .is_some_and(|row| row.enabled && row.allow_byok);
    if !permitted {
        return Err(AppError::Forbidden);
    }
    use key::Column as C;
    // 以列为单位更新，同一用户轮换密钥时保留未提交的备注和启用状态。
    let saved = if let Some(api_key) = i.api_key {
        let plain = validated_key(&api_key)?;
        let mut columns = vec![C::ApiKeyEncrypted, C::ApiKeyPreview, C::LastUsedAt];
        if i.label.is_some() {
            columns.push(C::Label)
        }
        if i.enabled.is_some() {
            columns.push(C::Enabled)
        }
        let row = key::ActiveModel {
            id: Set(new_id()),
            user_id: Set(g.subject),
            provider: Set(p),
            label: Set(i.label.unwrap_or_default()),
            enabled: Set(i.enabled.unwrap_or(true)),
            api_key_encrypted: Set(s.ai_user_cipher.encrypt(plain)?),
            api_key_preview: Set(crate::crypto::preview(plain)),
            last_used_at: Set(None),
            ..Default::default()
        };
        key::Entity::insert(row)
            .on_conflict(
                OnConflict::columns([C::UserId, C::Provider])
                    .update_columns(columns)
                    .to_owned(),
            )
            .exec_with_returning(&tx)
            .await
            .map_err(super::db)?
    } else {
        let existing = key::Entity::find()
            .filter(C::UserId.eq(g.subject))
            .filter(C::Provider.eq(&p))
            .lock_exclusive()
            .one(&tx)
            .await
            .map_err(super::db)?
            .ok_or_else(|| bad("首次绑定请提供个人密钥"))?;
        let mut row: key::ActiveModel = existing.into();
        if let Some(label) = i.label {
            row.label = Set(label)
        }
        if let Some(enabled) = i.enabled {
            row.enabled = Set(enabled)
        }
        sea_orm::ActiveModelTrait::update(row, &tx)
            .await
            .map_err(super::db)?
    };
    tx.commit().await.map_err(super::db)?;
    Ok(Json(view(saved)))
}
/// 删除我的服务商密钥。
#[utoipa::path(
    delete,
    path="/ai/my-keys/{provider}",
    tag="ai.user",
    operation_id="ai_user_key_delete",
    params(("provider"=String,Path)),
    security(("bearerAuth"=[])),
    responses((status=204,description="已删除")),
    extensions(("x-rbac" = json!({"group":"ai.user","name":"删除我的服务商密钥","userDefault":true})))
)]
async fn delete(
    State(s): State<AppState>,
    g: UserPermissions,
    ApiPath(p): ApiPath<String>,
) -> Result<StatusCode, AppError> {
    let n = key::Entity::delete_many()
        .filter(key::Column::UserId.eq(g.subject))
        .filter(key::Column::Provider.eq(p))
        .exec(s.db.orm())
        .await
        .map_err(super::db)?;
    if n.rows_affected == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(save))
        .routes(routes!(delete))
}
