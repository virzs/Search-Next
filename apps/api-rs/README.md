# Search Next Rust API

## 本地启动

在仓库根目录执行以下命令。默认监听 `0.0.0.0:5152`。认证和系统管理接口使用 PostgreSQL 与 Redis。首次启动前请创建数据库 `search_next`。

```sh
cd apps/api-rs
test -f .env || cp .env.example .env
cargo run -p sn-server
```

打开 <http://127.0.0.1:5152/doc/> 可以查看完整请求模型、填写 Bearer 令牌并调用接口。在仓库根目录运行 `pnpm --filter search-next-admin dev`，打开 <http://localhost:8133/login>，点击右上角的后端标签，选择 Rust 本地代理并测试连接。主布局的操作栏也提供相同入口。应用地址时默认清除当前浏览器的访问令牌、刷新令牌和用户信息。

开发服务器将 `/api` 和 `/static` 转发到 `VITE_API_PROXY_TARGET`（默认端口 5151），将 `/api-rs` 转发到 `VITE_RUST_API_PROXY_TARGET`（默认端口 5152）。部署打包后的管理端时，可配置同名反向代理或在管理端填写绝对地址。跨域访问需要在 Rust 服务的 `CORS_ORIGINS` 中添加管理端来源。

## 配置

进程环境变量优先于 `.env`。完整的开发配置见 [.env.example](.env.example)。

| 环境变量 | 默认值 | 用途 |
| --- | --- | --- |
| APP_ENV | development | development 或 production |
| HOST / PORT | 0.0.0.0 / 5152 | HTTP 监听地址 |
| DATABASE_URL | postgres://postgres:postgres@127.0.0.1:5432/search_next | PostgreSQL 连接串，数据库需先创建 |
| REDIS_URL / REDIS_PREFIX | redis://127.0.0.1:6379/0 / sn: | Redis 地址与键前缀 |
| LAZY_CONNECT | true | 立即启动 HTTP，后台连接 PostgreSQL，Redis 按需建连 |
| AUTO_MIGRATE | true | 连接 PostgreSQL 时执行嵌入的 SQLx 迁移 |
| JWT_SECRET | 见模板 | 开发默认密钥会触发日志提示。生产环境需提供至少 32 字节的私有随机密钥 |
| JWT_ACCESS_TTL_SECONDS | 900 | 访问令牌有效期 |
| JWT_REFRESH_TTL_SECONDS | 604800 | 刷新令牌有效期，单位为秒 |
| REFRESH_DEVICE_LIMIT | 3 | 每个账号同时有效的刷新会话数。达到上限后淘汰最早的会话 |
| BIFROST_BASE_URL | http://127.0.0.1:8080 | Bifrost HTTP 网关地址 |
| BIFROST_MANAGEMENT_KEY | 空 | 仅用于网关管理 API 的 Bearer 凭据 |
| BIFROST_TIMEOUT_SECONDS | 120 | 上游请求总时限（秒） |
| AI_POINTS_PER_USD | 1000 | 每美元对应的额度，支持正十进制数 |
| AI_SECRET_KEY | 空 | 与 JWT_SECRET 一起按不同用途派生个人 AI 密钥和 OAuth 密文的加密密钥 |
| COMFYUI_RELAY_URL | http://127.0.0.1:5252 | ComfyUI 中继服务根地址 |
| COMFYUI_CALLBACK_URL | 本机 HTTP 地址与当前 PORT | 中继可以回调的 Rust API 根地址 |
| COMFYUI_RELAY_SECRET | 空 | 中继双方共享凭据，配置后启用任务投递和回调 |
| SMTP_HOST / SMTP_PORT | 空 / 587 | 配置邮件服务器后启用投递，465 使用隐式 TLS，其余端口要求 STARTTLS |
| SMTP_FROM | 空 | 发件地址 |
| SMTP_USERNAME / SMTP_PASSWORD | 空 | SMTP 身份凭据，使用认证时两项均需配置 |
| CORS_ORIGINS | localhost、127.0.0.1 的 HTTP 8132、8133 端口 | 用逗号分隔完整来源 |
| STORAGE_SERVICE | local | 默认存储服务，可选 local 或 r2 |
| R2_ACCOUNT_ID / R2_BUCKET | 空 | Cloudflare 账号与桶名 |
| R2_ACCESS_KEY_ID / R2_SECRET_ACCESS_KEY | 空 | R2 API 凭据 |
| R2_ENDPOINT / R2_CUSTOM_DOMAIN | 空 | S3 API 端点和公开下载域名。默认端点由账号生成，签名区域为 auto |
| CLEANUP_ENABLED / CLEANUP_RETENTION_DAYS | true / 60 | 启动回收站清理任务，以及软删除资源的保留天数 |
| WALLPAPER_APPLICATION_STORAGE_PATH | 上传目录同级的 wallpaper-applications | 网页壁纸版本目录，位于公开静态目录之外 |
| LOCAL_STORAGE_PATH | ./assets/uploads | 静态文件目录，相对路径以进程工作目录为准 |
| READ_RATE_LIMIT_PER_MINUTE | 600 | 每个客户端 IP 一分钟内的 GET/HEAD 请求数，与写入及敏感认证配额隔离。 |
| RATE_LIMIT_PER_MINUTE | 120 | 每个客户端 IP 一分钟内的非只读请求数。本地降级窗口最多记录 10,000 个 IP，达到上限后新 IP 收到 429 |
| TRUST_PROXY | false | 默认按 TCP 对端 IP 计数。启用后依次采用 X-Forwarded-For 中首个有效 IP、X-Real-IP、TCP 对端 IP |
| SETUP_INITIALIZED | false | 数据库暂不可用时系统元信息的后备值，Setup 始终读取数据库 |
| RUST_LOG | info | tracing 过滤条件，例如 info,sn_server=debug，日志使用 JSON 格式 |

仅当后端入口限于受信任的代理，且代理会覆盖客户端提交的 IP 头时，才启用 `TRUST_PROXY`。管理端 Vite 的 `/api-rs` 代理会使用连接来源地址重写转发头。

在默认模式下，PostgreSQL 初始化失败后每 5 秒重试，待执行的迁移也会重试。就绪检查并行执行 PostgreSQL 的 `SELECT 1` 和 Redis 的 `PING`，单项最多等待 3 秒。数据库连接后幂等写入权限树、内置角色和默认项目。成功完成迁移与种子初始化后，PostgreSQL 检查才会通过。设置 `LAZY_CONNECT=false` 后，启动时检查两项依赖，失败则退出。

## 接口

| 路径 | 结果 |
| --- | --- |
| GET /health | 200，返回版本、UTC 时间、请求 ID 和 UUIDv7 样例 |
| GET /health/ready | 两项依赖均正常返回 200，否则返回 503。每项含 ok、latencyMs，失败时附 message |
| GET /system/meta | 引擎、环境、主键策略、版本、初始化标记与已装配的模块 |
| GET /setup/status | 由数据库中的管理员与设置决定初始化进度，stage 为 environment、admin 或 done |
| GET /system/project/public | 管理端可直接读取的站点、主题色、登录标题和人机验证配置 |
| GET /doc → /doc/ | Swagger UI 与随程序分发的静态资源 |
| GET /openapi.json | OpenAPI 描述 |
| GET /static/文件路径 | 本地文件，允许跨域读取 |

JSON 接口接受尾斜杠。成功响应直接返回 camelCase 对象。错误体提供 `statusCode`、`code`、`message` 和 `requestId`。可以通过 `x-request-id` 关联客户端、响应和服务日志。该请求头接受 1 到 128 个 ASCII 字母、数字、点、下划线或连字符，缺失或格式有误时服务生成 UUIDv7。

## Workspace

| crate | 职责 |
| --- | --- |
| sn-core | 配置、UUIDv7、错误、结构化日志、JWT、密码和权限代码 |
| sn-db | PostgreSQL 共享连接池、SQLx 迁移、SeaORM 实体、探活与分页 |
| sn-storage | 安全对象键、Local 与 R2 驱动、图片与 EXIF 处理 |
| sn-cache | Redis 连接、探活与带前缀的 get、set、set_ex、del、exists，set_ex 按秒设置有效期 |
| sn-server | HTTP 路由、中间件、身份与权限提取、JSON 校验和 OpenAPI |

新记录通过 `sn_core::new_id()` 生成主键。软删除将 `deleted_at` 写为当前时间，普通查询应附加 `WHERE deleted_at IS NULL`。初始化迁移中的 `system_settings` 展示了部分索引和自动更新时间的触发器。分页默认第 1 页、每页 20 条，每页最多 100 条。

### ORM 与实体清单

SQLx 和 SeaORM 使用同一个懒连接的 PostgreSQL 池。原有 SQL 可继续使用 `db.pool`，实体查询使用 `db.orm()`。需要原子写入时，通过 `db.begin_orm_tx().await?` 建立事务，并将同一个事务句柄传给每次操作。单独从连接池发起的查询会在该事务之外执行。

实体位于 [sn-db/src/entities](crates/sn-db/src/entities/mod.rs)，表名遵循连接的 PostgreSQL `search_path`。含 `deleted_at` 的实体可引入 `sn_db::orm::SoftDeleteEntity`，用 `Entity::active()` 查普通列表，用 `Entity::deleted()` 查回收站。`sn_db::orm::paginate(query, db.orm(), &paging)` 接受已有排序和筛选的查询，返回 `PageResponse`。迁移负责部分唯一索引、外键删除策略、默认值和更新时间触发器。

| 域 | Entity 对应的表 |
| --- | --- |
| 账号、权限与邀请 | `users`、`roles`、`permissions`、`user_roles`、`role_permissions`、`invitation_codes`、`invitation_redemptions`、`integral_logs` |
| 站点与系统 | `system_settings`、`projects`、`legal_documents`、`user_legal_confirmations`、`system_notices`、`messages`、`message_reads`、`versions`、`release_publications` |
| 外部登录身份 | `oauth_providers`、`user_oauth_identities` |
| 文件资源 | `resources`、`resource_associations` |
| 网站 | `website_classifies`、`website_tags`、`websites`、`website_tag_links`、`website_collections`、`website_collection_items` |
| 应用 | `app_classifies`、`apps`、`app_versions`、`app_resources`、`app_version_files`、`app_collections`、`app_collection_items` |
| 桌面、主题与壁纸 | `admin_desktop_configs`、`user_desktop_configs`、`user_config_limits`、`theme_categories`、`theme_configs`、`wallpaper_categories`、`wallpapers`、`wallpaper_collections`、`wallpaper_collection_items` |
| 搜索与备份 | `search_engines`、`search_providers`、`user_data_syncs` |
| AI | `ai_provider_policies`、`ai_model_policies`、`user_ai_keys`、`ai_presets`、`ai_comfy_jobs`、`ai_search_records` |

迁移 `0006_oauth.sql` 允许纯 OAuth 账号的密码哈希为空。无本地密码时，密码登录返回 401。已认证的用户可在个人中心首次设密，后续修改须验证旧密码。服务商默认为停用，凭据加密通过 `InstallationKey::oauth_client_cipher()` 使用 OAuth 专属派生密钥。

## 首次初始化与登录

`GET /setup/status` 返回 `canSetup: true` 时，可在 Swagger 中调用 `POST /setup/complete`，提交如下结构。请把示例密码换成本地管理员的密码。

```json
{
  "admin": {
    "username": "admin",
    "email": "admin@example.test",
    "password": "ReplaceThisPassword128"
  },
  "storage": { "service": "local", "localPath": "./assets/uploads" }
}
```

初始化也支持先调用 `/setup/environment/complete` 保存环境，再调用 `/setup/admin/complete` 提交 `admin` 对象。R2 存储使用 `service: r2` 和同层的 `accountId`、`bucket`、`accessKeyId`、`secretAccessKey`。并发完成初始化时，只有一个事务可以创建首位管理员，后续请求返回 409。

`/setup/check` 及单项检查支持提交 `databaseUrl`、`redisUrl`，也支持 `postgres`、`redis` 连接参数对象。省略参数时检查当前连接。服务运行时使用的连接池由 `DATABASE_URL` 和 `REDIS_URL` 决定。

使用 `POST /auth/admin/login` 提交 `identifier` 和 `password`。普通登录使用 `/auth/login`。两者均返回 `accessToken`、`refreshToken`、`user`。受保护接口读取 `Authorization: Bearer <accessToken>`。刷新成功后客户端需同时替换两个令牌。Redis 仅保存刷新令牌的 SHA-256 摘要。改密会递增会话版本并清理刷新会话，登出会将当前访问令牌加入黑名单。

## 认证、用户与系统管理接口

| 路径 | 能力 |
| --- | --- |
| /auth | 注册验证码、注册、普通与管理员登录、刷新、登出 |
| /users | 个人资料、密码、自注销、管理员用户管理、搜索与统计 |
| /users/integral、/users/invitation-codes | 查询积分与流水，创建、停用或删除本人发放的邀请码，查询受邀用户 |
| /system/roles、/system/permissions | 角色授权、内置角色保护、权限树与自定义权限管理 |
| /system/project | 配置单例项目。POST 配置当前项目，PUT 按 ID 更新。公开接口仅公开 Turnstile 的启用状态与站点密钥 |
| /system/legal-documents | 编辑草稿、发布不可变修订、查询历史、检查与记录用户确认 |
| /system/notices | 公告管理，公开列表和用户收件箱按启用状态与有效时间过滤 |
| /message | 私信、广播、未读计数与按用户记录已读。SSE 使用 Bearer 令牌，只允许本人或超级管理员订阅。收到 resync 事件时重新获取消息列表 |
| /system/versions | 版本管理、按平台获取最新版本，以及 web/admin 发布记录管理 |
| /system/versions/release-candidates | 读取项目的 releaseConfig.repositoryUrl，从 GitHub 获取最近的发布候选列表并缓存 120 秒 |
| /system/email/send | 需要 `POST:/system/email/send` 权限，邮件服务未配置时返回 503 |

注册策略使用 `registerConfig.allowRegister`、`forceEmailCaptcha` 和 `forceInvitationCode`。验证码有效 300 秒，同一邮箱 60 秒内可申请一次。开发环境未配置 SMTP 时，通过服务日志查看验证码。强制验证码时提交 `captcha`，邀请码使用 `invitationCode`。邀请码、角色绑定、注册时的协议确认和账号创建使用同一个 PostgreSQL 事务。

用户的角色和权限可在 `GET /users/me` 查看。查询列表需要 `GET:/users`，修改账号需要 `PUT:/users/{id}`；显式分配角色还须具备 `PUT:/system/roles/{id}` 并满足角色归属限制。角色授权与权限节点变更会递增受影响用户的权限版本并清除对应缓存。密码哈希和校验在阻塞线程池执行，成功验证旧 bcrypt 哈希后自动升级为 Argon2id。

法务发布会生成递增的 `consentVersion`。设置 `requiresReconfirmation` 后，已同意旧版的用户需确认最新修订。确认请求携带 `legalConfirmations: [{docType, revisionId}]`，重复提交同一修订具有幂等性。

## 资源存储

服务优先读取 `system_settings.storage_config` 的 `service` 和已填写字段，其余字段从环境配置补齐。R2 接受自定义 `endpoint`，HTTP 端点限于本机回环地址。Local 目录相对进程工作目录解析，通过目录句柄逐级访问。独立于 `LOCAL_STORAGE_PATH` 的数据库配置目录只公开已登记的对象。静态文件支持 GET、HEAD、单段 Range 和修改时间条件请求。

| 操作 | 接口 |
| --- | --- |
| 申请并完成直传 | POST /resource/direct、/resource/direct/complete |
| 上传 Multipart 文件 | POST /resource/upload、/resource/upload/{目录}、/resource/batch/{目录} |
| 生成派生图片 | POST /resource/{id}/process-image |
| 查询与访问 | GET /resource、/resource/local、/resource/r2、/resource/objects/{id}、/resource/association/{id}、/resource/url/{id}，POST /resource/urls |
| 回收与清理 | DELETE /resource/{id}，GET /resource/recycle，PUT /resource/recycle/restore/{id}，DELETE /resource/recycle/{id} |

每个文件最多 50 MiB，每批最多 16 个文件，文件内容合计最多 100 MiB。单文件字段可用 `file`，批量请求可重复提交文件字段。目录支持多级路径。分页筛选支持 `service`、`dir`、`mimetypePrefix` 和 `search`。

申请直传时提供 `dir`、`filename`、`mimetype` 和字节数 `size`。Local 返回 `method: SERVER` 后走 Multipart 接口。R2 返回 15 分钟有效的 PUT 地址。上传原始文件内容时使用返回的签名头，浏览器会按 File 或 Blob 的实际大小设置 Content-Length。R2 浏览器直传需要在桶的 CORS 设置中允许管理端来源、PUT、Content-Type 和 If-None-Match。PUT 成功后，由申请人提交 `{"uploadToken":"…"}`。服务原子消费令牌，校验 HEAD 的长度与类型，再保存资源。每个令牌只允许完成一次，失败后重新申请任务。

列表中的 `url` 为稳定地址。私有 R2 对象指向受保护的 URL 查询接口，调用该接口可获得 15 分钟有效的签名 GET 地址。配置公开域名时返回该域名下的对象地址。

图片检查支持 JPEG、PNG、WebP、GIF、BMP、TIFF 和 ICO。派生图支持 JPEG、PNG 和 WebP 输出，多帧图片取首帧。例如 `{"format":"webp","quality":82,"widths":[320,960]}`。也可用 `variants` 为各尺寸分别指定宽高、格式、质量和 `fit`。contain 等比缩放，cover 居中裁剪，fill 拉伸。默认依据 EXIF 方向旋转，派生图移除原始 EXIF。PNG 保持无损，quality 控制压缩级别。单张图最多 16,777,216 像素，每次最多 8 个变体，并限制累计输出像素和字节数。

软删除保留物理文件，恢复遇到活跃对象键冲突时返回 409。彻底删除最后一条对象引用前会先删除物理文件，存储失败时记录留在回收站。自动任务在启动时运行，之后每小时清理一次，失败后一分钟重试。已有资源角色在启动时按原来的读、写、删除范围迁移到各个接口。

后续模块可直接使用 `modules::resource::service` 的 `upload_stream`、`upload_bytes`、`derive_images`、`soft_delete` 和 `hard_delete`。`bind` 和 `unbind` 使用调用方的 SQLx 事务，头像更新与资源关联也在同一事务提交。升级前已有悬空头像 ID 时，迁移会保留原值并约束新写入。补齐旧引用后可运行 `ALTER TABLE users VALIDATE CONSTRAINT users_avatar_resource_fk`。

## Tabs 内容与桌面管理

迁移 `0004_tabs.sql` 创建分类、内容、版本、配额和备份表。标签和手动合集的成员关系分别保存在中间表，同一成员只能绑定一次。所有新接口均可在 Swagger UI 按域查看。后台操作分别按方法和路径鉴权，个人桌面和备份接口从 Bearer 令牌确定所属用户。

| 域 | 路径 |
| --- | --- |
| 网站、分类、标签、合集 | /tabs/website、/tabs/website-classify、/tabs/website-tag、/tabs/website-collection |
| 应用、应用分类与合集 | /tabs/app、/tabs/app-classify、/tabs/app-collection |
| 管理员桌面、个人桌面、配额 | /tabs/desktop/config、/tabs/desktop/user-limit |
| 主题与分类 | /tabs/desktop/theme-config、/tabs/desktop/theme-config-category |
| 壁纸、分类、合集、运行时 | /tabs/desktop/wallpaper |
| 搜索引擎、提供商 | /tabs/search-engine、/search-provider |
| 用户备份管理 | /tabs/user-data/sync/admin |

**网站与合集。** 导入包包含 `schemaVersion: 1`、`type` 和 `items`。网站使用类型 `website` 和规范化 URL 匹配，搜索引擎使用类型 `search-engine` 和忽略大小写的名称匹配。每行在独立事务中创建、更新或恢复，返回计数及带行号的错误明细。网站导出包含分类路径和标签名称，支持在新库中重建关联。网站元数据抓取缓存 300 秒，`ignoreCache` 可强制刷新。出站请求使用校验过的公网地址，每次重定向重新校验，网络总时限 5 秒，响应上限 2 MiB。

手动合集使用 `mode: manual` 和有序 `itemIds`。动态合集使用 `mode: dynamic` 和 `filterRules`。网站支持 classifyIds、tagIds，应用支持 classifyIds、tags 和两项模式开关，壁纸支持 categoryIds、wallpaperTypes。三类均支持 search、sortBy、sortOrder 和 limit。公开成员列表和动态预览只返回可公开且已启用的内容。

**应用包。** 将 ZIP 文件作为 Multipart 字段 `file` 提交至 `POST /tabs/app/package`。根清单为 `app.config.json` 或 `manifest.json`，需包含 name、version、entry。入口、图标、设置入口及截图须对应包内文件。包名和版本确定不可覆盖的存储键 `apps/{包名}/{版本}/...`。重复版本返回 409。应用包上限为 50 MiB，解压合计 100 MiB、最多 1,000 项。所有文件登记为 Phase 2 资源。版本切换同时更新活跃版本、配置快照和资源关系，版本资源路由支持相对路径和私有 R2 桶。

**桌面、壁纸与备份。** 管理员激活配置和用户默认配置在事务中切换。获取默认桌面时优先使用本人的默认配置，缺省时返回已激活的系统配置。配额分全局和角色两级。命中多个角色时，每项额度取匹配角色中的最大值。默认允许 5 个桌面配置、10 个备份，单份备份上限 5 MiB。保存新备份时按实际 UTF-8 JSON 字节数校验，超出版本数量时在同一事务软删除最旧版本。后台统计与版本摘要仅返回元数据。

图片壁纸可提交 imageResourceId，也可用 Multipart 提交图片和 metadata，后端自动创建关联的 WebP 缩略图。启动时按 sourceKey 补齐极光、天光、落日、青柠、雾白五套渐变。网页壁纸使用 `.snwall`，压缩包最多 30 MiB、展开最多 80 MiB、最多 500 项。根目录须有 `wallpaper.config.json`，并指定唯一 HTML 入口及真实 PNG、JPEG 或 WebP 预览图。运行时仅分发已启用壁纸的当前 revision。入口注入 `search-next-wallpaper-v1` 桥接，使用不授予同源权限的脚本沙箱和 `connect-src 'none'`。

**搜索提供商。** `seed/init` 幂等补齐内置项。`seed/reset` 软删除当前配置并重建内置项。默认提供商的切换受事务与唯一索引保护。已启用列表和默认接口返回公开摘要。凭据和完整配置仅在管理接口可读。

## Bifrost 网关与 AI 管理

Search-Next 使用 Bifrost HTTP 网关处理上游协议、密钥池、模型目录、选路和日志。本实现以 HTTP transport **v2.7.0** 为对照版本。1.5 系列各版本的直传和日志接口存在差异，使用其他版本时需确认 `client.allow_direct_keys`、模型详情单价及 Trace 路由均可用。[上游直传认证](https://github.com/maximhq/bifrost/blob/d979e72f205e5ae445002af5cd60d37ee09d22da/transports/bifrost-http/lib/ctx.go) · [日志路由](https://github.com/maximhq/bifrost/blob/d979e72f205e5ae445002af5cd60d37ee09d22da/transports/bifrost-http/handlers/logging.go)

### 本地启动

创建 `bifrost-data/config.json`。需要个人密钥直传时启用以下配置。

```json
{
  "client": { "allow_direct_keys": true }
}
```

用 Docker 启动并保存网关配置与日志。

```sh
docker run --rm --name search-next-bifrost -p 127.0.0.1:8080:8080 \
  -v "$PWD/bifrost-data:/app/data" maximhq/bifrost:v2.7.0
```

也可以用 NPX 启动相同的 transport。

```sh
npx -y @maximhq/bifrost@1.6.3 --transport-version v2.7.0 \
  -app-dir "$PWD/bifrost-data" -host 127.0.0.1 -port 8080
```

在 Rust 服务中设置 `BIFROST_BASE_URL`。如网关管理面开启鉴权，同时设置 `BIFROST_MANAGEMENT_KEY`。管理端服务商页面显示连接状态、延迟和网关的密钥直传开关。Search-Next 的启动、数据库就绪检查和其他业务独立于 Bifrost。

### 管理与使用

| 用途 | Search-Next 接口 |
| --- | --- |
| 状态、服务商与多密钥池 | `GET /ai/status`、`/ai/providers`、`/ai/providers/{provider}`、`/ai/providers/{provider}/keys[/{keyId}]` |
| 实时目录与本地策略 | `GET /ai/models`、`PUT /ai/models/policy` |
| 日志、汇总、调用追踪 | `GET /ai/request-logs`、`/dashboard`、`/{id}/trace`（后两项位于调用日志路径下） |
| 余额、流水与模型预设 | `/ai/balances`、`/ai/balances/{userId}[/logs]`、`/ai/preset` |
| 管理员模型测试 | `GET /ai/playground/models`、`POST /ai/playground` |
| 用户目录、个人凭据及推理 | `GET /ai/catalog`、`GET /ai/my-keys`、`PUT/DELETE /ai/my-keys/{provider}`、`POST /ai/chat/completions` |
| AI 搜索、历史与绘图中继 | `/ai-search/*`、`/ai/comfyui/*` |

服务商和模型须同时开放，模型还须存在于 Bifrost 的实时目录。两级 BYOK 开关均允许后，用户才可使用自己的密钥调用该模型。用户绑定凭据时只能指定已开放的服务商。个人凭据以 `ai:user-key:v1` 域的 AES-256-GCM 密文保存，接口仅显示预览。管理员模型测试可临时传入个人密钥，按次使用。模型测试不写用户积分流水。

平台对话与 AI 搜索使用相同的计费服务。优先使用网关返回的实际美元成本，缺少成本时按输入和输出 token 数乘实时目录的美元/token 参考价。扣款等于美元成本乘 `AI_POINTS_PER_USD` 再乘模型倍率，向上取整。倍率为零时免费，成本和用量均为零时消费为零。余额检查与流水写入沿用现有原子账本。SSE 从网关逐帧读取，下游断开后继续读取计量事件并结算。BYOK 使用网关直传模式，不扣平台额度。

迁移 `0010_bifrost_ai.sql` 会删除旧网关的六张数据表，包括原服务商配置、密钥和请求日志。运行启用自动迁移的服务前，请先备份仍需保留的历史数据，并在 Bifrost 配置服务商。账户余额、积分流水、预设、绘图任务、搜索记录和 OAuth 凭据保留。

## OAuth2 与 OpenID Connect

管理端在系统菜单中按 `/system/oauth-providers` 的查询、创建、修改、切换与删除接口分别授权。GitHub 模板通过用户资料和邮箱接口取得身份，Google 和通用 OIDC 模板从发行方发现端点。管理接口只返回密钥预览，编辑时不填写客户端密钥会保留原密文。

| 配置 | 用途 |
| --- | --- |
| `OAUTH_CALLBACK_BASE_URL` | 浏览器可访问的 API 基址，可包含代理前缀。开发环境缺省按本地端口推导，生产环境使用明确配置的 HTTPS 地址。 |
| `OAUTH_ALLOWED_REDIRECT_ORIGINS` | 接收授权结果的前端来源，以逗号分隔。缺省复用 `CORS_ORIGINS`，按协议、主机、端口精确匹配。 |

在提供商后台登记 `{OAUTH_CALLBACK_BASE_URL}/auth/oauth/{code}/callback`。例如开发 API 的回调为 `http://127.0.0.1:5152/auth/oauth/github/callback`，管理端的 `redirectTo` 为 `http://127.0.0.1:8133/auth/oauth/callback`。发起请求的 API 与接收提供商回调的 API 应使用同一浏览器主机名，以便携带短期 HttpOnly Cookie。跨站部署优先通过同源代理发起授权并接收回调，例如设置基址为 `https://admin.example.com/api-rs`。上游 HTTPS 请求限制响应大小、禁止自动重定向并核查解析地址；开发模式允许本机回环 HTTP 测试服务。

| 路径 | 行为 |
| --- | --- |
| `/system/oauth-providers`、`/presets`、`/{id}`、`/{id}/toggle`（后三项相对列表路径） | 后台分页、预设、详情、创建、编辑、软删除及启停。已有绑定时，客户端标识和上游身份来源受保护。 |
| `GET /auth/oauth/providers` | 返回启用项的编码、显示名称、协议和公开图标。 |
| `GET /auth/oauth/{code}/authorize` | 发起登录。可传 `redirectTo`、`format=json|redirect` 和 `context=admin|user`；默认使用 302。 |
| `POST /auth/oauth/{code}/bind/start` | 携带当前用户 Bearer 凭据，返回浏览器要访问的授权地址和 state。 |
| `GET /auth/oauth/{code}/callback` | 一次性消费五分钟 state，核对浏览器、提供商、PKCE 和 OIDC nonce。登录返回 30 秒票据，绑定返回完成标记。 |
| `POST /auth/oauth/exchange` | 以 `{ "ticket": "...", "context": "admin" }` 一次换取本站令牌。后台登录资格在兑换时重新检查。 |
| `GET /users/me/oauth-identities`、`DELETE /users/me/oauth-identities/{providerCode}` | 查看本人的绑定与密码状态，或解绑并检查剩余可用登录方式。 |

第三方身份按提供商和稳定的 subject 匹配。邮箱与原账号相同时，需要先登录原账号并主动绑定。新账号只有经提供商确认的邮箱才会写入本地邮箱字段，否则使用独立的占位地址。仅持有第三方身份的用户可凭有效本站会话首次设置密码；设置后旧会话失效。已设密码的用户仍需提交旧密码。

## 自检

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```


集成测试会启动真实 HTTP 监听器，默认连接本机的 `search_next` 数据库与 Redis 0 号库，也可以通过进程环境变量覆盖地址。每个场景创建独立的 PostgreSQL schema 和随机 Redis 前缀，结束时清理本场景的数据。测试账号需要在测试库中创建 schema 的权限。

```sh
cargo test -p sn-server --test phase1
cargo test -p sn-server --test phase2
cargo test -p sn-server --test phase3
cargo test -p sn-server --test phase4
cargo test -p sn-server --test stage2_oauth
```

## 鉴权保护与限流

| 环境变量 | 默认值 | 用途 |
| --- | ---: | --- |
| `AUTH_LOGIN_MAX_FAILURES` | 5 | 同一账号或 IP 在锁定时间内允许的失败次数。 |
| `AUTH_LOGIN_LOCK_SECONDS` | 300 | 口令失败累计窗口和触发锁定后的等待秒数。 |
| `AUTH_RATE_LIMIT_PER_MINUTE` | 20 | 敏感认证入口共用的每 IP 每分钟配额。 |
| `RATE_LIMIT_USE_REDIS` | true | 共享 Redis 限流窗口；设为 false 时使用本地配额。 |


账号与授权快照缓存 120 秒。缓存读取故障时使用 PostgreSQL 验证账号状态、授权和令牌撤销记录。升级前已签发的令牌仅在 Redis 可核验旧黑名单时有效。修改既有授权或公开配置时若无法确认提交前的缓存清理，会回滚并返回 503。口令登录需要 Redis 记录失败次数和签发刷新令牌。

公开站点、启用的搜索引擎、公开 OAuth 提供商和当前桌面模板分别缓存 120 秒。修改配置时清除对应缓存及待回填凭据。安装 `pg_trgm` 需要数据库中的扩展文件及相应建扩展权限。迁移遇到权限不足会发出警告并保留搜索功能，管理员补齐权限后可单独执行 `0007_perf_indexes.sql` 中的索引安装块。

## 文件完整性、并发写入与消息投递

- 新登记的资源包含原始字节的十六进制 `sha256`，历史资源允许为空。普通上传、R2 直传完成、应用包中的文件及派生图片共用类型识别与校验。R2 直传完成时会下载一次对象，必要时使用 ETag 条件写入校正媒体类型。R2 浏览器直传的 CORS 规则应允许签名返回的请求头，包括活动文档的 `Content-Disposition`。[R2 条件写入说明](https://developers.cloudflare.com/r2/api/s3/api/#object-level-operations)
- 普通静态资源按内容前缀选择媒体类型。PNG、JPEG、WebP、GIF 可直接预览，HTML、JavaScript、SVG 等活动文档通过附件下载并附加 CSP 沙箱。网页壁纸继续通过专用 runtime 路由运行。
- 桌面配置返回 `version`。编辑时可以提交 `expectedVersion`，版本过期返回 409。切换激活或默认项也会推进被替换布局的版本。省略前置条件的客户端仍可按原方式更新。
- 云同步可提交 `expectedLatestId`。最新备份已变化时返回 409。对象键递归排序，数字按精确十进制值计算摘要，数组顺序保留；与最新备份内容相同且未改名时，只刷新同步时间。
- 消息入库后立即投递给本地订阅者，同时通过当前 Redis 命名空间的 `events:messages` 频道通知其他实例。Pub/Sub 断连时本地投递继续工作，订阅循环自动重连。跨实例断连期间的消息可从 `/message/list` 补读。
- 收到 SIGINT 或 Unix SIGTERM 后，服务停止接收新连接、结束消息订阅并停止后台重试和定时清理。已开始的 HTTP 请求、资源写入和 AI 流式结算完成后，进程关闭数据库连接池并退出。

## 接口权限目录

服务启动时在种子事务锁内读取编译生成的 OpenAPI。后台和用户端业务操作都在路由声明中用 `x-rbac` 指定业务分组和中文名称。用户端默认授权用 `userDefault: true` 标记。请求提取器用 Axum 匹配的路由模板和 HTTP 方法查询同一目录，例如 `GET:/users/{id}`。基础会话、个人账号安全、法务确认、公告收件箱和独立凭据接口保留各自的身份校验。

同步保留在用叶子的 UUID。公开或改为登录免权限的接口会软删除对应自动节点并移除角色关联。已经移出目录的空自动分组也会软删除。真正下线路由的叶子标为失效，保留审计记录。变更在同一事务内更新受影响账号的授权版本，并使用现有机制清理 Redis 快照。

内置 `user` 角色默认获得 25 个用户端权限，覆盖模型目录、个人密钥、用户对话、AI 搜索、绘图队列与健康状态、个人桌面配置、网站目录与标签、邀请码和积分。默认授权只在权限码首次进入数据库时建立，手工撤权后重启仍然有效。

网站分类树、用户端主题分类和壁纸分类可匿名读取。个人站内信、云同步、创建绘图任务、查看本人绘图任务和角色选项只要求有效登录。站内信和备份按所属账号过滤，绘图管理员保留跨账号查看能力。SSE 在投递前和空闲时复核会话，跨账号订阅还会复核超管身份。

本地联调用户端时，`apps/web` 的 Vite 代理可通过 `VITE_API_PROXY_TARGET=http://127.0.0.1:5152` 将 `/api` 请求转给 Rust 服务。
