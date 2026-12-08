//! PostgreSQL 保存账号的会话版本，Redis 保存刷新凭据摘要、版本缓存及访问令牌黑名单。
use crate::modules::query as pg;
use sea_orm::sea_query::{Expr, Query};

use crate::AppState;
use crate::modules::users::User;
use chrono::Utc;
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sn_core::{error::AppError, security::AccessClaims};
use utoipa::ToSchema;
use uuid::Uuid;

/// 登录或轮换成功时返回的令牌对和用户资料。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub user: User,
}
/// 刷新或登出操作提交的刷新凭据，长度在进入会话服务前校验。
#[derive(Deserialize, ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct Refresh {
    #[validate(length(min = 1, max = 256))]
    pub refresh_token: String,
}

/// 从操作系统随机源生成 32 字节随机数并编码，供刷新凭据等场景使用。
pub fn random_secret() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}
/// 计算完整刷新凭据的 SHA-256 摘要，供 Redis 存储和比较。
fn digest(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}
/// 解析刷新凭据中的账号和版本并检查随机段格式，实际成员资格仍由 Redis 判断。
fn parts(token: &str) -> Result<(Uuid, i32), AppError> {
    let mut fields = token.split('.');
    let id = fields
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(AppError::Unauthorized)?;
    let version = fields
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(AppError::Unauthorized)?;
    if !fields
        .next()
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        || fields.next().is_some()
    {
        return Err(AppError::Unauthorized);
    }
    Ok((id, version))
}
/// 以账号快照核对会话版本和可用状态，缓存命中时不访问数据库。
pub async fn validate_version(state: &AppState, id: Uuid, expected: i32) -> Result<(), AppError> {
    let account = super::state::get(state, id).await?;
    if !account.active || account.session_version != expected {
        return Err(AppError::Unauthorized);
    }
    Ok(())
}
/// 检查此访问令牌的撤销记录，再核对账号及会话版本。
pub async fn authenticate(state: &AppState, claims: &AccessClaims) -> Result<(), AppError> {
    authenticate_parts(state, claims.sub, claims.session_version, claims.jti).await
}

/// 异步回调仅保留会话标识与版本，提交绑定前仍须核对撤销状态。
pub(crate) async fn authenticate_parts(
    state: &AppState,
    id: Uuid,
    version: i32,
    jti: Uuid,
) -> Result<(), AppError> {
    use sn_db::entities::auth_revocations as rev;
    // 已签发标记用于确认本次 Redis 数据仍包含撤销信息；缺失时同时检查持久撤销记录。
    const CHECK: &str = r"
        if redis.call('EXISTS',KEYS[1]) == 1 then return -1 end
        return redis.call('EXISTS',KEYS[2])";
    let result = sn_cache::bounded(state.cache.eval::<i32>(
        CHECK,
        &[
            &format!("auth:blacklist:{jti}"),
            &format!("auth:issued:{jti}"),
        ],
        &[],
    ))
    .await;
    match result {
        Ok(-1) => return Err(AppError::Unauthorized),
        Ok(1) => {}
        cached => {
            let revoked: bool = pg::build(
                Query::select().expr(Expr::exists(
                    Query::select()
                        .expr(Expr::value(1))
                        .from(rev::Entity)
                        .and_where(Expr::col(rev::Column::Jti).eq(jti))
                        .to_owned(),
                )),
            )
            .scalar(&state.db.pool)
            .await?;
            if revoked {
                return Err(AppError::Unauthorized);
            }
            if cached.is_ok() {
                // 兼容升级前签发的有效令牌。并发登出优先，已撤销状态不能被清除。
                const ADMIT: &str = r"
                    if redis.call('EXISTS',KEYS[1])==1 then return 0 end
                    redis.call('SET',KEYS[2],'1','EX',120)
                    return 1";
                let valid = sn_cache::bounded(state.cache.eval::<bool>(
                    ADMIT,
                    &[
                        &format!("auth:blacklist:{jti}"),
                        &format!("auth:issued:{jti}"),
                    ],
                    &[],
                ))
                .await;
                if matches!(valid, Ok(false)) {
                    return Err(AppError::Unauthorized);
                }
            } else {
                // 迁移前仅 Redis 记录登出。缓存断开时不能据空的 PostgreSQL 记录放行旧令牌。
                let installed: chrono::DateTime<Utc> = pg::build(
                    Query::select()
                        .column(sea_orm::sea_query::Alias::new("installed_on"))
                        .from(sea_orm::sea_query::Alias::new("_sqlx_migrations"))
                        .and_where(Expr::col(sea_orm::sea_query::Alias::new("version")).eq(7)),
                )
                .scalar(&state.db.pool)
                .await?;
                let issued = jti
                    .get_timestamp()
                    .map(|t| t.to_unix())
                    .ok_or(AppError::Unauthorized)?;
                if (issued.0 as i64, issued.1)
                    <= (installed.timestamp(), installed.timestamp_subsec_nanos())
                {
                    return Err(AppError::Unauthorized);
                }
            }
        }
    }
    validate_version(state, id, version).await
}

// 有序集合的分值为过期时间。校验旧哈希、移除旧设备和写入新哈希在 Redis 中一次完成。
// Redis 以服务端时钟过期旧摘要。轮换必须成功移除旧摘要才允许登记新摘要，从而只接受一次并发刷新。
const ROTATE: &str = r#"
local time = redis.call('TIME')
local now = tonumber(time[1]) + tonumber(time[2]) / 1000000
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', now)
if ARGV[1] ~= '' and redis.call('ZREM', KEYS[1], ARGV[1]) == 0 then return 0 end
redis.call('ZADD', KEYS[1], now + tonumber(ARGV[3]), ARGV[2])
local excess = redis.call('ZCARD', KEYS[1]) - tonumber(ARGV[4])
if excess > 0 then redis.call('ZREMRANGEBYRANK', KEYS[1], 0, excess - 1) end
redis.call('EXPIRE', KEYS[1], ARGV[3])
redis.call('SET', KEYS[2], '1', 'EX', ARGV[5])
return 1
"#;
/// 为本次会话签发访问令牌，并原子登记新的刷新摘要、淘汰超额设备。
pub async fn issue(
    state: &AppState,
    user: User,
    sv: i32,
    old: Option<&str>,
) -> Result<Tokens, AppError> {
    let id = user.id;
    let (access_token, jti) = state.jwt.issue_identified(id, sv)?;
    let refresh_token = format!("{id}.{sv}.{}", random_secret());
    let ok: i32 = state
        .cache
        .eval(
            ROTATE,
            &[
                &format!("auth:refresh:{id}:{sv}"),
                &format!("auth:issued:{jti}"),
            ],
            &[
                &old.map(digest).unwrap_or_default(),
                &digest(&refresh_token),
                &state.config.jwt_refresh_ttl_seconds.to_string(),
                &state.config.refresh_device_limit.to_string(),
                &state.config.jwt_access_ttl_seconds.to_string(),
            ],
        )
        .await?;
    if ok != 1 {
        return Err(AppError::Unauthorized);
    }
    Ok(Tokens {
        user,
        access_token,
        refresh_token,
    })
}
/// 先检查账号版本，再以旧摘要换新摘要。并发提交同一凭据时仅一次可成功。
pub async fn rotate(state: &AppState, token: &str) -> Result<Tokens, AppError> {
    let (id, sv) = parts(token)?;
    validate_version(state, id, sv).await?;
    issue(
        state,
        super::super::users::get(state, id).await?,
        sv,
        Some(token),
    )
    .await
}
/// 要求刷新凭据与当前访问令牌属于同一账号及版本，在 Redis 中同时移除摘要并封禁 jti。
pub async fn logout(state: &AppState, claims: &AccessClaims, token: &str) -> Result<(), AppError> {
    if parts(token)? != (claims.sub, claims.session_version) {
        return Err(AppError::Unauthorized);
    }
    let ttl = claims
        .exp
        .saturating_sub(Utc::now().timestamp() as u64)
        .max(1);
    use sea_orm::sea_query::OnConflict;
    use sn_db::entities::auth_revocations as rev;
    let expires =
        chrono::DateTime::from_timestamp(claims.exp as i64, 0).ok_or(AppError::Unauthorized)?;
    let mut tx = state.db.pool.begin().await?;
    pg::build(
        Query::delete()
            .from_table(rev::Entity)
            .and_where(Expr::col(rev::Column::ExpiresAt).lte(Expr::current_timestamp())),
    )
    .execute(&mut *tx)
    .await?;
    pg::build(
        pg::insert(
            rev::Entity,
            [
                (rev::Column::Jti, Expr::value(claims.jti)),
                (rev::Column::ExpiresAt, Expr::value(expires)),
            ],
        )
        .on_conflict(OnConflict::column(rev::Column::Jti).do_nothing().to_owned()),
    )
    .execute(&mut *tx)
    .await?;
    // 两种读取路径均完成撤销后再报告登出成功；同时移除签发标记，黑名单键被逐出时会回查数据库。
    const LOGOUT: &str = r"
        redis.call('ZREM',KEYS[1],ARGV[1])
        redis.call('DEL',KEYS[3])
        redis.call('SET',KEYS[2],'1','EX',ARGV[2])
        return 1";
    state
        .cache
        .eval::<i32>(
            LOGOUT,
            &[
                &format!("auth:refresh:{}:{}", claims.sub, claims.session_version),
                &format!("auth:blacklist:{}", claims.jti),
                &format!("auth:issued:{}", claims.jti),
            ],
            &[&digest(token), &ttl.to_string()],
        )
        .await?;
    tx.commit().await?;
    Ok(())
}
/// 清除旧版本的刷新凭据，提交身份变更时已失效的旧版本不能再签发令牌。
pub async fn revoke(state: &AppState, id: Uuid, old: i32) -> Result<(), AppError> {
    // 会话版本已经提交，残留摘要无法再轮换，Redis 恢复后也只会存活到原过期时间。
    if sn_cache::bounded(state.cache.del(&format!("auth:refresh:{id}:{old}")))
        .await
        .is_err()
    {
        tracing::warn!(user_id=%id, "已撤销的刷新凭据将按原 TTL 回收");
    }

    Ok(())
}
