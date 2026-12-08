//! 进程入口加载配置、初始化依赖并监听 HTTP。关闭监听后等待已跟踪的 AI 请求完成结算。

use std::net::SocketAddr;

use anyhow::Result;
use sn_core::{config::AppConfig, init_tracing};
use sn_server::{AppState, app};

/// 初始化共享状态并启动带对端地址信息的 HTTP 服务。关闭时停止资源清理并等待剩余 AI 任务。
#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::load()?;
    init_tracing();
    if config.uses_development_secret() {
        tracing::warn!("Using the public development JWT_SECRET");
    }
    let state = AppState::new(config)?;
    let serving = async {
        tokio::select! {
            biased;
            _=state.shutdown.cancelled()=>return Ok(()),
            result=state.initialize()=>result?,
        }

        if state.shutdown.is_cancelled() {
            return Ok(());
        }
        let listener =
            tokio::net::TcpListener::bind((state.config.host.as_str(), state.config.port)).await?;
        tracing::info!(address=%listener.local_addr()?,"API listening");
        let _cleanup = sn_server::modules::resource::cleanup::start(state.clone());
        axum::serve(
            listener,
            app(state.clone()).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(state.shutdown.clone().cancelled_owned())
        .await?;
        Ok::<(), anyhow::Error>(())
    };
    tokio::pin!(serving);
    // 初始化期间也接收停服信号，避免刚收到 SIGTERM 又开始监听。
    let result = tokio::select! {
        biased;
        _=shutdown_signal()=>{state.shutdown.cancel(); serving.await}
        result=&mut serving=>result,
    };
    state.drain().await;
    state.db.pool.close().await;
    result?;
    Ok(())
}

/// 等待 Ctrl-C，在 Unix 系统上也响应 SIGTERM，以触发平滑关闭。
async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _=tokio::signal::ctrl_c()=>{},_=term.recv()=>{} }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
