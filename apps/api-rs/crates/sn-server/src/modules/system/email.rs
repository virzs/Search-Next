//! 通过 lettre 异步投递站点邮件，注册验证码和受权限保护的发信接口共用 SMTP 配置。

use crate::{
    AppState,
    extractors::{UserPermissions, ValidatedJson},
    modules::bad,
};
use axum::{extract::State, http::StatusCode};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
};
use serde::Deserialize;
use sn_core::error::AppError;
use std::time::Duration;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use validator::Validate;

/// 校验 SMTP 和邮箱地址，根据端口选择 TLS 方式并限制网络等待时间。
pub async fn deliver(
    state: &AppState,
    to: &str,
    subject: &str,
    content: &str,
) -> Result<(), AppError> {
    let cfg = &state.config;
    let host = cfg
        .smtp_host
        .as_deref()
        .ok_or_else(|| AppError::Unavailable("尚未配置 SMTP 服务".into()))?;
    let from = cfg
        .smtp_from
        .as_ref()
        .ok_or_else(|| bad("请配置 SMTP_FROM"))?
        .parse()
        .map_err(|_| bad("发件地址格式有误"))?;
    let mail = Message::builder()
        .from(from)
        .to(to.parse().map_err(|_| bad("收件地址格式有误"))?)
        .subject(subject)
        .body(content.to_owned())
        .map_err(|_| bad("邮件内容格式有误"))?;
    let builder = if cfg.smtp_port == 465 {
        AsyncSmtpTransport::<Tokio1Executor>::relay(host)
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
    };
    let mut transport = builder
        .map_err(|_| bad("SMTP 主机配置有误"))?
        .port(cfg.smtp_port)
        .timeout(Some(Duration::from_secs(8)));
    match (&cfg.smtp_username, &cfg.smtp_password) {
        (Some(user), Some(pass)) => {
            transport = transport.credentials(Credentials::new(user.clone(), pass.clone()))
        }
        (None, None) => {}
        _ => return Err(bad("SMTP 用户名和密码须同时配置")),
    }
    transport
        .build()
        .send(mail)
        .await
        .map_err(|_| AppError::Unavailable("SMTP 投递失败".into()))?;
    Ok(())
}
/// 后台发信接口的收件地址、主题与正文。
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Email {
    #[validate(email)]
    to: String,
    #[validate(length(min = 1, max = 200))]
    subject: String,
    #[validate(length(min = 1, max = 100000))]
    content: String,
}
/// 使用站点配置的 SMTP 服务向指定收件人发信。
#[utoipa::path(
    post,
    path = "/system/email/send",
    tag = "email",
    operation_id = "email_send",
    request_body = Email,
    security(("bearerAuth" = [])),
    responses((status = 204, description = "完成")),
    extensions(("x-rbac" = json!({"group":"system.messages","name":"发送系统邮件","legacy":"system.email.send"})))
)]
async fn send(
    State(state): State<AppState>,
    _grants: UserPermissions,
    ValidatedJson(input): ValidatedJson<Email>,
) -> Result<StatusCode, AppError> {
    deliver(&state, &input.to, &input.subject, &input.content).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 挂载 `/system/email/send` 下的业务操作，并将这些操作合入服务端 OpenAPI。
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(send))
}
