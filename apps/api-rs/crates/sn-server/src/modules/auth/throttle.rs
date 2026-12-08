//! 按账号摘要和受信任的客户端 IP 独立统计口令失败。Redis 脚本一次检查两个维度。
use crate::AppState;
use sha2::{Digest, Sha256};
use sn_core::error::AppError;
use std::net::IpAddr;

/// 锁定期间的请求只检查计数，不延长锁定时间；达到阈值时从此次失败重新计时。
const CHECK: &str = r"
local limit = tonumber(ARGV[1])
for _,key in ipairs(KEYS) do
    if tonumber(redis.call('GET',key) or '0') >= limit then return 1 end
end
if ARGV[3] == 'check' then return 0 end
local locked = 0
for _,key in ipairs(KEYS) do
    local n = redis.call('INCR',key)
    redis.call('EXPIRE',key,ARGV[2])
    if n >= limit then locked = 1 end
end
return locked";

/// 账号标识使用摘要，避免邮箱等个人信息出现在 Redis 键名中。
pub(super) struct Attempts {
    account: String,
    ip: Option<String>,
}
impl Attempts {
    /// 账号和来源分别作为键，避免轮换其中一个维度后重新获得完整额度。
    pub fn new(identifier: &str, ip: Option<IpAddr>) -> Self {
        let digest = hex::encode(Sha256::digest(identifier.trim().to_lowercase().as_bytes()));
        Self {
            account: format!("auth:fail:account:{digest}"),
            ip: ip.map(|ip| format!("auth:fail:ip:{ip}")),
        }
    }
    /// 检查锁定或记录一次失败；Redis 无法确认计数时暂缓签发口令会话。
    pub async fn check(&self, state: &AppState, failure: bool) -> Result<(), AppError> {
        let keys: Vec<_> = std::iter::once(self.account.as_str())
            .chain(self.ip.as_deref())
            .collect();
        let locked: i32 = sn_cache::bounded(state.cache.eval(
            CHECK,
            &keys,
            &[
                &state.config.auth_login_max_failures.to_string(),
                &state.config.auth_login_lock_seconds.to_string(),
                if failure { "failure" } else { "check" },
            ],
        ))
        .await
        .map_err(|_| AppError::Unavailable("登录保护服务暂不可用".into()))?;
        if locked != 0 {
            return Err(AppError::LoginLocked);
        }
        Ok(())
    }
    /// 成功只清除该账号的失败次数，共用网络中的其他账号仍受来源 IP 的配额保护。
    pub async fn success(&self, state: &AppState) -> Result<(), AppError> {
        sn_cache::bounded(state.cache.del(&self.account))
            .await
            .map_err(|_| AppError::Unavailable("登录保护服务暂不可用".into()))?;
        Ok(())
    }
}
