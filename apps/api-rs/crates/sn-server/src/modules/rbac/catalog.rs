//! 从已注册的 OpenAPI 操作构建权限树。种子同步与请求提取器共享这个只读目录。
use super::access::UserPermissions;
use axum::http::Method;
use sn_db::route_permissions::{Catalog, Node};
use std::{
    collections::HashSet,
    sync::{Arc, LazyLock},
};

/// 接口目录按方法和 Axum 模板查找，实际用户提交的 URL 不参与权限码计算。
pub struct Directory {
    pub(crate) catalog: Arc<Catalog>,
    routes: HashSet<String>,
}

/// 每个进程只收集一次。声明不完整会在启动时暴露，避免遗漏鉴权点。
pub fn directory() -> &'static Directory {
    static DIRECTORY: LazyLock<Directory> = LazyLock::new(|| {
        let (_, spec) = crate::modules::router().split_for_parts();
        Directory::build(&crate::routes::document_with_globals(spec))
    });
    &DIRECTORY
}

impl Directory {
    fn build(spec: &utoipa::openapi::OpenApi) -> Self {
        let mut nodes = vec![];
        let mut routes = HashSet::new();
        let mut exempt_codes = Vec::new();
        for (i, &(code, name, children)) in GROUPS.iter().enumerate() {
            nodes.push(Node::group(code, name, None, i as i32));
            for (order, &(child, label)) in children.iter().enumerate() {
                nodes.push(Node::group(child, label, Some(code), order as i32));
            }
        }
        for (path, item) in &spec.paths.paths {
            for (method, op) in [
                ("GET", &item.get),
                ("POST", &item.post),
                ("PUT", &item.put),
                ("PATCH", &item.patch),
                ("DELETE", &item.delete),
                ("HEAD", &item.head),
                ("OPTIONS", &item.options),
                ("TRACE", &item.trace),
            ] {
                let Some(op) = op else { continue };
                let extension = |key: &str| op.extensions.as_ref().and_then(|x| x.get(key));
                let code = format!("{method}:{path}");
                // OpenAPI 的空安全要求 {} 是允许匿名的备选项，即使同时列出了 Bearer 认证。
                let authenticated = op.security.as_ref().is_some_and(|options| {
                    !options.is_empty() && !options.contains(&Default::default())
                });
                let Some(meta) = extension("x-rbac") else {
                    assert_eq!(
                        authenticated,
                        extension("x-access").is_some(),
                        "接口的身份要求与豁免声明不一致 {code}"
                    );
                    exempt_codes.push(code);
                    continue;
                };
                assert!(
                    authenticated && extension("x-access").is_none(),
                    "受控接口须声明认证且不能同时豁免 {code}"
                );
                let field = |key: &str| {
                    meta[key]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .expect("接口授权元数据不完整")
                };
                let group = field("group");
                assert!(
                    nodes
                        .iter()
                        .any(|n| n.code == group && n.parent.is_some() && n.method.is_none()),
                    "缺少业务分组 {group}"
                );
                routes.insert(code.clone());
                nodes.push(Node {
                    code,
                    name: field("name").into(),
                    description: op
                        .description
                        .as_deref()
                        .or(op.summary.as_deref())
                        .unwrap_or(field("name"))
                        .into(),
                    parent: Some(group.into()),
                    method: Some(method.into()),
                    path: Some(path.clone()),
                    legacy: meta["legacy"].as_str().map(str::to_owned),
                    user_default: meta["userDefault"].as_bool().unwrap_or(false),
                    sort_order: nodes.len() as i32,
                });
            }
        }
        // 分组必须实际承载接口，避免新增路由分类或移除最后一个接口时遗留空目录。
        for group in nodes.iter().filter(|n| n.method.is_none()) {
            assert!(
                nodes
                    .iter()
                    .any(|n| n.parent.as_deref() == Some(&group.code)),
                "空权限分组 {}",
                group.code
            );
        }
        Self {
            catalog: Arc::new(Catalog {
                nodes,
                exempt_codes,
            }),
            routes,
        }
    }

    /// Axum 为 GET 自动提供 HEAD，通配参数在 OpenAPI 中使用普通路径参数表示。
    pub fn matched(&self, method: &Method, template: &str) -> Option<&str> {
        let path = template.replace("{*", "{");
        self.routes
            .get(&format!("{method}:{path}"))
            .or_else(|| {
                (method == Method::HEAD)
                    .then(|| self.routes.get(&format!("GET:{path}")))
                    .flatten()
            })
            .map(String::as_str)
    }

    /// 自助任务仍只展示本人数据；具有完整 AI 管理权限的历史管理员可查询全员任务。
    pub(crate) fn can_view_ai_jobs(&self, grants: &UserPermissions) -> bool {
        if grants.is_super_admin {
            return true;
        }
        let mut operations = self
            .catalog
            .nodes
            .iter()
            .filter(|node| node.legacy.as_deref() == Some("ai.manage"))
            .peekable();
        // 目录为空时没有可验证的管理授权，仍按本人任务过滤。
        operations.peek().is_some() && operations.all(|node| grants.require(&node.code).is_ok())
    }
}
type Group = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);
// 顺序对应管理端菜单。业务分组码独立于父级，移动分组时沿用原主键和授权。
const GROUPS: &[Group] = &[
    (
        "system",
        "系统",
        &[
            ("system.oauth", "OAuth 提供商"),
            ("rbac.roles", "角色"),
            ("rbac.permissions", "权限"),
            ("system.versions", "版本"),
            ("system.notices", "通知"),
            ("system.legal", "协议与隐私"),
            ("system.project", "设置"),
            ("system.messages", "消息与邮件"),
        ],
    ),
    (
        "users",
        "用户",
        &[
            ("users.accounts", "全部用户"),
            ("users.invitations", "邀请码"),
            ("users.integral", "用户积分"),
        ],
    ),
    (
        "resource",
        "资源",
        &[
            ("resource.objects", "本地与 R2 资源"),
            ("resource.recycle", "回收站"),
        ],
    ),
    (
        "tabs",
        "新标签页",
        &[
            ("tabs.engines", "搜索引擎"),
            ("tabs.providers", "搜索提供商"),
            ("tabs.website_classify", "网站分类"),
            ("tabs.website_tag", "网站标签"),
            ("tabs.website_collection", "网站合集"),
            ("tabs.websites", "网站"),
            ("tabs.app_classify", "应用分类"),
            ("tabs.app_collection", "应用合集"),
            ("tabs.apps", "应用管理"),
            ("tabs.wallpapers", "壁纸"),
            ("tabs.wallpaper_collection", "壁纸合集"),
            ("tabs.desktop_limits", "用户限制"),
            ("tabs.backups", "云同步"),
            ("tabs.themes", "主题配置"),
            ("tabs.desktop_config", "桌面配置"),
            ("tabs.user_desktop", "用户桌面配置"),
            ("tabs.user_catalog", "用户端目录浏览"),
        ],
    ),
    (
        "ai",
        "AI",
        &[
            ("ai.providers", "服务商管理"),
            ("ai.models", "模型管理"),
            ("ai.logs", "调用日志"),
            ("ai.balances", "余额管理"),
            ("ai.presets", "模型预设"),
            ("ai.playground", "模型测试"),
            ("ai.user", "用户端 AI"),
            ("ai.search", "AI 搜索"),
            ("ai.comfyui", "AI 绘图"),
        ],
    ),
];
