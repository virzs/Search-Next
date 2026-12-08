//! 各业务 crate 共用的配置、标识、错误和认证原语。进程入口负责初始化日志，业务模块通过同一入口生成主键。

pub mod config;
pub mod error;
pub mod security;

use tracing_subscriber::EnvFilter;
use uuid::Uuid;

/// 生成 UUIDv7。时间戳参与排序，同一进程内连续生成的标识保持单调，跨节点的事务顺序仍由数据库决定。
pub fn new_id() -> Uuid {
    Uuid::now_v7()
}

/// 安装进程级 JSON 日志订阅器，优先使用 `RUST_LOG` 的过滤规则，无法解析时采用 info。
pub fn init_tracing() {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
}

#[cfg(test)]
mod tests {
    #[test]
    fn consecutive_ids_are_monotonic_v7() {
        let mut previous = super::new_id();
        for _ in 0..1024 {
            let id = super::new_id();
            assert_eq!(id.get_version_num(), 7);
            assert!(id > previous);
            previous = id;
        }
    }
}
