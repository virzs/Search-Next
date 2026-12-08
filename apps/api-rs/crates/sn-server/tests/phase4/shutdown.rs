//! 对真实服务子进程发送 SIGTERM，检查消息长连接关闭且已交付的 AI 流仍完成结算。
use super::{Scenario, Upstream, chat, support::Fixture};
use serde_json::Value;
use std::{
    process::{Child, Command, Stdio},
    time::Duration,
};
use tempfile::NamedTempFile;

/// 仅管理本用例启动的子进程，即使断言失败也不会残留监听端口。
struct ChildServer(Child);
impl Drop for ChildServer {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

/// 让操作系统分配空闲端口，从服务的结构化启动日志获取实际监听地址。
async fn launch(f: &Fixture) -> (ChildServer, String) {
    let cfg = &f.state.config;
    let log = NamedTempFile::new().unwrap();
    let mut child = ChildServer(
        Command::new(env!("CARGO_BIN_EXE_sn-server"))
            .env("HOST", "127.0.0.1")
            .env("PORT", "0")
            .env("APP_ENV", "development")
            .env("DATABASE_URL", &cfg.database_url)
            .env("REDIS_URL", &cfg.redis_url)
            .env("REDIS_PREFIX", &cfg.redis_prefix)
            .env("JWT_SECRET", &cfg.jwt_secret)
            .env("BIFROST_RELEASES_FEED_URL", "")
            .env("BIFROST_BASE_URL", &cfg.bifrost_base_url)
            .env("BIFROST_MANAGEMENT_KEY", super::mock::MANAGEMENT)
            .env("AI_SECRET_KEY", cfg.ai_secret_key.as_deref().unwrap())
            .env("LOCAL_STORAGE_PATH", &cfg.local_storage_path)
            .env(
                "WALLPAPER_APPLICATION_STORAGE_PATH",
                &cfg.wallpaper_application_storage_path,
            )
            .env("AUTO_MIGRATE", "false")
            .env("LAZY_CONNECT", "false")
            .env("CLEANUP_ENABLED", "true")
            .env("RUST_LOG", "info")
            .stdout(log.reopen().unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let address = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "服务在开始监听前退出"
            );
            for line in std::fs::read_to_string(log.path()).unwrap().lines() {
                if let Ok(entry) = serde_json::from_str::<Value>(line)
                    && entry["fields"]["message"] == "API listening"
                    && let Some(addr) = entry["fields"]["address"].as_str()
                {
                    return format!("http://{addr}");
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("服务应在期限内就绪");
    (child, address)
}

#[tokio::test]
async fn sigterm_drains_stream_settlement_and_ends_idle_sse() {
    let mock = Upstream::start().await;
    mock.run(async |f| {
        let s = Scenario::new(f, 10).await;
        let (mut child, base) = launch(f).await;
        let mut ai = f
            .client
            .post(format!("{base}{}", super::CHAT))
            .bearer_auth(&s.jwt)
            .json(&chat("chat-small", true))
            .send()
            .await
            .unwrap();
        assert_eq!(ai.status(), 200);
        assert!(ai.chunk().await.unwrap().is_some());
        assert!(
            Command::new("kill")
                .args(["-TERM", &child.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        assert!(ai.text().await.unwrap().contains("[DONE]"));
        let status = tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                if let Some(exit) = child.0.try_wait().unwrap() {
                    break exit;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        assert!(status.success());
        assert_eq!(s.balance(f).await, 7);
    })
    .await;
}
