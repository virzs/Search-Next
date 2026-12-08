//! 模型预设的输入与数据库投影。
use super::prelude::*;
use crate::modules::records::{Record, present};
/// 可复用的提示词与生成参数，供 Playground 或业务请求选取。
#[derive(Clone, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub id: Uuid,
    pub name: String,
    pub system_prompt: String,
    pub user_prompt: Option<String>,
    pub temperature: f64,
    pub max_tokens: i32,
    pub max_context: i32,
    pub stream: bool,
    pub config: Value,
    pub enabled: bool,
    pub description: String,
    pub tags: Vec<String>,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for Preset {
    type Entity = sn_db::entities::ai_presets::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "ai_presets";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "system_prompt",
        "user_prompt",
        "temperature",
        "max_tokens",
        "max_context",
        "stream",
        "config",
        "enabled",
        "description",
        "tags",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name", "system_prompt"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[];
}
/// 可写入的预设字段，包括上下文条数与输出 token 上限。
#[derive(Default, Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresetInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub user_prompt: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}
