//! 规定网站、分类、标签及合集的数据库投影和可写字段。网站标签和手工合集成员以中间表为准。

use crate::modules::tabs::prelude::*;

/// 网站分类记录，父级关系用可空的 UUID 表示。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteClassify {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub parent_id: Option<Uuid>,
    pub sort_order: i32,
    pub enabled: bool,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for WebsiteClassify {
    type Entity = sn_db::entities::website_classifies::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "website_classifies";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "icon",
        "parent_id",
        "sort_order",
        "enabled",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[
        ("parent_id", "website_classifies"),
        ("created_by", "users"),
        ("updated_by", "users"),
    ];
    const SORT_BY_POSITION: bool = true;
}
/// 写入分类时可选择修改的字段，父级支持显式清空。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebsiteClassifyInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub icon: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub parent_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// 可用于筛选网站的标签，名称唯一性约束作用于活跃记录。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteTag {
    pub id: Uuid,
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
    pub enabled: bool,
    pub sort_order: i32,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for WebsiteTag {
    type Entity = sn_db::entities::website_tags::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "website_tags";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "color",
        "description",
        "enabled",
        "sort_order",
        "created_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[("created_by", "users")];
    const SORT_BY_POSITION: bool = true;
}
/// 标签的名称、颜色、说明与展示状态等可写字段。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebsiteTagInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub color: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
}

/// 网站目录记录，包含公开状态、所有者、点击量及关联标签 ID。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Website {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub theme_color: Option<String>,
    pub classify_id: Option<Uuid>,
    pub enabled: bool,
    pub is_public: bool,
    pub click_count: i64,
    pub sort_order: i32,
    pub owner_user_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub tag_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for Website {
    type Entity = sn_db::entities::websites::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "websites";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "url",
        "description",
        "icon",
        "theme_color",
        "classify_id",
        "enabled",
        "is_public",
        "click_count",
        "sort_order",
        "owner_user_id",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name", "url"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] = &[
        ("classify_id", "website_classifies"),
        ("owner_user_id", "users"),
        ("created_by", "users"),
        ("updated_by", "users"),
    ];
    fn project(
        q: &mut sea_orm::sea_query::SelectStatement,
    ) -> &mut sea_orm::sea_query::SelectStatement {
        use sea_orm::sea_query::*;
        use sn_db::entities::{website_tag_links, website_tags, websites as websites_table};
        q.column((websites_table::Entity, Asterisk)).expr_as(
            crate::modules::query::array_subquery(
                Query::select()
                    .column((website_tag_links::Entity, website_tag_links::Column::TagId))
                    .from(website_tag_links::Entity)
                    .join(
                        JoinType::InnerJoin,
                        website_tags::Entity,
                        Expr::col((website_tags::Entity, website_tags::Column::Id)).eq(Expr::col(
                            (website_tag_links::Entity, website_tag_links::Column::TagId),
                        )),
                    )
                    .and_where(
                        Expr::col((
                            website_tag_links::Entity,
                            website_tag_links::Column::WebsiteId,
                        ))
                        .eq(Expr::col((
                            websites_table::Entity,
                            websites_table::Column::Id,
                        ))),
                    )
                    .and_where(
                        Expr::col((website_tags::Entity, website_tags::Column::DeletedAt))
                            .is_null(),
                    )
                    .order_by(
                        (website_tags::Entity, website_tags::Column::SortOrder),
                        Order::Asc,
                    )
                    .order_by((website_tags::Entity, website_tags::Column::Id), Order::Asc)
                    .to_owned(),
            ),
            Alias::new("tag_ids"),
        )
    }
    const SORT_BY_POSITION: bool = true;
}
/// 网站写入输入，可同时更新分类引用与标签关联集合。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebsiteInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub icon: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub theme_color: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub classify_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_public: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_ids: Option<Vec<Uuid>>,
}

/// 网站合集的公开状态、动态规则和手工成员 ID。
#[derive(Clone, Debug, Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteCollection {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub mode: String,
    pub filter_rules: Value,
    pub enabled: bool,
    pub is_public: bool,
    pub sort_order: i32,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub item_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Record for WebsiteCollection {
    type Entity = sn_db::entities::website_collections::Entity;
    fn id(&self) -> Uuid {
        self.id
    }
    const TABLE: &'static str = "website_collections";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "description",
        "mode",
        "filter_rules",
        "enabled",
        "is_public",
        "sort_order",
        "created_by",
        "updated_by",
    ];
    const REQUIRED: &'static [&'static str] = &["name"];
    const FOREIGN_KEYS: &'static [(&'static str, &'static str)] =
        &[("created_by", "users"), ("updated_by", "users")];
    fn project(
        q: &mut sea_orm::sea_query::SelectStatement,
    ) -> &mut sea_orm::sea_query::SelectStatement {
        use sea_orm::sea_query::*;
        use sn_db::entities::{
            website_collection_items, website_collections, websites as websites_table,
        };
        q.column((website_collections::Entity, Asterisk)).expr_as(
            crate::modules::query::array_subquery(
                Query::select()
                    .column((
                        website_collection_items::Entity,
                        website_collection_items::Column::WebsiteId,
                    ))
                    .from(website_collection_items::Entity)
                    .join(
                        JoinType::InnerJoin,
                        websites_table::Entity,
                        Expr::col((websites_table::Entity, websites_table::Column::Id)).eq(
                            Expr::col((
                                website_collection_items::Entity,
                                website_collection_items::Column::WebsiteId,
                            )),
                        ),
                    )
                    .and_where(
                        Expr::col((
                            website_collection_items::Entity,
                            website_collection_items::Column::CollectionId,
                        ))
                        .eq(Expr::col((
                            website_collections::Entity,
                            website_collections::Column::Id,
                        ))),
                    )
                    .and_where(
                        Expr::col((websites_table::Entity, websites_table::Column::DeletedAt))
                            .is_null(),
                    )
                    .order_by(
                        (
                            website_collection_items::Entity,
                            website_collection_items::Column::SortOrder,
                        ),
                        Order::Asc,
                    )
                    .order_by(
                        (
                            website_collection_items::Entity,
                            website_collection_items::Column::WebsiteId,
                        ),
                        Order::Asc,
                    )
                    .to_owned(),
            ),
            Alias::new("item_ids"),
        )
    }
    const SORT_BY_POSITION: bool = true;
}
/// 合集管理可写字段，模式决定读取成员时采用规则还是手工顺序。
#[derive(Default, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebsiteCollectionInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_rules: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_public: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_ids: Option<Vec<Uuid>>,
}
