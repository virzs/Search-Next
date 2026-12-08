//! 用 PostgreSQL 系统目录核对实体元数据，防止新增表、可空列或复合主键在重新生成时遗漏。

use super::isolated;
use anyhow::Result;
use sea_orm::{
    ColumnTrait, ColumnType, EntityTrait, IdenStatic, Iterable, PrimaryKeyToColumn, PrimaryKeyTrait,
};
use sn_db::entities::*;
use std::collections::BTreeMap;

/// 对照 format_type 的输出，保留 NUMERIC 精度、TIMESTAMPTZ 和 TEXT 数组的区别。
fn postgres_type(ty: &ColumnType) -> String {
    match ty {
        ColumnType::Uuid => "uuid",
        ColumnType::Integer => "integer",
        ColumnType::SmallInteger => "smallint",
        ColumnType::BigInteger => "bigint",
        ColumnType::Text => "text",
        ColumnType::TimestampWithTimeZone => "timestamp with time zone",
        ColumnType::Boolean => "boolean",
        ColumnType::JsonBinary => "jsonb",
        ColumnType::Double => "double precision",
        ColumnType::Decimal(Some((precision, scale))) => {
            return format!("numeric({precision},{scale})");
        }
        ColumnType::Array(element) => return format!("{}[]", postgres_type(element)),
        other => panic!("未登记的数据库列类型 {other:?}"),
    }
    .into()
}

/// 比较每列的可空性、主键顺序和无条件唯一约束，部分唯一索引由迁移单独维护。
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
struct Field {
    table_name: String,
    column_name: String,
    sql_type: String,
    nullable: bool,
    primary_position: Option<i32>,
    unique_column: bool,
}

/// 从派生的 Entity、Column 和 PrimaryKey 枚举读取编译进应用的映射。
fn fields<E: EntityTrait>() -> Vec<Field> {
    assert!(!E::PrimaryKey::auto_increment());
    let keys: BTreeMap<_, _> = E::PrimaryKey::iter()
        .enumerate()
        .map(|(pos, key)| (key.into_column().as_str().to_owned(), pos as i32 + 1))
        .collect();
    E::Column::iter()
        .map(|col| {
            let def = col.def();
            Field {
                table_name: E::default().table_name().to_owned(),
                column_name: col.as_str().to_owned(),
                sql_type: postgres_type(def.get_column_type()),
                nullable: def.is_null(),
                primary_position: keys.get(col.as_str()).copied(),
                unique_column: def.is_unique(),
            }
        })
        .collect()
}

/// 实际迁移中的每个业务表必须有且只有一个实体，列签名与复合主键顺序逐项相同。
#[tokio::test]
async fn every_business_table_matches_its_entity() -> Result<()> {
    isolated(async |db|{
        let actual:Vec<Field>=sqlx::query_as("
            SELECT t.relname::text AS table_name, a.attname::text AS column_name,
                   format_type(a.atttypid,a.atttypmod) AS sql_type, NOT a.attnotnull AS nullable,
                   (SELECT k.pos::int FROM pg_index i, unnest(i.indkey) WITH ORDINALITY k(num,pos)
                    WHERE i.indrelid=t.oid AND i.indisprimary AND k.num=a.attnum) AS primary_position,
                   EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid=t.oid AND i.indisunique
                     AND NOT i.indisprimary AND i.indpred IS NULL AND i.indnkeyatts=1
                     AND i.indkey[0]=a.attnum) AS unique_column
            FROM pg_class t JOIN pg_attribute a ON a.attrelid=t.oid
            WHERE t.relnamespace=current_schema()::regnamespace AND t.relkind='r'
              AND t.relname <> '_sqlx_migrations' AND a.attnum>0 AND NOT a.attisdropped
            ORDER BY t.relname COLLATE \"C\",a.attnum
        ").fetch_all(&db.pool).await?;
        macro_rules! catalog {
            ($($table:ident),+ $(,)?) => { [$(fields::<$table::Entity>()),+].concat() }
        }
        let expected=catalog!(
            admin_desktop_configs,
            ai_comfy_jobs,
            ai_model_policies,
            ai_presets,
            ai_provider_policies,
            ai_search_records,
            app_classifies,
            app_collection_items,
            app_collections,
            app_resources,
            app_version_files,
            app_versions,
            apps,
            auth_revocations,
            integral_logs,
            invitation_codes,
            invitation_redemptions,
            legal_documents,
            message_reads,
            messages,
            oauth_providers,
            permissions,
            projects,
            release_publications,
            resource_associations,
            resources,
            role_permissions,
            roles,
            search_engines,
            search_providers,
            system_notices,
            system_settings,
            theme_categories,
            theme_configs,
            user_ai_keys,
            user_config_limits,
            user_data_syncs,
            user_desktop_configs,
            user_legal_confirmations,
            user_oauth_identities,
            user_roles,
            users,
            versions,
            wallpaper_categories,
            wallpaper_collection_items,
            wallpaper_collections,
            wallpapers,
            website_classifies,
            website_collection_items,
            website_collections,
            website_tag_links,
            website_tags,
            websites,
        );
        assert_eq!(expected, actual);
        Ok(())
    }).await
}
