# Stage 3 数据访问重构

## 统计口径

按 Rust 生产源码中每个 `sqlx::query*` 调用点统计，包括驱动执行函数。测试和迁移文件单独维护，不计入这组数字。

| 范围 | 重构前 | 重构后 |
| --- | ---: | ---: |
| 五个 crate 的生产源码 | 303 | 24 |
| 其中 sn-server 业务模块 | 292 | 15 |
| 其中 sn-db | 11 | 9 |

## 各模块

| 模块 | 迁移内容 | 原调用 | 现调用 |
| --- | --- | ---: | ---: |
| `ai` | 服务商、模型、密钥、预设、任务、搜索、网关选路、结算和日志 | 62 | 3 |
| `auth` | 密码登录、会话版本和注册事务 | 6 | 0 |
| `system` | 项目、法务、公告、版本和发布 | 33 | 2 |
| `rbac` | 角色、权限、角色关联和授权版本 | 29 | 1 |
| `users` | 账户、用户筛选、邀请码兑换和积分 | 35 | 0 |
| `message` | 定向消息、广播回执、收件箱和未读计数 | 8 | 0 |
| `resource` | 文件登记、关联、软删除、恢复和回收站清理 | 25 | 1 |
| `setup` | 初始化状态、环境配置和创建管理员 | 10 | 1 |
| `mod` | 共享身份事务 | 1 | 1 |
| `records` | 实体投影、部分更新、外键验证、软删除和命名锁 | 5 | 1 |
| `tabs/公共层` | 通用分页、动态合集、导入和关联批量变更 | 14 | 1 |
| `tabs/website` | 网站、分类、标签和导出 | 13 | 2 |
| `tabs/app` | 应用、分类、包和版本 | 15 | 0 |
| `tabs/desktop` | 桌面配置、配额、主题和壁纸 | 18 | 1 |
| `tabs/search_engine` | 搜索引擎导入导出与通用存储 | 0 | 0 |
| `tabs/search_provider` | 搜索提供商与内置选项 | 11 | 1 |
| `tabs/user_data` | 用户备份、限额和分组统计 | 7 | 0 |
| `oauth` | 沿用 Stage 2 的 Entity 与事务 | 0 | 0 |
| `sn-db` | 共享池探活、种子初始化和 SeaQuery 执行适配 | 11 | 9 |

常规查询使用 SeaORM Entity 列构造过滤、写入和投影。单表分页可以直接使用 ORM。原有 SQLx 事务中的组合写入、跨服务调用和加锁操作通过同一个事务执行 SeaQuery 生成的语句，继续使用已有连接池和错误映射。

通用记录层根据 Entity 的列类型绑定部分更新，区分省略字段、显式清空和数据库默认值。Tabs 的计数与列表复用筛选条件。角色、标签、变体和合集成员随主记录一起查询，批量关联使用数组参数。

## 保留的 PostgreSQL 语句

| 调用位置 | 保留理由 |
| --- | --- |
| [sn-db/src/lib.rs · 70](crates/sn-db/src/lib.rs#L70) | 在共享池执行 SELECT 1，迁移状态另行判定。 |
| [sn-db/src/seed.rs · 15](crates/sn-db/src/seed.rs#L15) | 在事务内串行初始化，锁键与身份写入一致。 |
| [sn-db/src/seed.rs · 27](crates/sn-db/src/seed.rs#L27) | 按活跃 code 局部唯一索引幂等创建权限分组。 |
| [sn-db/src/seed.rs · 44](crates/sn-db/src/seed.rs#L44) | 从活跃父分组插入权限节点，按局部唯一索引去重。实际插入条数决定是否递增授权版本。 |
| [sn-db/src/seed.rs · 160](crates/sn-db/src/seed.rs#L160) | 按活跃 code 局部唯一索引初始化内置角色，保留现有角色 ID 与授权。 |
| [ai/balances.rs · 98](crates/sn-server/src/modules/ai/balances.rs#L98) | 用 FOR NO KEY UPDATE 锁定余额行，与外键检查兼容，在同一事务内计算前后余额。 |
| [ai/balances.rs · 169](crates/sn-server/src/modules/ai/balances.rs#L169) | 调账前以同种锁验证用户仍存在且未软删除，直至调账事务结束。 |
| [ai/providers.rs · 455](crates/sn-server/src/modules/ai/providers.rs#L455) | 模型同步按 lower(public_name) 的活跃局部索引去重，保留现有模型配置。 |
| [mod.rs · 79](crates/sn-server/src/modules/mod.rs#L79) | 串行处理跨行的账号和角色变更，避免同时撤销最后两名超管。 |
| [rbac/permissions.rs · 254](crates/sn-server/src/modules/rbac/permissions.rs#L254) | 递归 CTE 沿父权限链检测环，避免逐层数据库往返。 |
| [records.rs · 95](crates/sn-server/src/modules/records.rs#L95) | 按业务名称生成事务锁键，保护多行或尚未存在的记录。 |
| [resource/service.rs · 537](crates/sn-server/src/modules/resource/service.rs#L537) | 按存储驱动和对象键加事务咨询锁，串行检查对象引用与物理清理。 |
| [setup.rs · 206](crates/sn-server/src/modules/setup.rs#L206) | 对安装表单传入的数据库地址执行 SELECT 1，不要求事先建表。 |
| [system/legal.rs · 216](crates/sn-server/src/modules/system/legal.rs#L216) | 法务草稿、发布与确认共用事务咨询锁。 |
| [system/legal.rs · 386](crates/sn-server/src/modules/system/legal.rs#L386) | 按文档类型及活跃草稿局部唯一索引原子保存草稿，保留历史修订。 |
| [tabs/desktop/limits.rs · 101](crates/sn-server/src/modules/tabs/desktop/limits.rs#L101) | 用户写入先取得配额共享咨询锁，再取得用户锁，与配额修改互斥。 |
| [tabs/search_provider/mod.rs · 409](crates/sn-server/src/modules/tabs/search_provider/mod.rs#L409) | 依赖 lower(name) 和未删除条件对应的局部唯一索引，重复初始化跳过已有提供商。 |
| [tabs/store.rs · 204](crates/sn-server/src/modules/tabs/store.rs#L204) | 递归 CTE 同时检查祖先、后代及 64 层深度上限。表名来自内部分类定义。 |
| [tabs/website/mod.rs · 294](crates/sn-server/src/modules/tabs/website/mod.rs#L294) | 导出在读网站、标签和分类前设置 REPEATABLE READ READ ONLY，使多个查询共享一个快照。 |
| [tabs/website/tag.rs · 181](crates/sn-server/src/modules/tabs/website/tag.rs#L181) | 在活跃标签名称表达式索引上原子取得已有或新增的标签 ID。 |

## 执行 SeaQuery 生成语句的驱动调用

以下 4 个入口仅接收由构造器一起生成的 SQL 和绑定参数。它们包含在重构后的源码计数中。

| 驱动调用 | 用途 |
| --- | --- |
| [sqlx::query_as_with · 28](crates/sn-db/src/statement.rs#L28) | 读取多行 DTO。 |
| [sqlx::query_as_with · 38](crates/sn-db/src/statement.rs#L38) | 读取可空的单行 DTO，必需行和单行标量复用此入口。 |
| [sqlx::query_scalar_with · 78](crates/sn-db/src/statement.rs#L78) | 直接收集标量列表。 |
| [sqlx::query_with · 85](crates/sn-db/src/statement.rs#L85) | 执行写入并保留受影响行数。 |

SeaQuery 查询中另有 5 种固定的 PostgreSQL 表达式，分别用于 NULL 安全比较、相关子查询返回数组、过滤聚合、带排序的 JSON 角色聚合，以及按数据库时钟计算毫秒耗时。运行时输入仍通过参数绑定。

复核调用位置可在 `apps/api-rs` 下执行

```sh
rg -n -o 'sqlx::query[a-z_]*' crates --glob '*.rs' --glob '!**/tests/**'
```

## 验收记录

| 检查 | 实测结果 |
| --- | --- |
| Rust 格式、Clippy 全目标、Rustdoc | 全部通过，Clippy 和 Rustdoc 均启用 `-D warnings` |
| Rust 工作区测试 | 68 项通过，0 失败、0 忽略，包含真实 PostgreSQL、Redis 和 OAuth 集成测试 |
| OpenAPI 契约 | 分别启动重构前后服务读取 `/openapi.json`，排序 JSON 对象键后逐字节一致，合计 243 条路径、337 个操作 |
| 管理端构建 | TypeScript 类型检查和 Vite 打包成功。构建工具提示浏览器兼容性数据已过期，部分压缩后分块超过 500 kB |
| Playwright + 本机 Chrome | 21 组通过，失败组和浏览器错误记录均为空。运行使用独立 PostgreSQL schema、Redis 前缀和临时存储目录 |

Chrome 用例覆盖 `setup`、`login`、`settings`、`roles`、`legal`、`notice`、`version`、`users`、`resources`、`website`、`search`、`desktop`、`wallpaper`、`apps`、`collections`、`packages`、`ai`、`billing`、`playground`、`preset`、`oauth`。

### 分页执行计划抽查

在 PostgreSQL 17.12 临时表上分别生成 50,000 条资源和网站记录，另为网站创建 50,000 条标签关联。保留原表索引并执行 ANALYZE。将 Chrome 验收中实际发出的查询和重构前相同参数的查询交替执行，比较首页 20 条完整 JSON 结果及顺序，同时用 EXPLAIN (ANALYZE, BUFFERS) 记录计划。预热一次后各采样八次，事务结束时回滚。

| 查询 | 新旧结果与计划 | 缓存命中块数（前 / 后） | 数据库执行耗时中位数（前 / 后） |
| --- | --- | ---: | ---: |
| 本地资源列表 | 结果相同，均使用存储类型及创建时间的索引，再按主键稳定排序 | 3 / 3 | 0.016 / 0.019 ms |
| 网站列表及标签 | 结果相同，网站分页和标签关联使用相同索引与计划节点 | 123 / 123 | 0.287 / 0.276 ms |

耗时为本机热缓存下的数据库执行时间。性能抽查覆盖上述两条查询。
