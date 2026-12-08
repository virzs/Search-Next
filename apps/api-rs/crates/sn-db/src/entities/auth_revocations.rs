//! 访问令牌的持久撤销记录，仅保存随机标识和失效时间。
use sea_orm::entity::prelude::*;

/// Redis 黑名单不可读时，使用此记录判断令牌是否已登出。
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "auth_revocations")]
pub struct Model {
    /// 已登出访问令牌的 UUIDv7 标识。
    #[sea_orm(primary_key, auto_increment = false)]
    pub jti: Uuid,
    /// 令牌过期后即可清理撤销记录。
    pub expires_at: DateTimeWithTimeZone,
}

/// 撤销记录独立于用户资料，在令牌过期后回收。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}
