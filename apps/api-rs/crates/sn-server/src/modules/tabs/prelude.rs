//! 为 Tabs 子模块提供共用的请求提取器、权限码、事务、记录映射和 OpenAPI 路由类型。

pub(super) use super::store::{self, Record, Search, Switch, present};
pub(super) use crate::{
    AppState,
    extractors::{ApiPath, ApiQuery, UserPermissions, ValidatedJson},
    modules::{Api, Paging, Tx, bad},
};
pub(super) use axum::{Json, extract::State, http::StatusCode};
pub(super) use chrono::{DateTime, Utc};
pub(super) use serde::{Deserialize, Serialize};
pub(super) use serde_json::{Value, json};
pub(super) use sn_core::{error::AppError, new_id};
pub(super) use sn_db::PageResponse;
pub(super) use utoipa::{IntoParams, ToSchema};
pub(super) use utoipa_axum::{router::OpenApiRouter, routes};
pub(super) use uuid::Uuid;
pub(super) use validator::Validate;

pub(super) use sea_orm::sea_query::{Alias, Condition, Expr, Order};
