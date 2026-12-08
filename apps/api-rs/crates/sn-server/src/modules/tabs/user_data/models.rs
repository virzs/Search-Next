//! 定义用户桌面备份的数据库投影，快照正文与计量信息保存在同一条记录中。

use crate::modules::tabs::prelude::*;

/// 属于指定用户的一版快照，记录原始负载、计量结果、应用摘要与同步时间。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub payload: Value,
    pub byte_size: i64,
    pub item_count: i32,
    pub plugin_summary: Value,
    pub last_synced_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for Backup {
    type Entity = sn_db::entities::user_data_syncs::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    /// 与写入时的最新版本判定使用同一顺序，避免并发事务的开始时间影响列表首项。
    fn order(q: &mut sea_orm::sea_query::SelectStatement) {
        use sn_db::entities::user_data_syncs::Column as C;
        q.order_by(C::LastSyncedAt, Order::Desc)
            .order_by(C::Id, Order::Desc);
    }
    const TABLE: &'static str = "user_data_syncs";
    const COLUMNS: &'static [&'static str] = &[
        "user_id",
        "name",
        "payload",
        "byte_size",
        "item_count",
        "plugin_summary",
        "last_synced_at",
    ];
    const REQUIRED: &'static [&'static str] = &["user_id", "name", "payload"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[("user_id", "users")];
}
