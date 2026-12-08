//! 消息正文先持久化，再通过 Redis 与本地广播通知 SSE 订阅者。广播消息的已读回执按用户单独保存。
pub(crate) mod bus;
use crate::modules::query as pg;
use sea_orm::ColumnTrait as _;
use sea_orm::sea_query::{Asterisk, Expr, ExprTrait, Func, OnConflict, Order, Query, SimpleExpr};
use sn_db::entities::message_reads::Column as ReceiptColumn;
use sn_db::entities::messages::Column as MessageColumn;
use sn_db::entities::{message_reads, messages as messages_table};

use crate::extractors::ApiPath;
use crate::extractors::ApiQuery;
use crate::{
    AppState,
    extractors::{AuthUser, UserPermissions, ValidatedJson},
    modules::{Api, Paging, auth::session},
};
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{
        Sse,
        sse::{Event, KeepAlive},
    },
};
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sn_core::{error::AppError, new_id};
use sn_db::PageResponse;
use std::{convert::Infallible, time::Duration};
use tokio::sync::broadcast::error::RecvError;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;
use validator::Validate;

/// 可定向投递或全员广播的消息，收件人为空表示广播。
#[derive(Clone, Serialize, Deserialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: Uuid,
    user_id: Option<Uuid>,
    title: String,
    content: String,
    msg_type: String,
    payload: Value,
    is_read: bool,
    read_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}
/// 发送消息的标题、正文和可选附加数据，收件范围由接口选择。
#[derive(Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
struct SendMessage {
    #[validate(length(min = 1, max = 200))]
    title: String,
    #[validate(length(min = 1, max = 100000))]
    content: String,
    msg_type: Option<String>,
    payload: Option<Value>,
}
/// 保存消息并广播已登记的记录，在线推送与历史查询使用同一消息 ID。
async fn deliver(
    state: &AppState,
    _grants: UserPermissions,
    user: Option<Uuid>,
    input: SendMessage,
) -> Api<Message> {
    if let Some(id) = user {
        super::users::get(state, id).await?;
    }
    // 即使提交时客户端断开，也完成本地投递及一次跨实例发布尝试。
    let state = state.clone();
    state
        .background
        .clone()
        .spawn(async move {
            let row: Message = pg::build(
                pg::insert(
                    messages_table::Entity,
                    [
                        (MessageColumn::Id, Expr::value(new_id())),
                        (MessageColumn::UserId, Expr::value(user)),
                        (MessageColumn::Title, Expr::value(input.title)),
                        (MessageColumn::Content, Expr::value(input.content)),
                        (
                            MessageColumn::MsgType,
                            SimpleExpr::from(Func::coalesce([
                                Expr::value(input.msg_type),
                                pg::literal("system"),
                            ])),
                        ),
                        (
                            MessageColumn::Payload,
                            SimpleExpr::from(Func::coalesce([
                                Expr::value(input.payload),
                                pg::literal("{}"),
                            ])),
                        ),
                    ],
                )
                .returning_all(),
            )
            .one(&state.db.pool)
            .await?;
            state.bus.publish(&state, &row).await;
            Ok(Json(row))
        })
        .await
        .map_err(|_| AppError::Internal)?
}
/// 向指定用户投递一条消息。
#[utoipa::path(
    post,
    path = "/message/send/{userId}",
    tag = "messages",
    operation_id = "messages_send",
    params(("userId" = Uuid, Path)),
    request_body = SendMessage,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Message)),
    extensions(("x-rbac" = json!({"group":"system.messages","name":"发送定向消息","legacy":"system.message.send"})))
)]
async fn send(
    State(state): State<AppState>,
    grants: UserPermissions,
    ApiPath(id): ApiPath<Uuid>,
    ValidatedJson(input): ValidatedJson<SendMessage>,
) -> Api<Message> {
    deliver(&state, grants, Some(id), input).await
}
/// 保存并向全部订阅者广播消息。
#[utoipa::path(
    post,
    path = "/message/broadcast",
    tag = "messages",
    operation_id = "messages_broadcast",
    request_body = SendMessage,
    security(("bearerAuth" = [])),
    responses((status = 200, body = Message)),
    extensions(("x-rbac" = json!({"group":"system.messages","name":"发送广播消息","legacy":"system.message.send"})))
)]
async fn broadcast(
    State(state): State<AppState>,
    grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<SendMessage>,
) -> Api<Message> {
    deliver(&state, grants, None, input).await
}
/// 所有收件箱查询都按当前用户关联广播回执。收件人为 NULL 的广播对每个账号可见。
fn mailbox(user: Uuid) -> sea_orm::sea_query::SelectStatement {
    use message_reads::Column as R;
    use messages_table::Column as M;
    let recipient = Expr::col((messages_table::Entity, M::UserId));
    Query::select()
        .from(messages_table::Entity)
        .left_join(
            message_reads::Entity,
            Expr::col((messages_table::Entity, M::Id))
                .equals((message_reads::Entity, R::MessageId))
                .and(Expr::col((message_reads::Entity, R::UserId)).eq(user)),
        )
        .and_where(Expr::col((messages_table::Entity, M::DeletedAt)).is_null())
        .and_where(recipient.clone().eq(user).or(recipient.is_null()))
        .to_owned()
}

/// 已读时间优先取定向消息自身的记录，广播采用当前用户的回执时间。
fn message_list(user: Uuid) -> sea_orm::sea_query::SelectStatement {
    use messages_table::Column as M;
    let mut q = mailbox(user);
    let receipt = Expr::col(ReceiptColumn::ReadAt.as_column_ref());
    q.columns(
        [
            M::Id,
            M::UserId,
            M::Title,
            M::Content,
            M::MsgType,
            M::Payload,
            M::CreatedAt,
        ]
        .map(|column| (messages_table::Entity, column)),
    )
    .expr_as(
        Expr::col((messages_table::Entity, M::IsRead)).or(receipt.clone().is_not_null()),
        M::IsRead,
    )
    .expr_as(
        Func::coalesce([
            SimpleExpr::from(Expr::col((messages_table::Entity, M::ReadAt))),
            receipt.into(),
        ]),
        M::ReadAt,
    )
    .order_by((messages_table::Entity, M::CreatedAt), Order::Desc)
    .order_by((messages_table::Entity, M::Id), Order::Desc);
    q
}

/// 分页列出本人收到的定向消息与广播消息，结合个人回执计算已读状态。
#[utoipa::path(
    get,
    path = "/message/list",
    tag = "messages",
    operation_id = "messages_list",
    params(Paging),
    security(("bearerAuth" = [])),
    responses((status = 200, body = PageResponse<Message>)),
    extensions(("x-access" = json!("self-service")))
)]
async fn list(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Api<PageResponse<Message>> {
    pg::page(&state, &paging, message_list(claims.sub)).await
}
/// 查询本人可见的最新消息，空收件箱返回空值。
#[utoipa::path(
    get,
    path = "/message/latest",
    tag = "messages",
    operation_id = "messages_latest",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Option<Message>)),
    extensions(("x-access" = json!("self-service")))
)]
async fn latest(State(state): State<AppState>, AuthUser(claims): AuthUser) -> Api<Option<Message>> {
    Ok(Json(
        pg::build(message_list(claims.sub).limit(1))
            .optional(&state.db.pool)
            .await?,
    ))
}
/// 当前账号收件箱中的未读条数。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Unread {
    unread: i64,
}
/// 统计定向消息和广播消息中本人尚未阅读的数量。
#[utoipa::path(
    get,
    path = "/message/unread",
    tag = "messages",
    operation_id = "messages_unread",
    security(("bearerAuth" = [])),
    responses((status = 200, body = Unread)),
    extensions(("x-access" = json!("self-service")))
)]
async fn unread(State(state): State<AppState>, AuthUser(claims): AuthUser) -> Api<Unread> {
    let unread = pg::build(
        mailbox(claims.sub)
            .expr(Expr::col(Asterisk).count())
            .and_where(Expr::col(MessageColumn::IsRead.as_column_ref()).not())
            .and_where(Expr::col(ReceiptColumn::ReadAt.as_column_ref()).is_null()),
    )
    .scalar(&state.db.pool)
    .await?;
    Ok(Json(Unread { unread }))
}
/// 标记本人可见的消息为已读，广播消息使用个人回执以免影响其他用户。
#[utoipa::path(
    post,
    path = "/message/read/{id}",
    tag = "messages",
    operation_id = "messages_read",
    params(("id" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, description = "标记已读完成")),
    extensions(("x-access" = json!("self-service")))
)]
async fn read(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.db.pool.begin().await?;
    let recipient: Option<Uuid> = pg::build(
        Query::select()
            .column(MessageColumn::UserId)
            .from(messages_table::Entity)
            .and_where(Expr::col(MessageColumn::Id).eq(id))
            .and_where(Expr::col(MessageColumn::DeletedAt).is_null())
            .and_where(
                Expr::col(MessageColumn::UserId)
                    .eq(claims.sub)
                    .or(Expr::col(MessageColumn::UserId).is_null()),
            ),
    )
    .scalar(&mut *tx)
    .await?;
    if recipient.is_some() {
        pg::build(
            Query::update()
                .table(messages_table::Entity)
                .value(MessageColumn::IsRead, Expr::value(true))
                .value(
                    MessageColumn::ReadAt,
                    Func::coalesce([
                        SimpleExpr::from(Expr::col(MessageColumn::ReadAt)),
                        SimpleExpr::from(Expr::current_timestamp()),
                    ]),
                )
                .and_where(Expr::col(MessageColumn::Id).eq(id))
                .and_where(Expr::col(MessageColumn::IsRead).not()),
        )
        .execute(&mut *tx)
        .await?;
    } else {
        pg::build(
            pg::insert(
                message_reads::Entity,
                [
                    (ReceiptColumn::MessageId, Expr::value(id)),
                    (ReceiptColumn::UserId, Expr::value(claims.sub)),
                ],
            )
            .on_conflict(OnConflict::new().do_nothing().to_owned()),
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::OK)
}
/// 订阅本人或超管指定的收件箱。等待超时和投递前重查会话，广播接收落后时提示客户端重新同步。
#[utoipa::path(
    get,
    path = "/message/subscribe/{userId}",
    tag = "messages",
    operation_id = "messages_subscribe",
    params(("userId" = Uuid, Path)),
    security(("bearerAuth" = [])),
    responses((status = 200, content_type = "text/event-stream", description = "实时消息")),
    extensions(("x-access" = json!("self-service")))
)]
async fn subscribe(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AppError> {
    if id != claims.sub
        && !UserPermissions::for_user(&state, claims.sub)
            .await?
            .is_super_admin
    {
        return Err(AppError::Forbidden);
    }
    let mut rx = state.events.subscribe();
    let mut notices = state.bus.subscribe_notices();
    let stream = async_stream::stream! {
        let period=Duration::from_secs(15);
        let mut verify=tokio::time::interval_at(tokio::time::Instant::now()+period,period);
        verify.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // 独立定时器保证即使别人的消息持续到达，也会定期核验会话。
            let (message,resync)=tokio::select! {
                biased;
                _=state.shutdown.cancelled()=>break,
                _=verify.tick()=>(None,false),
                received=notices.recv()=>{
                    if matches!(received,Err(RecvError::Closed)){break;}
                    (None,true)
                },
                received=rx.recv()=>match received {
                    Ok(m) if m.user_id.is_none() || m.user_id==Some(id)=>(Some(m),false),
                    Ok(_)=>continue,
                    Err(RecvError::Lagged(_))=>(None,true),
                    Err(RecvError::Closed)=>break,
                }
            };
            if Utc::now().timestamp() as u64>=claims.exp || session::authenticate(&state,&claims).await.is_err(){break;}
            // 订阅他人收件箱的超管可能已被撤权，投递前和空闲时均复核身份。
            if id != claims.sub && !UserPermissions::for_user(&state, claims.sub).await.is_ok_and(|g| g.is_super_admin) {break;}
            if resync {yield Ok(Event::default().event("resync").data("reload"));}
            if let Some(message)=message && let Ok(event)=Event::default().event("message").id(message.id.to_string()).json_data(&message){
                yield Ok(event);
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// 挂载 `/message` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(send))
        .routes(routes!(broadcast))
        .routes(routes!(list))
        .routes(routes!(latest))
        .routes(routes!(unread))
        .routes(routes!(read))
        .routes(routes!(subscribe))
}
