//! 通过 deadpool 复用 Redis 连接。普通命令和 Lua 脚本的键统一添加实例前缀，隔离不同部署的数据。

use anyhow::{Result, ensure};
use deadpool_redis::{
    Config, Pool, Runtime,
    redis::{self, AsyncCommands},
};

/// 持有连接池与命名空间，调用方传入未加前缀的业务键。
#[derive(Clone)]
pub struct Cache {
    pool: Pool,
    /// Pub/Sub 使用独立长连接，不占用命令池。
    client: redis::Client,
    prefix: String,
}

impl Cache {
    /// 根据地址构建连接池，连接由实际操作按需获取。
    pub fn new(url: &str, prefix: &str) -> Result<Self> {
        let pool = Config::from_url(url).create_pool(Some(Runtime::Tokio1))?;
        Ok(Self {
            pool,
            client: redis::Client::open(url)?,
            prefix: prefix.to_owned(),
        })
    }

    /// 借用池中连接执行 PING，并校验应答，供就绪探针使用。
    pub async fn ping(&self) -> Result<()> {
        let mut conn = self.pool.get().await?;
        let pong: String = redis::cmd("PING").query_async(&mut conn).await?;
        ensure!(pong == "PONG", "Unexpected Redis PING reply");
        Ok(())
    }

    /// 将业务键放入当前实例的命名空间，前缀分隔符由配置提供。
    fn key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    /// 在当前命名空间发布事件，返回当时订阅该频道的连接数。
    pub async fn publish(&self, channel: &str, message: &str) -> Result<usize> {
        Ok(self
            .pool
            .get()
            .await?
            .publish(self.key(channel), message)
            .await?)
    }
    /// 建立专用连接，并在 Redis 确认订阅后返回事件流句柄。
    pub async fn subscribe(&self, channel: &str) -> Result<redis::aio::PubSub> {
        let mut sub = self.client.get_async_pubsub().await?;
        sub.subscribe(self.key(channel)).await?;
        Ok(sub)
    }

    /// 在 Redis 中原子执行调用方提供的 Lua 脚本。为 KEYS 加前缀，ARGV 保持原样。
    pub async fn eval<T: redis::FromRedisValue>(
        &self,
        script: &str,
        keys: &[&str],
        args: &[&str],
    ) -> Result<T> {
        let mut command = redis::cmd("EVAL");
        // EVAL 以键数量划分 KEYS 和 ARGV。只有 KEYS 需要实例前缀，令牌摘要和 TTL 等参数须原样传入。
        command.arg(script).arg(keys.len());
        for key in keys {
            command.arg(self.key(key));
        }
        command.arg(args);
        Ok(command.query_async(&mut self.pool.get().await?).await?)
    }

    /// 读取字符串值，键缺失时返回 None，连接或解码错误会向上传递。
    pub async fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.pool.get().await?.get(self.key(key)).await?)
    }
    /// 写入字符串值，不设置过期时间。
    pub async fn set(&self, key: &str, value: &str) -> Result<()> {
        Ok(self.pool.get().await?.set(self.key(key), value).await?)
    }

    /// 用一条 Redis 命令写入值和秒级有效期，避免写入成功却遗漏过期时间。
    pub async fn set_ex(&self, key: &str, value: &str, ttl_seconds: u64) -> Result<()> {
        Ok(self
            .pool
            .get()
            .await?
            .set_ex(self.key(key), value, ttl_seconds)
            .await?)
    }

    /// 删除当前命名空间内的键，布尔值表示是否实际删除了记录。
    pub async fn del(&self, key: &str) -> Result<bool> {
        Ok(self.pool.get().await?.del(self.key(key)).await?)
    }
    /// 检查业务键是否存在，供黑名单等只需判断成员资格的场景使用。
    pub async fn exists(&self, key: &str) -> Result<bool> {
        Ok(self.pool.get().await?.exists(self.key(key)).await?)
    }
}

/// 为可降级的缓存操作设置总时限，包含连接池排队、建连及 Redis 响应。
pub async fn bounded<T>(operation: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(std::time::Duration::from_millis(250), operation).await?
}

#[cfg(test)]
mod tests {
    use super::Cache;

    #[test]
    fn keys_use_the_configured_prefix() {
        for prefix in ["sn:", "tenant/"] {
            let cache = Cache::new("redis://127.0.0.1/", prefix).unwrap();
            assert_eq!(cache.key("auth:code"), format!("{prefix}auth:code"));
        }
    }
}
