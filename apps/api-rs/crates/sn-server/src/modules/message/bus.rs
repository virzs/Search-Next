//! 每个实例先投递本地消息，再向 Redis 发布。订阅者忽略自己的回环，即使发布应答丢失也不会重复投递。
use super::Message;
use crate::AppState;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::OnceCell;
use uuid::Uuid;

const CHANNEL: &str = "events:messages";

/// 同一 AppState 的克隆共享来源标识；另一个实例即使连接同一数据库也有独立标识。
pub(crate) struct Bus {
    origin: Uuid,
    started: OnceCell<()>,
    notices: tokio::sync::broadcast::Sender<()>,
}
impl Default for Bus {
    fn default() -> Self {
        Self {
            origin: sn_core::new_id(),
            started: OnceCell::new(),
            notices: tokio::sync::broadcast::channel(1).0,
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    origin: Uuid,
    message: Option<T>,
}

impl Bus {
    /// 本地订阅者不依赖 Redis 的可用性。发布失败时已提交的消息仍可从收件箱读取。
    pub(super) async fn publish(&self, state: &AppState, message: &Message) {
        let _ = state.events.send(message.clone());
        let payload = serde_json::to_string(&Envelope {
            origin: self.origin,
            message: Some(message),
        });
        match payload {
            Ok(payload)
                if sn_cache::bounded(state.cache.publish(CHANNEL, &payload))
                    .await
                    .is_ok() => {}
            _ => {
                tracing::warn!(message_id=%message.id,"消息已入库，本地已投递，无法确认 Redis 发布结果")
            }
        }
    }

    /// 公告变更只广播刷新信号，正文仍由收件箱按生效时间与受众过滤。
    pub(crate) async fn notices_changed(&self, state: &AppState) {
        let _ = self.notices.send(());
        let payload = serde_json::json!({"origin":self.origin,"message":null}).to_string();
        if sn_cache::bounded(state.cache.publish(CHANNEL, &payload))
            .await
            .is_err()
        {
            tracing::warn!("跨实例公告刷新通知延迟");
        }
    }
    pub(super) fn subscribe_notices(&self) -> tokio::sync::broadcast::Receiver<()> {
        self.notices.subscribe()
    }
    /// 等待首次限时订阅应答后启动读取循环，避免服务已就绪但频道尚未订阅。重复初始化不会新增循环。
    pub(crate) async fn start(&self, state: &AppState) {
        self.started
            .get_or_init(|| self.spawn_subscriber(state))
            .await;
    }

    /// 建连与订阅确认都有截止时间，本地监听器可在 Redis 故障时照常启动。
    async fn spawn_subscriber(&self, state: &AppState) {
        let cache = state.cache.clone();
        let origin = self.origin;
        let events = state.events.clone();
        let notices = self.notices.clone();
        let stop = state.shutdown.clone();
        let mut subscription = sn_cache::bounded(cache.subscribe(CHANNEL)).await.ok();
        state.background.spawn(async move {
            let mut delay = Duration::from_millis(200);
            loop {
                if let Some(mut sub) = subscription.take() {
                    let mut stream = sub.on_message();
                    loop {
                        let next = tokio::select! {
                            biased;
                            _=stop.cancelled()=>return,
                            msg=stream.next()=>msg,
                        };
                        let Some(msg) = next else { break };
                        match serde_json::from_slice::<Envelope<Message>>(msg.get_payload_bytes()) {
                            Ok(event) if event.origin != origin => {
                                if let Some(message) = event.message {
                                    let _ = events.send(message);
                                } else {
                                    let _ = notices.send(());
                                }
                            }
                            Ok(_) => {}
                            Err(_) => tracing::warn!("忽略无效的 Redis 消息事件"),
                        }
                        delay = Duration::from_millis(200);
                    }
                }
                tracing::warn!(
                    retry_ms = delay.as_millis(),
                    "消息订阅暂不可用，等待重新连接"
                );
                tokio::select! {
                    _=stop.cancelled()=>return,
                    _=tokio::time::sleep(delay)=>{},
                }
                subscription = tokio::select! {
                    _=stop.cancelled()=>return,
                    result=sn_cache::bounded(cache.subscribe(CHANNEL))=>result.ok(),
                };
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        });
    }
}
