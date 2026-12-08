//! 通过真实 PostgreSQL、Redis、本机 Bifrost 协议服务及 ComfyUI 中继核对 AI 边界。
#[path = "phase4/catalog.rs"]
mod catalog;
#[path = "phase4/gateway.rs"]
mod gateway;
#[path = "phase4/mock.rs"]
mod mock;
#[path = "phase4/services.rs"]
mod services;
#[cfg(unix)]
#[path = "phase4/shutdown.rs"]
mod shutdown;
mod support;
use mock::Upstream;
use serde_json::{Value, json};
use support::Fixture;
use uuid::Uuid;

fn id(row: &Value) -> Uuid {
    let id = Uuid::parse_str(row["id"].as_str().unwrap()).unwrap();
    assert_eq!(id.get_version_num(), 7);
    id
}
const CHAT: &str = "/ai/chat/completions";
fn chat(model: &str, stream: bool) -> Value {
    json!({"provider":"openai","model":model,"stream":stream,"messages":[{"role":"user","content":"测试问题"}]})
}
async fn policy(
    f: &Fixture,
    admin: &str,
    p: &str,
    m: &str,
    enabled: bool,
    byok: bool,
    multiplier: f64,
) {
    f.expect("PUT","/ai/models/policy",admin,json!({"provider":p,"model":m,"enabled":enabled,"allowByok":byok,"costMultiplier":multiplier}),200).await;
}
struct Scenario {
    admin: String,
    user: Uuid,
    jwt: String,
}
impl Scenario {
    async fn new(f: &Fixture, balance: i32) -> Self {
        let admin = f.bootstrap().await;
        let user = id(&f.signup("ai-member").await);
        let jwt = f.login("ai-member", "MemberPass128", false).await["accessToken"]
            .as_str()
            .unwrap()
            .to_owned();
        f.expect(
            "POST",
            "/ai/providers",
            &admin,
            json!({"provider":"openai","enabled":true,"allowByok":true}),
            200,
        )
        .await;
        f.expect(
            "POST",
            "/ai/providers/openai/keys",
            &admin,
            json!({"name":"pool","value":"platform-test-secret","weight":1,"models":["*"]}),
            200,
        )
        .await;
        policy(f, &admin, "openai", "chat-small", true, true, 2.0).await;
        if balance > 0 {
            f.expect(
                "PUT",
                &format!("/ai/balances/{user}"),
                &admin,
                json!({"delta":balance,"reason":"测试额度"}),
                200,
            )
            .await;
        }
        Self { admin, user, jwt }
    }
    async fn balance(&self, f: &Fixture) -> i32 {
        sqlx::query_scalar("SELECT integral FROM users WHERE id=$1")
            .bind(self.user)
            .fetch_one(&f.state.db.pool)
            .await
            .unwrap()
    }
}
