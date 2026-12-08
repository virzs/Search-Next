//! 维护搜索提供商的连接与协议配置，管理视图和对外提供商摘要由不同的类型承担。

use crate::modules::tabs::prelude::*;

/// 服务端搜索提供商配置，包含构造实际请求所需的参数、默认状态与用量。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchProvider {
    pub id: Uuid,
    pub name: String,
    pub display_name: String,
    pub provider_type: String,
    pub base_url: Option<String>,
    pub config: Value,
    pub enabled: bool,
    pub is_default: bool,
    pub usage_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for SearchProvider {
    type Entity = sn_db::entities::search_providers::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "search_providers";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "display_name",
        "provider_type",
        "base_url",
        "config",
        "enabled",
        "is_default",
        "usage_count",
    ];
    const REQUIRED: &'static [&'static str] = &["name", "display_name", "provider_type"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[];
}
/// 可写的提供商身份、连接及协议字段，切换默认项时还须协调其他记录。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchProviderInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_type: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub base_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
}
