//! 为读缓存的回填分配短期凭据。写端删除凭据后，迟到的 Redis 命令无法发布旧查询结果。
use serde::Serialize;
use sn_cache::{Cache, bounded};

const PUBLISH: &str = r"
if redis.call('GET',KEYS[2]) ~= ARGV[1] then return 0 end
redis.call('SET',KEYS[1],ARGV[2],'EX',120)
redis.call('DEL',KEYS[2])
return 1";

/// 只在 Redis 确认发放凭据后允许回填，缓存异常时仍可直接使用数据库结果。
pub(crate) struct Fill {
    key: String,
    token: String,
}
impl Fill {
    /// 冷读持有数据库共享锁时申请回填凭据，最新一次申请可发布结果。
    pub async fn reserve(cache: &Cache, key: String) -> Option<Self> {
        let token = sn_core::new_id().to_string();
        bounded(cache.set_ex(&format!("{key}:fill"), &token, 120))
            .await
            .ok()?;
        Some(Self { key, token })
    }
    /// 同时验证回填身份和写入数据，避免检查与 SET 之间出现失效操作。
    pub async fn publish<T: Serialize>(self, cache: &Cache, value: &T) {
        if let Ok(json) = serde_json::to_string(value) {
            let _ = bounded(cache.eval::<i32>(
                PUBLISH,
                &[&self.key, &format!("{}:fill", self.key)],
                &[&self.token, &json],
            ))
            .await;
        }
    }
}
