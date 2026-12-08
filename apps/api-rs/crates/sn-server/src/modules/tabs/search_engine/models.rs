//! 定义搜索引擎模板的投影、排序与写入字段，供查询、启停和版本化导入导出共用。

use crate::modules::tabs::prelude::*;

/// 搜索与建议地址模板，包含客户端使用的 JSONP 配置。
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchEngine {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub search_url: String,
    pub suggest_url: Option<String>,
    pub jsonp_code: String,
    pub is_enabled: bool,
    pub icon: Option<String>,
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for SearchEngine {
    type Entity = sn_db::entities::search_engines::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "search_engines";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "search_url",
        "suggest_url",
        "jsonp_code",
        "is_enabled",
        "icon",
        "sort_order",
    ];
    const REQUIRED: &'static [&'static str] = &["name", "search_url"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[];
    const SORT_BY_POSITION: bool = true;
}
/// 用于创建和更新引擎的模板及展示字段。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchEngineInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub suggest_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jsonp_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_enabled: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub icon: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}
