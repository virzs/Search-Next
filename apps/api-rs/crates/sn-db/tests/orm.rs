//! 在独立 PostgreSQL schema 中核对迁移、实体映射和连接池行为，测试后清理全部数据。

#[path = "orm/catalog.rs"]
mod catalog;

use anyhow::Result;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, ModelTrait, QueryFilter, QueryOrder, Set, SqlErr,
};
use serde_json::json;
use sn_core::new_id;
use sn_db::entities::{
    oauth_providers as providers, permissions, system_settings as settings,
    user_oauth_identities as identities, users,
};
use sn_db::orm::{SoftDeleteEntity, paginate};
use sn_db::{Database, PageQuery};
use sqlx::{Connection, PgConnection, types::chrono::Utc};
use std::future::Future;
use url::Url;

/// 同一 schema 中的所有连接都使用相同 search_path，场景断言失败时也会回收 schema。
async fn isolated<F>(scenario: impl FnOnce(Database) -> F + Send + 'static) -> Result<()>
where
    F: Future<Output = Result<()>> + Send + 'static,
{
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@127.0.0.1:5432/search_next".into());
    // 用独立的单连接管理测试 schema，场景内的 SQLx 与 SeaORM 始终只有一个池。
    let mut control = PgConnection::connect(&url).await?;
    let mut scoped = Url::parse(&url)?;
    let schema = format!("sn_orm_test_{}", new_id().simple());
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&mut control)
        .await?;
    let outcome = tokio::spawn(async move {
        let db = Database::new(scoped.as_str(), true)?;
        assert_eq!(db.pool.size(), 0);
        db.initialize().await?;
        scenario(db).await
    })
    .await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&mut control)
        .await?;
    outcome??;
    Ok(())
}

/// 从 ORM 创建设置，从 SQLx 读取；分页、软删除和事务回滚均沿用这一连接池。
#[tokio::test]
async fn settings_share_the_pool_and_respect_page_and_transaction_boundaries() -> Result<()> {
    isolated(async |db| {
        let orm = db.orm();
        // options() 引用池内部的同一份配置；两个参数相同但独立创建的池不会通过此断言。
        assert!(std::ptr::eq(
            db.pool.options(),
            orm.get_postgres_connection_pool().options()
        ));
        db.initialize().await?;
        // 独立数据库工具不掌握服务端 OpenAPI，单独初始化不会清除权限或重建旧目录。
        assert_eq!(permissions::Entity::active().all(orm).await?.len(), 0);

        for key in ["orm-a", "orm-b", "orm-c"] {
            settings::ActiveModel {
                id: Set(new_id()),
                key: Set(key.into()),
                value: Set(json!({"key":key})),
                ..Default::default()
            }
            .insert(orm)
            .await?;
        }
        let query = || {
            settings::Entity::active()
                .filter(settings::Column::Key.starts_with("orm-"))
                .order_by_asc(settings::Column::Key)
        };
        let page = paginate(
            query(),
            orm,
            &PageQuery {
                page: 2,
                page_size: 1,
            },
        )
        .await?;
        assert_eq!((page.page, page.page_size, page.total), (2, 1, 3));
        assert_eq!(page.data[0].key, "orm-b");
        let page = paginate(
            query(),
            orm,
            &PageQuery {
                page: 0,
                page_size: 500,
            },
        )
        .await?;
        assert_eq!((page.page, page.page_size, page.data.len()), (1, 100, 3));
        let mut row: settings::ActiveModel = page.data[0].clone().into();
        row.value = Set(json!(42));
        let saved = row.update(orm).await?;
        let raw: serde_json::Value =
            sqlx::query_scalar("SELECT value FROM system_settings WHERE id=$1")
                .bind(saved.id)
                .fetch_one(&db.pool)
                .await?;
        assert_eq!(raw, json!(42));

        let tx = db.begin_orm_tx().await?;
        let mut row: settings::ActiveModel = saved.clone().into();
        row.deleted_at = Set(Some(Utc::now().fixed_offset()));
        row.update(&tx).await?;
        assert_eq!(
            paginate(query(), &tx, &PageQuery::default()).await?.total,
            2
        );
        assert_eq!(
            settings::Entity::deleted().one(&tx).await?.unwrap().id,
            saved.id
        );
        tx.rollback().await?;
        assert_eq!(
            paginate(query(), orm, &PageQuery::default()).await?.total,
            3
        );
        saved.delete(orm).await?;
        assert_eq!(
            paginate(query(), orm, &PageQuery::default()).await?.total,
            2
        );
        db.pool.close().await;
        assert!(orm.get_postgres_connection_pool().is_closed());
        Ok(())
    })
    .await
}

/// 创建仅有必要字段的提供商，布尔值、数组和 JSON 使用数据库默认值。
fn provider(code: &str) -> providers::ActiveModel {
    providers::ActiveModel {
        id: Set(new_id()),
        code: Set(code.into()),
        display_name: Set("测试提供商".into()),
        protocol: Set("oidc".into()),
        client_id: Set("test-app".into()),
        ..Default::default()
    }
}

/// 绑定的提供商编码独立保留，便于外键置空后查询历史来源。
fn identity(
    user: uuid::Uuid,
    provider: uuid::Uuid,
    code: &str,
    subject: &str,
) -> identities::ActiveModel {
    identities::ActiveModel {
        id: Set(new_id()),
        user_id: Set(user),
        provider_id: Set(Some(provider)),
        provider_code: Set(code.into()),
        provider_subject: Set(subject.into()),
        ..Default::default()
    }
}

/// 验证 OAuth 表的默认值、两类唯一性、软删除后的重绑及外键的物理删除策略。
#[tokio::test]
async fn oauth_rows_obey_constraints_and_preserve_binding_history() -> Result<()> {
    isolated(async |db| {
        let orm = db.orm();
        let alice = users::ActiveModel {
            id: Set(new_id()),
            username: Set("alice".into()),
            email: Set("alice@example.test".into()),
            ..Default::default()
        }
        .insert(orm)
        .await?;
        let bob = users::ActiveModel {
            id: Set(new_id()),
            username: Set("bob".into()),
            email: Set("bob@example.test".into()),
            ..Default::default()
        }
        .insert(orm)
        .await?;
        assert!(alice.password_hash.is_none());
        // 数据库约束也保护绕过请求校验、直接通过 Entity 写入的调用方。
        for invalid in [
            provider("  "),
            providers::ActiveModel {
                protocol: Set("saml".into()),
                ..provider("other")
            },
            providers::ActiveModel {
                display_name: Set("  ".into()),
                ..provider("empty-name")
            },
            providers::ActiveModel {
                client_id: Set("".into()),
                ..provider("empty-client")
            },
        ] {
            assert!(invalid.insert(orm).await.is_err());
        }
        let original = provider("School").insert(orm).await?;
        assert!(original.pkce_enabled && original.auto_register && !original.enabled);
        assert!(original.scopes.is_empty());
        assert_eq!(original.extra_config, json!({}));
        let duplicate = provider("school").insert(orm).await.unwrap_err();
        assert!(matches!(
            duplicate.sql_err(),
            Some(SqlErr::UniqueConstraintViolation(_))
        ));
        let mut edited: providers::ActiveModel = original.clone().into();
        edited.scopes = Set(vec!["openid".into(), "profile".into()]);
        let saved = edited.update(orm).await?;
        assert!(saved.updated_at > original.updated_at);
        assert_eq!(saved.scopes, ["openid", "profile"]);
        for (code, subject) in [(" ", "valid"), ("School", " ")] {
            assert!(
                identity(alice.id, saved.id, code, subject)
                    .insert(orm)
                    .await
                    .is_err()
            );
        }
        let binding = identity(alice.id, saved.id, "School", "Subject-1")
            .insert(orm)
            .await?;
        assert_eq!(
            binding
                .find_related(providers::Entity)
                .one(orm)
                .await?
                .unwrap()
                .id,
            saved.id
        );
        assert_eq!(
            binding
                .find_related(users::Entity)
                .one(orm)
                .await?
                .unwrap()
                .id,
            alice.id
        );
        for conflicting in [
            identity(bob.id, saved.id, "school", "Subject-1"),
            identity(alice.id, saved.id, "SCHOOL", "different"),
        ] {
            assert!(matches!(
                conflicting.insert(orm).await.unwrap_err().sql_err(),
                Some(SqlErr::UniqueConstraintViolation(_))
            ));
        }
        let tx = db.begin_orm_tx().await?;
        let mut p: providers::ActiveModel = saved.clone().into();
        p.enabled = Set(true);
        p.update(&tx).await?;
        let mut i: identities::ActiveModel = binding.clone().into();
        i.raw_profile = Set(json!({"seen":true}));
        i.update(&tx).await?;
        tx.rollback().await?;
        assert!(
            !providers::Entity::find_by_id(saved.id)
                .one(orm)
                .await?
                .unwrap()
                .enabled
        );
        assert_eq!(
            identities::Entity::find_by_id(binding.id)
                .one(orm)
                .await?
                .unwrap()
                .raw_profile,
            json!({})
        );

        let mut old: identities::ActiveModel = binding.clone().into();
        old.deleted_at = Set(Some(Utc::now().fixed_offset()));
        old.update(orm).await?;
        let current = identity(alice.id, saved.id, "school", "Subject-1")
            .insert(orm)
            .await?;
        assert_eq!(
            identities::Entity::active().one(orm).await?.unwrap().id,
            current.id
        );
        assert_eq!(
            identities::Entity::deleted().one(orm).await?.unwrap().id,
            binding.id
        );
        let mut old: providers::ActiveModel = saved.clone().into();
        old.deleted_at = Set(Some(Utc::now().fixed_offset()));
        old.update(orm).await?;
        let replacement = provider("school").insert(orm).await?;
        assert_eq!(
            providers::Entity::active().one(orm).await?.unwrap().id,
            replacement.id
        );
        saved.delete(orm).await?;
        let historical = identities::Entity::find_by_id(current.id)
            .one(orm)
            .await?
            .unwrap();
        assert_eq!(historical.provider_id, None);
        assert_eq!(historical.provider_code, "school");
        historical.delete(orm).await?;
        alice.delete(orm).await?;
        assert!(
            identities::Entity::find_by_id(binding.id)
                .one(orm)
                .await?
                .is_none()
        );
        Ok(())
    })
    .await
}
