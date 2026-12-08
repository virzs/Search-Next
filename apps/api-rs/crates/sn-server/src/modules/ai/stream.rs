//! 逐帧转发 SSE，后台任务持续读取到结束以处理断连后的计费。
use super::chat::{self, Call, Meter};
use crate::AppState;
use axum::{
    body::{Body, Bytes},
    response::Response,
};
use serde_json::Value;
use sn_core::error::AppError;
use std::{convert::Infallible, time::Duration};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

const MAX_EVENT: usize = 1024 * 1024;
/// 有界通道的发送端，将已解析的 SSE 帧交给 HTTP 响应体。
type Sender = mpsc::Sender<Result<Bytes, Infallible>>;

/// 仅缓存尚未收完的一条事件；CR、LF、CRLF 可能跨越网络分块。
#[derive(Default)]
struct Decoder {
    event: Vec<u8>,
    line_start: usize,
    skip_lf: bool,
}
impl Decoder {
    /// 将任意网络分块拆成完整 SSE 事件，保留未完成帧并限制单帧大小。
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<Bytes>, AppError> {
        let mut frames = Vec::new();
        for &byte in chunk {
            if std::mem::take(&mut self.skip_lf) && byte == b'\n' {
                continue;
            }
            if self.event.len() >= MAX_EVENT {
                return Err(AppError::BadGateway);
            }
            if matches!(byte, b'\r' | b'\n') {
                self.skip_lf = byte == b'\r';
                let blank = self.event.len() == self.line_start;
                self.event.push(b'\n');
                if blank {
                    frames.push(Bytes::from(std::mem::take(&mut self.event)));
                }
                self.line_start = self.event.len();
            } else {
                self.event.push(byte);
            }
        }
        Ok(frames)
    }
}
/// 解析后的注释、结束标记或 JSON 数据帧，只有数据帧参与用量提取。
enum Event {
    Comment,
    Done,
    Data(Value),
}
/// 合并同一事件的 data 行并识别结束标记，拒绝无效 JSON 及上游错误帧。
fn event(frame: &[u8]) -> Result<Event, AppError> {
    let text = std::str::from_utf8(frame).map_err(|_| AppError::BadGateway)?;
    let data = text
        .lines()
        .filter_map(|line| {
            if line == "data" {
                return Some("");
            }
            line.strip_prefix("data:")
                .map(|v| v.strip_prefix(' ').unwrap_or(v))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if data.trim().is_empty() {
        return Ok(Event::Comment);
    }
    if data.trim() == "[DONE]" {
        return Ok(Event::Done);
    }
    let parsed: Value = serde_json::from_str(&data).map_err(|_| AppError::BadGateway)?;
    if !parsed.is_object() {
        return Err(AppError::BadGateway);
    }
    Ok(Event::Data(parsed))
}
/// 限时等待下游容量，连接关闭或等待超时时放弃发送端，使上游读取仍能继续。
async fn send(sender: &mut Option<Sender>, frame: Bytes) {
    if let Some(tx) = sender
        && !matches!(
            tokio::time::timeout(Duration::from_secs(15), tx.send(Ok(frame))).await,
            Ok(Ok(()))
        )
    {
        // 下游断开或持续阻塞后继续读上游尾部，保留 usage 供同一次调用结算。
        *sender = None;
    }
}
/// 只为 AI 搜索保留有界答案；普通对话仅保存最后的计量信息。
async fn consume(
    s: &AppState,
    call: &Call,
    mut response: reqwest::Response,
    sender: &mut Option<Sender>,
) -> Result<(), AppError> {
    let mut decoder = Decoder::default();
    let mut meter = Meter::default();
    let mut answer = String::new();

    while let Some(chunk) = response.chunk().await.map_err(|_| AppError::BadGateway)? {
        for frame in decoder.feed(&chunk)? {
            let outbound = match event(&frame)? {
                Event::Done => {
                    return chat::settle(s, call, &meter, Some(&answer)).await;
                }
                Event::Data(v) => {
                    if v.get("error").is_some_and(|e| !e.is_null()) {
                        chat::billed_failure(s, call, &v).await?;
                        return Err(AppError::BadGateway);
                    }
                    meter.observe(&v)?;
                    if call.search.is_some()
                        && let Some(text) = v
                            .pointer("/choices/0/delta/content")
                            .and_then(Value::as_str)
                    {
                        if answer.len() + text.len() > 4 * 1024 * 1024 {
                            return Err(AppError::BadGateway);
                        }
                        answer.push_str(text);
                    }
                    Bytes::from(format!("data: {}\n\n", chat::public_completion(v)))
                }
                Event::Comment => frame,
            };
            send(sender, outbound).await;
        }
    }
    Err(AppError::BadGateway)
}
pub(super) fn forward(s: AppState, call: Call, response: reqwest::Response) -> Response {
    let (tx, rx) = mpsc::channel(4);
    s.ai_tasks.clone().spawn(async move {
        let mut sender = Some(tx);
        if let Err(e) = consume(&s, &call, response, &mut sender).await {
            if let Some(id) = call.search {
                use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, sea_query::Expr};
                use sn_db::entities::ai_search_records::{Column as C, Entity};
                if Entity::update_many()
                    .col_expr(C::Status, Expr::value("failed"))
                    .filter(C::Id.eq(id))
                    .filter(C::UserId.eq(call.user))
                    .filter(C::Status.eq("running"))
                    .exec(s.db.orm())
                    .await
                    .is_err()
                {
                    tracing::warn!(record_id=%id,"搜索失败状态写入失败");
                }
            }
            tracing::warn!(user_id=%call.user,"网关流读取或结算失败");
            let message = if matches!(e, AppError::PaymentRequired) {
                "余额不足"
            } else {
                "模型响应或结算失败"
            };
            send(
                &mut sender,
                Bytes::from(format!(
                    "data: {}\n\n",
                    serde_json::json!({"error":{"message":message}})
                )),
            )
            .await;
        }
        send(&mut sender, Bytes::from_static(b"data: [DONE]\n\n")).await;
    });
    Response::builder()
        .header("content-type", "text/event-stream; charset=utf-8")
        .header("cache-control", "no-store")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .expect("静态 SSE 响应头有效")
}
