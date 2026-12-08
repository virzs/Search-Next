//! 在种子事务内同步由服务端 OpenAPI 提供的权限目录，保留角色关联的稳定主键。
use serde::Serialize;
use sn_core::{new_id, security::PermissionCode};
use sqlx::PgConnection;
use uuid::Uuid;

/// 受控节点与仍在线的免权限操作。目录中完全消失的接口保留失效记录供审计。
pub struct Catalog {
    pub nodes: Vec<Node>,
    pub exempt_codes: Vec<String>,
}

/// 一项模块、业务分组或接口。父级用稳定代码表示，不依赖安装实例的 UUID。
#[derive(Clone, Serialize)]
pub struct Node {
    pub code: String,
    pub name: String,
    pub description: String,
    pub parent: Option<String>,
    pub method: Option<String>,
    pub path: Option<String>,
    pub legacy: Option<String>,
    /// 首次引入该接口时，是否把它授予内置普通角色。
    pub user_default: bool,
    pub sort_order: i32,
}

impl Node {
    /// 先插入父节点，同一层的全部记录可在一条 SQL 中解析父键。
    fn depth(&self) -> u8 {
        match (&self.parent, &self.method) {
            (_, Some(_)) => 2,
            (Some(_), None) => 1,
            (None, None) => 0,
        }
    }

    /// 顶层和业务分组只组织显示，不能作为接口授权。
    pub fn group(code: &str, name: &str, parent: Option<&str>, sort_order: i32) -> Self {
        Self {
            code: code.into(),
            name: name.into(),
            description: name.into(),
            parent: parent.map(str::to_owned),
            method: None,
            path: None,
            legacy: None,
            user_default: false,
            sort_order,
        }
    }
}

/// 调用方已持有身份事务锁。只更新实际发生变化的节点，重复启动不会触发缓存刷新。
pub(crate) async fn sync(
    db: &mut PgConnection,
    catalog: &Catalog,
) -> anyhow::Result<(bool, Vec<Uuid>)> {
    let nodes = &catalog.nodes;
    let mut changed = Vec::<Uuid>::new();
    let codes: Vec<_> = nodes.iter().map(|n| n.code.as_str()).collect();
    let defaults: Vec<_> = nodes
        .iter()
        .filter(|n| n.user_default)
        .map(|n| n.code.as_str())
        .collect();
    // 在重命名、恢复或插入任何节点之前核对完整历史。手工撤权和曾下线的接口都不能触发补授。
    let first_seen: Vec<String> = sqlx::query_scalar(
        "SELECT code FROM unnest($1::text[]) AS candidate(code)
         WHERE NOT EXISTS (SELECT 1 FROM permissions p WHERE p.code = candidate.code)",
    )
    .bind(&defaults)
    .fetch_all(&mut *db)
    .await?;
    // 手工权限以前允许使用任意字符串，不能把碰巧同名的手工授权升级为后台接口授权。
    changed.extend(sqlx::query_scalar::<_, Uuid>(
        "UPDATE permissions SET code='legacy-manual:' || id::text WHERE deleted_at IS NULL AND source='manual' AND code=ANY($1) RETURNING id"
    ).bind(&codes).fetch_all(&mut *db).await?);
    for depth in 0..3 {
        #[derive(Serialize)]
        struct InsertRow<'a> {
            id: Uuid,
            #[serde(flatten)]
            node: &'a Node,
        }
        let batch: Vec<_> = nodes
            .iter()
            .filter(|node| node.depth() == depth)
            .map(|node| InsertRow { id: new_id(), node })
            .collect();
        changed.extend(sqlx::query_scalar::<_,Uuid>(r#"
            INSERT INTO permissions AS p(id,code,name,description,parent_id,method,path,sort_order,node_type,is_system,source,is_stale)
            SELECT x.id,x.code,x.name,x.description,parent.id,x.method,x.path,x.sort_order,
                   CASE WHEN x.method IS NULL THEN 0 ELSE 1 END,true,'auto',false
            FROM jsonb_to_recordset($1) x(id uuid,code text,name text,description text,parent text,method text,path text,sort_order integer)
            LEFT JOIN permissions parent ON parent.code=x.parent AND parent.deleted_at IS NULL
            ON CONFLICT (code) WHERE deleted_at IS NULL DO UPDATE
            SET (name,description,parent_id,method,path,sort_order,node_type,is_system,source,is_stale)=
                (excluded.name,excluded.description,excluded.parent_id,excluded.method,excluded.path,excluded.sort_order,excluded.node_type,true,'auto',false)
            WHERE (p.name,p.description,p.parent_id,p.method,p.path,p.sort_order,p.node_type,p.is_system,p.source,p.is_stale)
                IS DISTINCT FROM (excluded.name,excluded.description,excluded.parent_id,excluded.method,excluded.path,excluded.sort_order,excluded.node_type,true,'auto',false)
            RETURNING id"#).bind(serde_json::to_value(batch)?).fetch_all(&mut *db).await?);
    }
    if !first_seen.is_empty() {
        // 新叶子的 ID 已在 changed 中，下方统一更新受影响用户的授权版本。
        sqlx::query(
            "INSERT INTO role_permissions(role_id, permission_id)
             SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
             WHERE r.code = 'user' AND r.is_system AND NOT r.is_super_admin AND r.deleted_at IS NULL
               AND p.code = ANY($1) AND p.source = 'auto' AND p.node_type = 1 AND p.deleted_at IS NULL
             ON CONFLICT DO NOTHING",
        )
        .bind(first_seen)
        .execute(&mut *db)
        .await?;
    }
    // 先展开授权，再退役旧叶子。保留原角色关联用于审计及精确查找需要失效的用户。
    sqlx::query(r#"
        INSERT INTO role_permissions(role_id,permission_id)
        SELECT rp.role_id,leaf.id FROM jsonb_to_recordset($1) n(code text,legacy text)
        JOIN permissions leaf ON leaf.code=n.code AND leaf.source='auto' AND leaf.deleted_at IS NULL
        JOIN permissions old ON (old.code=n.legacy OR (old.code='resource.manage' AND n.legacy LIKE 'resource.%'))
            AND old.is_system AND old.source='system' AND old.deleted_at IS NULL
        JOIN role_permissions rp ON rp.permission_id=old.id
        ON CONFLICT DO NOTHING"#).bind(serde_json::to_value(nodes)?).execute(&mut *db).await?;
    let old: Vec<_> = PermissionCode::ALL
        .iter()
        .map(|(p, _, _)| p.as_str())
        .chain(["resource.manage"])
        .collect();
    changed.extend(sqlx::query_scalar::<_,Uuid>("UPDATE permissions SET deleted_at=now() WHERE is_system AND source='system' AND node_type=1 AND deleted_at IS NULL AND code=ANY($1) RETURNING id")
        .bind(old).fetch_all(&mut *db).await?);
    // 仍在提供服务的公开或免权限接口直接退役，历史失效标记一并清除。
    changed.extend(
        sqlx::query_scalar::<_, Uuid>(
            "UPDATE permissions SET deleted_at=coalesce(deleted_at,now()), is_stale=false
         WHERE source='auto' AND node_type=1 AND code=ANY($1) AND (deleted_at IS NULL OR is_stale)
         RETURNING id",
        )
        .bind(&catalog.exempt_codes)
        .fetch_all(&mut *db)
        .await?,
    );
    // 从叶子往上清理废弃的空分组。手工子节点和仍需审计的失效叶子保留原来的父级。
    loop {
        let empty_groups = sqlx::query_scalar::<_, Uuid>(
            "UPDATE permissions parent SET deleted_at=now()
             WHERE parent.source='auto' AND parent.node_type=0 AND parent.deleted_at IS NULL
               AND NOT (parent.code=ANY($1)) AND NOT EXISTS (
                 SELECT 1 FROM permissions child WHERE child.parent_id=parent.id AND child.deleted_at IS NULL)
             RETURNING parent.id",
        ).bind(&codes).fetch_all(&mut *db).await?;
        if empty_groups.is_empty() {
            break;
        }
        changed.extend(empty_groups);
    }
    // 删除关联时记住原角色，否则只靠剩余关联无法找到需要立即失效的普通用户。
    let removed_roles: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM role_permissions rp USING permissions p
         WHERE rp.permission_id=p.id AND p.source='auto' AND p.deleted_at IS NOT NULL
           AND ((p.node_type=1 AND p.code=ANY($1)) OR (p.node_type=0 AND NOT (p.code=ANY($2))))
         RETURNING rp.role_id",
    )
    .bind(&catalog.exempt_codes)
    .bind(&codes)
    .fetch_all(&mut *db)
    .await?;
    changed.extend(sqlx::query_scalar::<_,Uuid>("UPDATE permissions SET is_stale=true WHERE source='auto' AND node_type=1 AND deleted_at IS NULL AND NOT is_stale AND NOT(code=ANY($1)) RETURNING id")
        .bind(&codes).fetch_all(&mut *db).await?);
    if changed.is_empty() && removed_roles.is_empty() {
        return Ok((false, vec![]));
    }
    let users=sqlx::query_scalar("UPDATE users u SET rbac_version=rbac_version+1 WHERE deleted_at IS NULL AND EXISTS (
        SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id AND r.deleted_at IS NULL
        LEFT JOIN role_permissions rp ON rp.role_id=r.id WHERE ur.user_id=u.id AND (r.is_super_admin OR rp.permission_id=ANY($1) OR r.id=ANY($2))) RETURNING u.id")
        .bind(changed).bind(removed_roles).fetch_all(db).await?;
    Ok((true, users))
}
