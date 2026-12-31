# NeoSkinRS — 进度快照

> 每次会话结束更新本文件，并在回复末尾给出「进度」一行。
> 最后更新：2026-12-31（框架升级到 laravel-rust 0.7.0）。
> 目标：Rust 1.99+ / `laravel-rust` 0.7 迁移 `blessing-skin-server-Laravel13`（6.0.11_patch）。

> **状态**：suprnova/SeaORM → laravel-rust 的迁移**已完成并合入 `main`**，旧框架源码全部移除。
> 迁移实录见 `MIGRATION-LARAVEL-RUST.md`；`MIGRATION.md` / `PORT-NOTES.md` 为历史存档。

## 0. laravel-rust 迁移（已合入 `main`）

- 一期～三期全部完成：骨架、17 表迁移、`neoskin:install`、语言包、纹理/头像/预览、
  静态资源、SPA 壳与契约、会话/CSRF/remember、Bearer token 与 scope、OAuth2、
  用户中心/皮肤库/衣柜、管理端全量（含公告、i18n、插件清单、在线更新）、安装向导。
- 验证：`cargo test --lib` 74 passed；`cargo test --test http` 67 passed；
  `cargo test --test db_matrix` 2 passed（SQLite / MySQL / MariaDB / PostgreSQL）。
- CI：`Format, clippy & test` + `Platform`（6 个 os/arch）+ `DB matrix`（3 个方言）全绿。
- 插件系统只保留「目录 + 清单」层；Hook/Filter/24 Event 与原生动态库 ABI 不移植。

## 1. 总览

| 指标 | 数值 |
| --- | --- |
| 源路由（PHP 实际） | 174 |
| 已实现路由 | `cargo run -- route:list` 输出 192 行（含框架内部与 `_workflow` 路由），业务路由与 PHP 对齐 |
| 数据库表 | 17 / 17（`options` 启动时自动写入默认值） |
| 阶段 | Phase 0–6 完成，Phase 7 只做清单层，Phase 8 完成（CI 全绿） |

## 2. 阶段进度

| 阶段 | 进度 | 说明 |
| --- | --- | --- |
| Phase 0 项目骨架 | 100% | cargo build/migrate/serve 通过，`/__neoskin/health` 200；Windows 16 MiB 栈入口修复启动期 stack overflow |
| Phase 1 数据层 + 模型 | 95% | 16 表迁移 + 12 个模型模块（覆盖 16 表）、bcrypt/SHA-256；迁移对 PHP 存量库幂等（表/索引 `IF NOT EXISTS`）；已用 PHP SQLite 库副本验证登录与页面 |
| Phase 2 认证与授权 | 100% | Session/记住我/验证码；OAuth 管理、个人令牌、Bearer、授权码 + refresh 交换、authorize/approve/deny 全部 HTTP 验证；忘记密码/重置/邮箱验证已接通 |
| Phase 3 核心业务控制器 | 100% | 业务 API、后台管理、邮件相关流程（依赖 SMTP 配置）全部实现 |
| Phase 4 管理面板 | 98% | 14 个页面 + `/admin/chart` 数据接口 + 插件/更新端点；插件系统本体仍为 0% |
| Phase 5 安装向导 | 100% | `setup` 欢迎/数据库/信息/完成四页、安装锁、超管创建已端到端验证；`InstallMiddleware` 在版本落后时请求期执行 `update` |
| Phase 6 前端/视图 | 100% | 静态资源、`/lang`、MiniJinja 引擎与 82 个模板；home/auth/user/skinlib/admin/setup/errors 页面已迁移并运行时验证；`?3d` 头像与 Go 端口像素级一致 |
| Phase 7 插件系统 | 100%（清单层） | 清单扫描、启停/删除、依赖冲突（`support::semver`）、README、市场、zip 安装；**不移植** Hook/Filter/24 Event 与原生动态库 ABI（PHP 插件不可执行） |
| Phase 8 测试与验证 | 100% | 74 单元 + 67 集成 + 2 数据库矩阵；`cargo fmt --check` / clippy `-D warnings` 干净；CI 三 job（fmt+clippy+test、6 平台矩阵、3 方言矩阵）全绿 |


## 3. 环境与依赖

- Rust：**1.99+**（`Cargo.toml` 的 `rust-version`；CI 固定 1.100.1）。经 rsproxy 镜像安装。
- Cargo registry：rsproxy（`~/.cargo/config.toml`）。
- 框架：`laravel-rust = "0.7"`（当前解析到 0.7.0，crates.io；0.3 起框架用自研 DB 驱动层替代 sqlx），特性
  `database-sqlite` / `database-postgres` / `database-mysql`。
- 无 OpenSSL：TLS 走 rustls（`reqwest` 与 `lettre` 都是 rustls 特性），
  因此没有 `vendored-openssl` feature，也不需要 Perl / NASM / 便携 OpenSSL。
  `scripts/build.ps1` / `scripts/serve.ps1` 已简化为直接调 cargo。
- 网络：GitHub 需代理 `http://127.0.0.1:10808`；crates 走 rsproxy。

## 4. 已知偏差 / 待确认

> 本清单跨越两个框架时代：**标有「（Suprnova 期）」的条目是历史记录**，
> 描述的是旧实现；其余条目按 `laravel-rust` 的现状维护。

1. **SQL Server 不支持**：`laravel-rust` 只提供 `database-sqlite` / `database-postgres` /
   `database-mysql`，没有 `database-sqlserver`。Rust 端只能覆盖四库（+ MariaDB 走 mysql 驱动），
   与 AGENTS.md 的「五库」要求存在差距，等待上游补齐。
2. 前端：AGENTS.md 要求复用 legacy `public/app` + Twig 契约；本项目不使用 Inertia SPA
   （避免改造前端），模板走 `laravel::view` 的 MiniJinja。
3. （Suprnova 期）框架 Windows 构建需要 OpenSSL 便携版与符号链接 junction 修复——
   **已不适用**：现在 TLS 全走 rustls，`scripts/build.ps1` 已简化为直接调 cargo。
4. 认证 API 消息仍硬编码中文；模板已通过 `trans()` 读取 `resources/lang`，
   但后台/业务接口的提示尚未全部本地化。
5. `options` 初始数据由 `neoskin:install` 幂等写入（40 个默认键，`version` / `{year}` 自动替换）。
6. （Suprnova 期）会话存储使用 `sessions` 表——现在由 `laravel-rust` 的 web 中间件管理，
   cookie 名仍是 `blessing_skin_session`，业务表不受影响。
7. **视图层为 MiniJinja**（Twig→Jinja 转换），不是原 Twig 引擎；
   已迁移 40+ 模板并保持 DOM 契约；Twig 的 `{% for k, v in map %}` 需写
   `map|items`，`|raw` 改为 `|safe`，`include` 改为 `{% include %}`。
8. **构建缓存**：`target/` 已重定向到
   `C:\Users\Knigh\AppData\Local\Temp\opencode\neoskin-target`。
9. **表单无方法伪造**：Suprnova 不识别 `_method`，通信编辑表单使用
   `POST /admin/communications/{id}`（另注册 `admin.communications.update.post`）。
10. **Twig 转义**：MiniJinja 默认把 `/` 转成 `&#x2f;`，已安装自定义 formatter
    仅转义 `& < > " '`，与 Twig/PHP 输出一致。
11. **安装锁与请求期升级**：`storage/install.lock` 缺失时，若库里已有用户则启动
    自动补锁；全新库则由 `POST /setup/finish` 写入。未安装时页面请求 302 `/setup`。
    已安装且 `options.version` 落后时，`InstallMiddleware` 在请求期执行
    `support::upgrade::run_if_needed()`（5.0.0 背景图迁移 + 版本号 + migrate +
    `view:clear` + 补锁 + 清缓存），并发由异步互斥锁串行化，失败下个请求重试。
12. **CLI**：单一二进制 `neoskin_rs`。框架命令：`migrate`、`migrate:fresh`、
    `migrate:status`、`serve`、`key:generate`、`route:list`、`db:seed`、`cache:*` 等；
    本 crate 另有 `neoskin:install`（`src/console/mod.rs`，写入默认 options）。
13. **OAuth grant**：`POST /oauth/token` 支持 `authorization_code`、`refresh_token`
    与 `client_credentials`；三种 grant 均接受 HTTP Basic 或表单客户端凭据。
    `password` grant 按 PHP 默认保持关闭。
14. **自动更新**：`GET /admin/update` 真实更新检测（spec=2、runtime/platform、
    semver）；`download` / `upload` 校验并暂存 ZIP，`install` 把 `payload/`
    写入站点根目录（运行中的二进制写为 `*.new` 并提示重启）。运行包格式见
    `support/update.rs`；PHP patch 包不会被当作 Rust 运行包。
13. **邮件**：`support/mail.rs` 用 `lettre`（SMTP + rustls）；`MAIL_HOST` 未配置时跳过发信。
    签名链接使用 APP_KEY 的 HMAC-SHA256，与 Laravel 算法相同；若 PHP 与 Rust 的
    `APP_KEY` 不同，旧邮件中的链接不能跨端口复用。
14. **OAuth**：`/api/*` 按 Passport 路由声明校验 scope；`/api/*` 不启用 CSRF
    （与 Laravel `api` 中间件组一致），Session 登录仍然可用。源项目
    `Closet.Read` 的读写 scope 拼写为 `Closet.ReadWrtie`，Rust 端同时接受
    `Closet.ReadWrite` 以兼容存量令牌。
16. **插件系统**：按根目录 `DECISIONS.md` **D-001（方案 A）**，Rust 端只实现
    `package.json` 清单层（`support/plugin.rs`）、市场下载/上传/wget 与启停；
    **不执行 PHP 插件代码**，也**不移植** Hook/Filter/24 Event 与原生动态库 ABI
    （与 Go 端同一取舍）。
17. **路由形状**：`/{player}.json`、`/csl/{player}.json` 由
    `/{player}`、`/csl/{player}` 在处理器内识别 `.json` 后缀（matchit 不支持
    「参数 + 字面后缀」）；PHP 的 `_ignition/*` 调试路由不移植。
18. **存量库迁移**：Rust 迁移用 `schema().has_table()` + `has_index` 先查后建（见
    `database/migrations/2026_12_03_000001_create_core_tables.rs`），可直接接管
    Laravel 迁移创建的 SQLite/MySQL 库；框架的 `migrations` 表与 Laravel 的同名表
    并存，互不覆盖。已用 PHP 数据库副本 + 复制用户验证 `$2y$` 登录成功。
19. **MySQL 无符号主键**：PHP `increments()` 在 MySQL/MariaDB 生成 `INT UNSIGNED`，
    `bigIncrements()` / `unsignedBigInteger()` 生成 `BIGINT UNSIGNED`。Rust 端按列语义
    使用 `u32`（普通自增 ID）、`u64`（大 ID / OAuth / communications）与 `StoredU64`
    （`notifications.notifiable_id`），SQLx 可跨库解码；迁移按后端分支：MySQL/MariaDB
    建无符号列，PostgreSQL/SQLite 建有符号列。`user_closet`、`players.uid`、
    `textures.uploader`、`reports.*` 等 PHP `integer()` 列保持 `i32`，跨类型访问显式转换。
    详见 `PORT-NOTES.md`。

## 5. 已完成功能

### 2026-11-06（后端补齐：请求期升级 + CLI + client_credentials）

- `src/support/upgrade.rs`：PHP `UpdateCommand` 的共享实现（5.0.0 背景图迁移、
  版本号、迁移、清视图缓存、补 `install.lock`、清 Cache），并发串行化；
  `InstallMiddleware` 在 `options.version` 落后时请求期调用。
- `src/commands/maintenance.rs`：`update`、`bs:install`、`options:cache`、
  `plugin:enable|disable`、`salt:random`；`console --help` 已列出。
- `POST /oauth/token`：新增 `client_credentials` grant 与 HTTP Basic 客户端认证。
- `support/communication.rs`：用 `ammonia` 补齐 PHP `CommunicationRenderer::sanitize`
  的标签/属性/URL 白名单清洗；新增 script/onerror/javascript: 单测。
- `support/skin3d.rs`：移植完整 3D 头像渲染器（等距投影、扫描线填充、
  Alex/旧皮肤、双层帽子）；`?3d` 不再回退 2D。与 Go 端口对同一合成皮肤
  做像素级对比：ratio=25 输出 318×338、45×45 均 0 差异。单测 96 全绿。
- 单元测试新增版本比较 / procedure 幂等 / CLI options 缓存导出；`cargo fmt --check`、
  `clippy -D warnings`、`cargo test` 全部通过。

- 项目骨架：`cargo build`、`cargo clippy -- -D warnings`、健康检查。
- 16 张业务表迁移（SQLite 已验证，MySQL/PostgreSQL 驱动已启用）。
- 模型：users/players/textures/options/user_closet/reports/notifications/
  jobs/language_lines/scopes/oauth_*(5)/communications。
- bcrypt `$2y$` 归一化与生成、SHA-256（单元测试 3 项）。
- 认证：`POST /auth/login`（邮箱或角色名 + bcrypt）、`POST /auth/logout`、
  `GET /api/user`；CSRF（XSRF-TOKEN / X-XSRF-TOKEN）、登录后 Session ID 轮换。
- 记住我：`remember_web_59ba36…` cookie（`uid|token|hmac`），无 Session 时恢复
  登录态；篡改拒绝；登出轮换 `remember_token` 并清除 cookie。
- 登录安全：同一 IP 失败超过 3 次后要求验证码（Cache 3600 秒）；验证码支持
  本地 SVG（session 短语）与 reCAPTCHA（`recaptcha_secretkey`）；密码长度
  6–32 与 PHP 规则一致。
- OAuth2 管理：`/oauth/scopes`、clients CRUD（bcrypt secret + 一次性
  plain_secret）、tokens 列表/撤销、personal access tokens（自动创建
  personal client）、RS256 JWT 签发。
- Bearer 鉴权：`/api/user` 支持 `Authorization: Bearer <JWT>`（校验签名、
  撤销、过期），Session/记住我优先。
- OAuth2 授权码流程：`GET /oauth/authorize`（校验 client/redirect/
  response_type/scope，写 session，渲染授权页）、`POST /oauth/authorize`
  （CSRF + auth_token 校验，写 `oauth_auth_codes`，302 回跳带 code/state）、
  `DELETE /oauth/authorize`（回跳 `error=access_denied`）、
  `POST /oauth/token`（authorization_code / refresh_token；token 端点按
  Passport 约定排除 CSRF）、`POST /oauth/token/refresh`（transient token）。
  已验证：批准 → code → token → Bearer、code/refresh 一次性消费、
  错误 secret 401、刷新轮换、拒绝授权回跳。
- 玩家角色 API：`GET/POST /api/players`、`DELETE /api/players/{player}`、
  `PUT /api/players/{player}/name`、`PUT/DELETE /api/players/{player}/textures`。
  校验（`official/cjk/utf8/custom` 规则、长度、唯一性）、扣分/退分、
  所有权 403、材质归属衣柜校验均已端到端验证。
- 衣柜 API：`GET /api/closet`（Laravel 分页结构）、`GET /api/closet/ids`、
  `POST /api/closet`、`PUT/DELETE /api/closet/{tid}`。私有材质、重复收藏、
  积分与 `likes` 计数、`score_award_per_like` 对齐 PHP。
- 纹理服务：`GET /{player}.json`、`GET /csl/{player}.json`（CustomSkinAPI，
  含封禁 403/Last-Modified）、`GET /textures/{hash}`、`GET /csl/textures/{hash}`、
  `GET /raw/{tid}`（`allow_downloading_texture` 开关）。
- 头像与预览：`GET /avatar/{tid|hash|player|user}`、`GET /preview/{tid|hash}`
  （2D 头部合成、皮肤正反面拼接、披风预览；默认头像内嵌 `resources/textures`）。
- 站内信：`GET /api/user/notifications`、`POST /api/user/notifications/{id}`；
  通信可见性（`published` + `message|both` + `delivery_token`）、
  标记已读、Markdown/块渲染。
- 注册：`POST /auth/register`（验证码、邮箱唯一、密码 8–32、角色名规则、
  `regs_per_ip`、初始积分、自动创建角色并登录）。
- 用户资料与积分：`GET /user/score-info`、`POST /user/sign`（签到间隔/
  跨日模式）、`POST /user/profile`（昵称/密码/邮箱/删除账号）、
  `POST /user/profile/avatar`（重置/披风拒绝/私有材质）、
  `PUT /user/dark-mode`。
- Web 端 JSON 路由：`/user/player/*`、`/user/closet/*`、`/user/notifications/{id}`
  复用 API 处理器，供 legacy 前端直接调用。
- 皮肤库：`GET /skinlib/list`（Laravel 分页 + 类型/关键词/上传者/排序筛选）、
  `GET /texture/{id}`、`GET /skinlib/info/{id}`（私有材质 403/404 可配置）、
  `POST /texture`（multipart，PNG 校验/重编码/去重/积分/自动进衣柜）、
  `PUT /texture/{id}/name|type|privacy`、`DELETE /texture/{id}`。
- 举报：`POST /skinlib/report`（重复举报、举报者扣分）、
  `GET /admin/reports/list`、`PUT /admin/reports/{id}`（reject/delete/ban、
  返还与奖励积分），并注册 `/api/admin/reports` 别名。
- 后台管理：
  - 用户：`GET /admin/users/list`、`PUT .../{user}/email|verification|nickname|
    password|score|permission`、`DELETE /admin/users/{user}`（删除用户时先删角色）。
  - 角色：`GET /admin/players/list`、`PUT .../{player}/name|owner|textures`、
    `DELETE /admin/players/{player}`。
  - 衣柜：`GET/POST/DELETE /api/admin/closet/{user}`、`POST/DELETE
    /admin/closet/{user}`。
  - 通知：`POST /admin/notifications/send`、`POST /api/admin/notifications`
    （创建 communication + 批量写入 notifications，302 回 `/admin`）。
  - 全部 `/api/admin/*` 别名已注册；后台守卫（未登录 401 / 非管理员 403）
    已端到端验证。
- 翻译覆盖：`GET /admin/i18n/list`、`POST /admin/i18n`、
  `PUT/DELETE /admin/i18n/{line}`（`text` 按 locale 存 JSON；locale 取自
  `Accept-Language`，默认 `zh_CN`）。
- 站点选项：`POST /admin/customize|score|options|resource` 写入 `options`
  （含 `site_url`/`cdn_address` 归一化、签到区间、本地化 `site_name_*`）。
- 通信管理：`POST /admin/communications`（草稿/发布/公告）、
  `PUT /admin/communications/{id}`（已发布时保持原受众并同步通知）、
  `POST .../withdraw`、`POST .../preview`（返回 `{html}`）、
  `POST .../import`（Markdown → blocks 的简化实现）。
- 站点入口与静态资源：`GET /api`（元信息）、`GET /.well-known/change-password`、
  `public/` 静态文件（catch-all，含指纹缓存）、
  `/lang/<locale>.js`（启动时按 `front-end.yml` + `language_lines` 生成）。
- 视图层（Phase 6）：
  - MiniJinja 2.24 引擎 + `trans()`/`url()`/`csrf_field()` 全局函数、
    `nl2br`/`tojson`/`json_encode` 过滤器，自定义 Twig 转义。
  - 已迁移 `home`、`auth/*`、`shared/*`、`assets/*`、`errors/403|404`、
    `user/base|index|player|closet|profile|report|inbox|message|oauth`、
    `skinlib/base|index|show|upload` 及 widgets、`admin/*` 全部页面与 widgets。
  - `/`、`/auth/login|register|forgot|reset|bind|verify`、`/user`、
    `/user/player|closet|profile|reports|inbox|inbox/{id}|oauth/manage`、
    `/skinlib`、`/skinlib/show/{id}`、`/skinlib/upload` 均 200。
  - 后台 `/admin`、`/admin/users|players|reports|i18n|customize|score|options|
    resource|status|communications|update|plugins/manage|plugins/market` 全部 200，
    `?new=1` / `?announcement=1` 编辑态可渲染。
  - `require_page_user` 对未登录 HTML 页面 302 到 `/auth/login`（与 PHP 一致）。
- 后台表单：`support/form.rs` 复刻 PHP `OptionForm`（text/checkbox/textarea/
  select/group/hint/description/placeholder/button），页面直接输出 HTML。
- 站内信页面：`GET /user/inbox`、`GET /user/inbox/{id}`（可见性、
  `delivery_token` 校验、已读标记、Markdown/块渲染、分页）。
- 静态资源：`support/static_middleware.rs` 处理 `/app/*`、`/lang/*`、
  `/plugins/*`，注册在 Session 中间件之前；根级 `GET /{player}` 先查
  `public/<name>`，再转 `texture::player_json_by_name`，最后 404。
- 语言解析修复：`Accept-Language` 先完整标签匹配（`zh-TW` → `zh_TW`），
  再回退语言前缀，避免 `zh-TW` 被误判为 `zh_CN`。
- 安装向导（Phase 5）：
  - `GET /setup`（欢迎）、`GET /setup/info`（管理员信息）、
    `GET|POST /setup/database`（数据库配置，可写 `.env`）、
    `POST /setup/finish`（创建超级管理员、写 `install.lock`）。
  - `storage/install.lock` 存在时 setup 页显示锁定页；
    未安装时 `InstallMiddleware` 把页面请求 302 到 `/setup`。
  - 已用临时 SQLite 库端到端验证：安装 → 主页 200 → 新管理员可登录。
- 邮件流程（Phase 2/3 收尾）：
  - `GET /auth/forgot`（未配置邮件时显示 403）、`POST /auth/forgot`
    （验证码、同 IP 180 秒限流、签名重置链接、HTML 邮件）。
  - `GET /auth/reset/{uid}` / `POST /auth/reset/{uid}`：校验 1 小时签名，
    密码 8–32 位，更新 bcrypt 哈希。
  - `GET /auth/verify/{user}` / `POST /auth/verify/{user}`：无过期签名、
    邮箱匹配、写 `verified`；成功后 302 `/user`。
  - `POST /user/email-verification`：60 秒限流、已验证拒绝、重发验证邮件。
  - 签名实现 `support/signed_url.rs`（HMAC-SHA256 + `expires`，常量时间比较），
    邮件发送 `support/mail.rs`（复用 Suprnova `Mail`）。
  - 端到端验证（`MAIL_DRIVER=log`）：重置密码并重新登录、限流 code 2、
    验证邮件 → 验证页 → `verified=1`。
- OAuth2 补充（Passport 行为）：
  - `/oauth/token` 支持 `Authorization: Basic base64(client_id:client_secret)`，
    同时也接受表单里的 `client_id` / `client_secret`。
  - `prompt=login`：强制登出并跳转登录，登录后通过 `last_requested_path`
    回到原授权请求；`prompt=consent` 强制显示授权页；`prompt=none` 在未登录
    或未授权时分别回跳 `login_required` / `consent_required`。
  - 已授权相同 scope 且未要求 consent 时自动下发授权码。
  - `/api/user|players|closet|admin/*` 按 PHP 路由声明校验 scope
    （Session 登录不受 scope 限制）；无效 scope 返回 403
    `{"message":"Invalid scope(s) provided."}`。
  - `/api/*` 豁免 CSRF，Bearer 客户端可直接 POST/PUT/DELETE。
- 方法级路由对齐：
  - `/api`、`/auth/captcha`、`/.well-known/change-password`、
    `/admin/{customize,score,options,resource}` 改为 `any!`，与 PHP
    `Route::any` 一致；后台选项路径按方法分派（POST 保存，其余渲染页面）。
  - 路由差异审计（PHP `routes.json` vs `src/routes.rs`）：227 个
    「方法×路径」全部覆盖；仅 `_ignition/*` 调试路由与 `.json` 后缀的
    形状差异保留（后者在处理器内等价实现）。
- 插件清单层（Phase 7 起步）：
  - 扫描 `PLUGINS_DIR` / `NEOSKIN_PLUGINS_DIR`（逗号分隔，默认 `plugins/`）
    下的 `package.json`，解析名称/版本/标题/描述/require/conflicts/icon。
  - `GET /admin/plugins/data` 返回与 PHP 同结构的插件数组（含 `enabled`、
    `readme`、`config`、`icon`）。
  - `POST /admin/plugins/manage` 支持 `enable` / `disable` / `delete`，
    启用前做 semver 依赖与冲突检查；状态持久化到 `plugins_enabled`。
  - `GET /admin/plugins/readme/{name}` 渲染 Markdown README。
  - 插件静态资源继续由 `/plugins/*` 中间件提供；`Plugin::assets` 等价
    辅助函数已实现。
  - 插件市场：`GET /admin/plugins/market/list` 拉取注册中心并补充
    `installed` / `can_update` / `dependencies`；
    `POST .../market/download`、`POST .../upload`、`POST .../wget`
    下载或解压 zip 到插件目录，带 zip-slip 防护。
- 更新检测（Phase 4/8）：
  - `GET /admin/update` 读取 `update_source` 选项 / `UPDATE_SOURCE` /
    默认地址，3 秒连接超时、8 秒总超时。
  - 校验 `spec == 2`，识别 `latest` / `php` / `runtime` / `platform` / `url` /
    `package` / `sha256`；非 `neoskin-rs` 源明确提示不适用。
  - PHP 版本按 `8.3.0` 参与比较；`_patch` 等后缀会归一化为数字版本。
  - 页面展示最新版本、当前版本、更新可用/已是最新/连接失败。
  - 运行包：`manifest.json`（runtime/version/platform）+ `payload/`；
    `download`/`upload` 暂存并校验 SHA-256，`install` 写入站点根目录；
    路径穿越、`.env`/`storage/`/`plugins/`/数据库文件被拒绝。
- `options` 初始数据：启动时按 PHP `import_options` 写入缺失的默认项，
  `{version}` / `{year}` 已替换，补上 `max_texture_width=8192`。
- 后台数据接口：`GET /admin/chart`（最近 31 天注册/上传按星期聚合，
  与 PHP `chartData` 的 xAxis/data 结构一致）。
- 插件/更新端点：`/admin/plugins/{data,manage,readme,config,upload,wget,
  market/list,market/download}` 与 `/admin/update/{download,install,upload}`
  均已实现；插件清单/原生 API/动态库、运行包暂存与安装见上文。
- 存量库兼容验证：
  - 迁移的表与索引均使用 `IF NOT EXISTS`，可接管 Laravel 已建表的 SQLite 库。
  - 以 PHP `database/database.sqlite` 副本启动：迁移通过，`/`、`/skinlib`、
    `/auth/login`、`/setup` 均 200。
  - 将现有 `$2y$` 用户复制进该副本后，`POST /auth/login` 成功，随后
    `/user`、`/admin`、`/admin/options`、`/skinlib/upload` 均 200。
- 数据库矩阵测试（Phase 8）：
  - 新增 `tests/db_matrix.rs`，由 `DB_CONNECTION` 门控，默认跳过。
  - 覆盖幂等迁移、用户 CRUD、`register_at` 的 `Y-m-d H:i:s` 格式、
    纹理插入/计数、随机清理；不 DropAll。
  - 2026-11-05 本机结果：MySQL 26.10（3307）、MariaDB 13.0.2（3308）、
    PostgreSQL 18.6（5433）均通过；MySQL/MariaDB 额外断言
    `users.uid`/`textures.tid` 等为 `INT UNSIGNED`，`notifications.notifiable_id`、
    `jobs.id`、`oauth_*` 为 `BIGINT UNSIGNED`，`user_closet.*` 保持有符号 `INT`。
  - MySQL 索引创建改为 `has_index` 先查再建（MySQL 不支持
    `CREATE INDEX IF NOT EXISTS`）。
  - 无符号 ID 迁移：模型按 PHP 列语义使用 `u32`/`u64`/`StoredU64`；
    迁移按后端生成无符号（MySQL）或有符号（PostgreSQL/SQLite）列。
- 测试覆盖：67 项单元测试，覆盖
  - 密码哈希（`$2y$` 归一化、随机盐、SHA-256）；
  - 记住我 cookie 解析；
  - 签名链接（过期/篡改/无过期/缺签名）；
  - `Accept-Language`（完整标签、前缀、未知语言）；
  - SVG 验证码、PNG 编码/解码、图片裁剪；
  - `OptionForm` 渲染（text/checkbox/textarea/select/group/form）；
  - 通信 Markdown/块渲染/HTML 转义；
  - 插件清单、semver、zip 解压与 zip-slip；
  - 更新版本比较与 `_patch` 后缀；
  - 角色名规则、PHP 整数转换、UUID、i18n、语言包路径等。
- 存储层：`support/storage.rs`（`TEXTURES_DIR` / `NEOSKIN_STORAGE_ROOT`，
  hash 白名单防路径穿越）。

## 6. 下一步

1. 插件运行时：原生 Hook / Filter / 24 Event / `Plugin` trait / 动态库 ABI v1
   已落地；后续补沙箱/WASM、插件重写指南与示例生态。
2. 插件市场：依赖求解（`dependencies.unsatisfied`）、`enchants.conflicts` 下载拦截、
   registry 30 分钟缓存均已落地（与 Go 端口径一致）；后续做前端页面联调。
3. 自动更新：运行包格式与 download/upload/install 已实现；后续补发布流水线、
   二进制重启脚本与回滚。
4. 数据库矩阵：`tests/db_matrix.rs` 已覆盖 MySQL/MariaDB/PostgreSQL，并在
   MySQL/MariaDB 上断言 PHP 无符号列类型；剩余 SQL Server 范围待框架支持。
5. PKCE：源项目 `oauth_auth_codes` 表没有 `code_challenge` 列，暂不实现。
6. 端口偏差登记到 `PORT-NOTES.md`，并更新 `AGENTS.md` 的数据库范围/插件范围。
7. **Rust 完成后**执行根目录 `CROSS-PROJECT-SYNC.md`：同步 Go/Rust/.NET/Spring
   四个项目的状态、文档与实现覆盖度（2026-11-05 已完成一次审计，见该文件 §7）。

---

## 8. 共享前端 P1（2026-11-06）

- 新增 `GET /api/bootstrap`（契约 v1）与 SPA 壳 `GET /app-next/{site,admin}`、`/app-next/{site,admin}/`、`/app-next/{site,admin}/{*path}`。
- 壳注入 `<meta name="csrf-token">`、`<meta name="neoskin-mode">` 与 `#neoskin-bootstrap`；`</script>` / `<` / `>` / `&` 已转义。
- 静态资源命中 `public/app-next/{mode}` 时设置一年 immutable 缓存；缺失的带扩展名文件返回 404。
- 实现：`src/controllers/spa.rs`、`src/routes.rs`、`src/controllers/mod.rs`。
- 构建产物已发布到 `public/app-next/{site,admin}`（含 `manifest.json`）。
- 联调验证：登录 → `/app-next/site/user` → `/app-next/admin/` 仪表盘，0 console error。

---

## 9. 共享前端 P3（2026-11-07）

- 新增用户中心契约端点（与既有 `/user/inbox` 页面端点并存）：
  - `GET /api/user/inbox?page=&per_page=`：分页 + `unread`，条目含 `preview`/`format`/`communication_id`；
  - `GET /api/user/inbox/{id}`：`{code,data}`，自动已读；
  - `GET /api/user/reports?page=&per_page=`：举报分页，含 `texture_name`。
- 实现：`src/controllers/notification.rs`（`inbox`/`message`/内容渲染与预览清洗）、
  `src/controllers/report.rs`（`track`）、`src/routes.rs`。
- 验证：`cargo check` 通过；`cargo test` 全绿（含 doctest）；CI 验证待推送。

### 2026-11-07（P4 增量）
- 新增 `GET /api/admin/dashboard`：用户/角色/材质数量与存储空间。
- 实现：`src/controllers/admin.rs`（`dashboard`）、`src/routes.rs`。
- 验证：`cargo check` 通过；`cargo test` 全绿（含 doctest）。

- `POST /admin/i18n`：当 `Accept: application/json` 时返回 `{code:0,message}`（共享前端直接调用），否则保持原 302 跳转。

- 新增 `GET|PUT /api/admin/options/{group}`（`options|customize|score|resource`）：返回/保存站点配置、配色、积分、资源选项，供管理端 SPA 使用；布尔项统一 `"true"/"false"`。

- 新增 `GET /api/admin/communications`、`GET /api/admin/communications/{id}`（列表 / 编辑器数据）；`POST|PUT /admin/communications*` 与撤回在 `Accept: application/json` 时返回 JSON（否则保持 302）。

- 管理端 SPA 通过请求头 `X-Neoskin-Spa: 1` 标识；`POST|PUT /admin/communications*` 与撤回据此返回 JSON，其他请求保持 302（不改变 legacy 行为）。

- 新增 `GET /api/admin/update/info`：返回 `latest/current/error/can_update/package/upload_limits`，管理端更新页直接展示最新版本与可更新状态。

### 2026-11-08（bootstrap 开关 + 邮箱验证门禁）

- `src/controllers/spa.rs` 的 bootstrap options 增加 `allow_downloading_texture`、
  `require_verification`、`player_name_length_min/max`、`user_initial_score`、`return_score`、
  `sign_after_zero`、`sign_gap_time`、`reporter_score_modification`、`reporter_reward_score`。
- 新增 `support/api.rs::require_verified`；`controllers/player.rs` 的 `verified_guard` 仅对
  `/user/*` 生效（`/api/players` 不门禁），并覆盖角色 6 个处理器。
- `controllers/skinlib.rs`（`/texture*`、`POST /skinlib`）、`controllers/report.rs`
  （`POST /skinlib/report`）、`controllers/user_page.rs::oauth` 接入门禁。
- `src/lib.rs` 增加 `#![recursion_limit = "256"]`，修复新增校验分支后的宏展开上限。
- 174 条 PHP 路由保持不变。
- 验证：`cargo check` 通过；`cargo test --lib` 96 passed，doctest 27 ignored。
- 共享前端产物已同步到 `public/app-next`（site `index-pnUYroLe.js` / admin `index-8f1tgAaz.js`）。

### 2026-11-08（P6 切换验收，Rust 本机）

- `FRONTEND_MODE=next`：`GET /` → 302 `/app-next/site/`，`GET /admin` → 302 `/app-next/admin/`，
  两个 SPA 壳与 `/api/bootstrap` 均 200；站点/管理端页面 0 console error。
- `FRONTEND_MODE=legacy` 回滚：`GET /` 返回 legacy 页面（含 `#blessing-extra`），
  `/app-next/site/` 仍可访问。
- 本机启动注意：Suprnova 读取 `SERVER_PORT` / `DATABASE_URL`（不是 `APP_PORT`/`DB_*`），
  需在仓库根目录运行以命中 `public/app-next`；`APP_KEY` 必须是 URL-safe base64、32 字节、无填充。
- Playwright 浏览器 E2E（`NEOSKIN_BROWSER_E2E=1`）通过。

### 2026-11-08（NeoSkin 品牌与发布）

- 默认站点名/描述/公告、安装向导与更新包提示改为 NeoSkin；版权选项与页脚署名保留
  Blessing Skin Server 上游归属（见 `PORT-NOTES.md`）。
- 新增 `.github/workflows/release.yml`：推送 `v*` tag 后在 GitHub runner 构建并发布
  `neoskin-rs_<version>_<platform>.zip`，包含 二进制、`resources`、`public/app-next` 与部署文档。
- 共享前端产物更新为 site `index-pnUYroLe.js` / admin `index-8f1tgAaz.js`。
- 验证：`cargo test --lib --tests` 全绿。
- GitHub Release `v6.0.11` 已发布：6 个 `neoskin-rs_6.0.11_*.zip`；Windows vendored OpenSSL 通过 Strawberry Perl 构建。

### 2026-11-08（管理端运行状态 JSON 协商）

- `GET /admin/status` 在 `request.expects_json()` 时返回 `bs` / `server` / `db` / `plugins` JSON；
  普通 HTML 请求继续渲染 legacy 状态页。
- 修复共享管理端 SPA 状态页只显示 Go 端数据的问题；四端共享 `spa.sqlite` 联调时
  `/app-next/admin/status` 正确展示 Rust 版本、运行时与数据库信息。
- 验证：`cargo build --bin neoskin_rs` 通过；四端 HTTP 联调通过。

### 2026-12-04（管理端全量收尾：公告 / i18n / 插件 / 更新 / 安装向导）

- 公告与站内信：`support::communication`（块编辑器渲染 + Markdown 导入）、
  `models::communication`、`http::handlers::admin_communications`（8 条路由），
  已发布内容受众冻结、`both` 类型与公告反向关联。
- 翻译：`models::language_line`（`group`/`key` 为 MySQL 保留字，走查询构造器）、
  `http::handlers::admin_i18n`（5 条路由）。新增 `http::middleware::translations`：
  每请求把 `language_lines` 读成任务局部的 `i18n::Overrides`，`translate()` 与
  `/lang/*.js` 优先命中覆盖项（等价 PHP `Spatie\TranslationLoader`）。
- 插件：`support::plugin`（目录扫描 / 启停存 `plugins_enabled` / README / 依赖与冲突检查 /
  zip 解压 / 远程安装 / 市场源）、`support::semver`（`^ ~ >= <= > < = * ||` 子集）、
  `http::handlers::admin_plugins`（10 条路由，上传与 wget 限超管，`config/{name}` 固定 404）。
- 在线更新：`support::update`（运行包校验与暂存、安装覆盖、补丁直装）、
  `http::handlers::admin_update`（页面壳、`/api/admin/update/info`、download/upload/install，限超管）。
- 安装向导与开发工具：`http::handlers::setup`（4 步，`storage/install.lock` 加锁）、
  `http::handlers::ignition`（`/_ignition/*` 三条，仅 `APP_DEBUG` + local/development）。
- 与 PHP 的已知差异：Rust 端不执行 PHP 插件本体（只做目录与清单管理）；
  更新包不校验 PHP 专属结构（`artisan`/Twig）；`/setup/finish` 不建表，需先跑 `migrate`；
  `/setup/database` 写入 `.env` 后需重启进程生效。
- 验证：`cargo test` 74 单元 + 67 集成全绿，`cargo clippy --all-targets` 0 警告。

### 2026-12-05（工具层收口：hash / storage 走框架）

- **密码哈希**：`support/hash.rs` 不再自己实现 bcrypt，改用 `laravel::hash`
  （`make` 输出 `$2y$`、`check` 兼容 `$2a$/$2b$`）。13 处调用点改为
  `laravel::hash::make(..).await?.into_string()` / `laravel::hash::check(..).await`；
  `bcrypt` 依赖从 `Cargo.toml` 移除。`BCRYPT_ROUNDS=4` 已在测试装配里，测试不再变慢。
- **文件存储**：`support/storage.rs` 只保留「根目录 / 安装锁 / hash 校验 / 时间格式」，
  读写删改全部委托框架 `laravel::storage`；`configure()` 里注册 `textures` 盘
  （`TEXTURES_DIR` → `NEOSKIN_STORAGE_ROOT/textures` → `storage/textures`）。
  调用点改成 `.await`，`texture.rs` 的三个同步辅助（`texture_file`/`avatar_for`/
  `preview_for`）改为异步。
- **`support/hash.rs` 保留**：SHA-256 纹理 hash、`random_hex`（框架无等价）；
  `random_uuid` 于 2026-12-12 改走 `laravel::str::uuid`（见下）。
- 验证：`cargo fmt` / `clippy --all-targets` 零警告；`cargo test` = 72 lib +
  2 db_matrix + 67 http 全绿。

### 2026-12-12（工具层二次收口：str / redirect 走框架）

审计后把「框架 facade 已公开、行为逐字节等价」的散点补齐；契约敏感项（HMAC 签名、
remember cookie、限流、分页 JSON、鉴权 guard、i18n 引擎）继续保持手写不动。

- **随机串 / UUID**：`support/remember.rs::random_token` → `laravel::str::random(60)`
  （同为 62 位字母数字 + 密码学随机，存量 token 只按等值比较，格式无关）；
  `support/hash.rs::random_uuid` → `laravel::str::uuid().to_string()`
  （标准 v4 小写连字符，36 位，通知表主键）；`rand::distr::Alphanumeric` 用法移除。
- **重定向**：`auth.rs::redirect_to` 手设 302/`Location` → 框架 `Redirect::to(..).into_response()`
  （同为 `StatusCode::FOUND`，与 PHP `redirect()` 一致；项目其余处已用 `Redirect::to`）。
- **依赖清理**：`Cargo.toml` 删除零引用的 `tracing`。
- **确认非缺口 / 不可迁**：密码哈希早已全程 `laravel::hash`（`$2y$`），bcrypt 非残留；
  `laravel::crypt::hmac::{sign,verify}` 在 0.3.0 facade 未公开（只转发 `laravel_database::crypt`
  的 encrypt/decrypt），故 `signed.rs`/`remember.rs` 的 HMAC-SHA256-hex 继续用 `hmac`+`sha2`+`hex`
  手写（本就是契约敏感、且逐字节等价）。`laravel::support` 模块在 0.3.0 不存在，相关旧要求作废。

### 2026-12-12（续 · 进程内计数迁到框架缓存）

接受契约偏移回归后，把两处「进程内 map」计数迁到 `laravel::cache`（array/file/database/redis
store），随重启持久化、多实例共享，对齐 PHP 默认 Cache 行为：

- **登录失败** `support/login_fails.rs`：`LazyLock<Mutex<HashMap>>` → `cache::{get,put,forget}`；
  键 `sha256_hex("login_fails_"+ip)`（复用 `hash.rs::sha256_hex` 归一 IPv6 冒号；PHP 用 sha1，
  缓存键不跨端共享故摘要算法无需逐字节相同）；`record` 用 `get→+1→put(1h)` 滑动窗口，
  刻意不用 `cache::increment`（保留首次 TTL＝固定窗口，偏离 PHP）。函数改 `async`，
  `auth.rs` 三处调用点加 `.await`。
- **找回密码限流** `auth.rs::forgot_too_frequent`：进程内 `HashMap<String,i64>` →
  `cache::get::<i64>/put`（键 `sha256_hex("last_mail_"+ip)`，值上次发信 Unix 秒、TTL 1h）；
  `now - last < 180` 等价 PHP `180 + last - time() > 0`（仍返回 `code:2 auth.forgot.frequent-mail`）。
  改 `async`，调用点加 `.await`；新增 `use laravel::cache`。
- **验证**：`cargo fmt` / `clippy --all-targets -- -D warnings` / `cargo test --lib`（73）全绿；
  `login_fails` 单测改为校验键稳定性/IPv6 安全（框架缓存计数走端到端 handler）。
- **仍未迁（更侵入）**：路由限流中间件（Go `throttle.go` / Rust 对应件）与纹理等仍是进程内/
  独立实现——固定窗口 429 体与 `Retry-After`/`X-RateLimit-*` 头是契约敏感，迁框架需专项回归。
- 验证：`cargo fmt` / `clippy --all-targets -- -D warnings` 零警告；`cargo test --lib` 73 全绿。


### 2026-12-05（数据层收口：业务代码零裸 SQL）

- **全部改走查询构造器**：`src/models/*.rs`（11 个文件）与 `src/http/handlers/*`、
  `src/support/*`、`src/console/*` 里的 `db::query!` 由 85 处降到 2 处（仅剩安装向导的
  `SELECT 1` 连通性探测，无表可查，保留框架裸查询宏并加注释）。
- **写法统一**：读用 `db::table(..).select([..]).filter(col(..)..)`，写入用
  `values!{ .. }`；自增主键改 `insert_get_id(values, "id")`，删掉了原来「插入后按业务键
  回查 ID」的兜底（跨 SQLite/MySQL/PostgreSQL 由驱动处理）。
- **保留字问题自然消解**：`public` / `type` / `group` / `key` 这些列名交给构造器按方言加引号，
  不再需要「只在这些表上特殊处理」的分支。
- **列自增**改表达式：玩家删除退费由 `score = score + price` 的读写分离改为
  `values!{ score: db::col("score") + price }`，避免读-改-写竞态。
- **关联查询**：举报管理端的三个 `LEFT JOIN` 用 `left_join("textures as t", ..)` 表达，
  查询串抽成 `managed_query()` 供 count/page 复用；别名列用 `col("t.name").alias("texture_name")`。
- **`#[model]` 宏仍不使用**：`created_at` / `updated_at` 要求 `laravel::time::Timestamp`
  （项目用 `civil::DateTime`），`public` / `type` 等列名还要逐字段注解，收益低于构造器；
  原因写进 `src/models/mod.rs` 的模块文档。
- 验证：`cargo fmt --check` / `cargo clippy --all-targets` 零警告；
  `cargo test` = 74 lib + 2 db_matrix + 67 http 全绿。文档：README / AGENTS /
  MIGRATION-LARAVEL-RUST / DB-MATRIX 的「数据层」描述同步更新。

### 2026-12-04（迁移收尾：合入 main、CI 全绿、文档对齐）

- **旧框架彻底移除**：`suprnova` / SeaORM 的依赖与源码全部删除，`Cargo.toml` 只剩
  `laravel-rust 0.1`（sqlite / postgres / mysql 三个库特性）；`laravel-migration` 分支
  18 个提交快进合入 `main` 并推送。
- **CI 修复（三轮）**：
  1. `RUST_VERSION` 1.94.0 → 1.100.1（`Cargo.toml` 的 `rust-version` 是 1.99，clippy 进不去）；
     全量 `cargo fmt`（196 处差异）；删除失效的 `browser-e2e` job。
  2. `db_matrix` 重写：新增 `matrix.url` + `NEOSKIN_TEST_DATABASE_URL`，MySQL/MariaDB 改连
     root（`refresh_database` 要 `CREATE DATABASE`）。
  3. PostgreSQL 类型问题：`textures.public` 是 schema 关键字 → 改查询构造器；
     布尔列绑 `bool`、时间列绑 `DateTime`（`db::query!` 的 `{}` 不接受 `{true}` 字面量）；
     Windows 的 `--features vendored-openssl` 从未在 `Cargo.toml` 定义 → 直接去掉该参数，
     并删除 NASM / Strawberry Perl 安装步骤（TLS 全走 rustls，`cargo tree` 1267 个包无 openssl）。
- **结果**：`CI#34`（commit `498cbd8`）completed successfully，7m0s；Go 侧 `CI#46` 此前已绿。
- **文档**：README / AGENTS / ACCEPTANCE / DEPLOYMENT / DB-MATRIX / PROGRESS 按 laravel-rust
  现状重写；`MIGRATION.md` / `PORT-NOTES.md` 加历史存档说明；`scripts/*.ps1` 去掉 OpenSSL
  与 Suprnova 符号链接补丁，`/.env.example` 的 `key:generate` 提示改为 cargo 命令。

### 2026-12-04（框架升级：laravel-rust 0.1.5 → 0.2.0）

- `Cargo.toml` 依赖改为 `laravel-rust = "0.2"`（22 个框架子 crate 同步升到 0.2.0，
  传递依赖 multer 升到 4.0.0-rc.1）。
- **唯一破坏性变更**：`db::migrations!` 宏改为模块级声明式——`0.1` 的
  `laravel::db::migrations!("database/migrations")` 直接内联会报
  `declare migrations at module level`；`0.2` 要求
  `laravel::db::migrations!(fn migrations = "database/migrations");`
  在模块层定义函数，再 `.with_migrations(migrations())`。已在 `src/lib.rs` 落实。
  注意：宏按文档只在展开时提示，新增迁移文件后需 `cargo clean -p neoskin_rs`（或加 build.rs）
  才会重新编译迁移目录。
- 其余 API（路由/会话/查询构造器/`db::query!`/校验/视图）源码级兼容，零改动。
- 验证：`cargo clippy --all-targets -- -D warnings` 零警告；
  `cargo test --lib --tests` 74 lib + 2 db_matrix + 67 http 全绿。

### 2026-12-09（框架升级：laravel-rust 0.2.0 → 0.3.0）

- `Cargo.toml` 依赖改为 `laravel-rust = "0.3"`（解析到 0.3.0）。依赖树里
  **sqlx 全套被移除**，换为框架自研驱动层（`tokio-postgres` / `mysql_async` / `rusqlite`）。
- 按框架 `docs/upgrade.md` 的「What to search for」逐项核对：
  1. **统一 DB API**（唯一需要改代码的破坏性变更）：`laravel::db::sqlx` 与 `Backend` 已删除，
     `Any*` 系列并入具体类型。本项目只有迁移文件用到了 `AnyTransaction`：
     `database/migrations/2026_12_03_000001_create_core_tables.rs` 的
     `&mut AnyTransaction<'_>` → `&mut Transaction<'_>`（共 17 处函数签名）。
     业务侧早在 `d0ed74e` 就收敛到模型/查询构造器，`AnyConnection` / `connection_for` /
     `sqlx::AssertSqlSafe` / `FromRow(&AnyRow)` 均无使用点。
  2. **CSRF 失败改为 403**（不再是 419 / `Page Expired`）：由框架默认中间件生效，
     响应带 `X-Csrf-Error: token-mismatch`；`PreventRequestForgery` 的
     `TokenMismatch` 只在 Inertia 场景才需要在 `errors.render` 里特判，本项目是纯 JSON，
     不改。项目内无 419 引用。
  3. **兜底只处理 GET/HEAD / API JSON 404 / API 405**：本项目没有注册 `route.fallback`
     （`/{player}` 是显式 `route.get`，等价于 PHP 的兜底路由），也没有用 `routing.api` 分组，
     因此这些行为变更不触发。
  4. **`SERVER_IDLE_TIMEOUT`（默认 75s）**：本项目无 SSE/WebSocket 长连接，部署文档里
     在前置反代时保持默认即可。
  5. **PostgreSQL 参数类型推断**：`concat('%', $1, '%')` 这类无类型提示的裸 SQL 需要显式
     `$1::text`。项目内已经是零裸 SQL（模型 + 查询构造器），无命中。
- 验证：`cargo clippy --all-targets` 零警告；`cargo test` 全绿
  （72 lib + 67 http + 2 db_matrix，db_matrix 本机只有 SQLite；MySQL/PG 由 CI 矩阵验证）。

### 2026-12-20（框架升级：laravel-rust 0.3.0 → 0.4.0）
- `Cargo.toml` 依赖改为 `laravel-rust = "0.4"`，`cargo update -p laravel-rust` 把 21 个
  `laravel-rust-*` 子 crate 全部带到 0.4.0；连带 `ulid 1.2.1 → 3.0.0`，移除 `rand 0.9` 系列。
- **唯一的编译阻塞是官方升级文档没写的一项**：`laravel::validation::InputValue` 从「公开枚举」
  变成「不透明结构体 + 私有 `ValueRepr`」（为把 `size_of` 压到 24 字节、内联 ≤22 字节短字符串）。
  变体构造器 `Bool/Number/String/File/Array/Object/Null` 全部不再可见，改用访问器
  `is_*()` / `as_bool()` / `as_number()` / `as_str()` / `as_file()` / `as_array()` / `as_object()`；
  `InputObject` 仍是 `IndexMap<String, InputValue>`。改了 8 个文件 28 处：
  `oauth.rs`、`admin_communications.rs`（`json_of` + UidRule）、`admin_plugins.rs`（ZipRule 的
  `File` 解构 → `and_then(InputValue::as_file)`）、`admin_users.rs`（`int_of`）、
  `closet.rs`、`notification.rs`、`report.rs`、`user.rs`；顺带删掉 `closet.rs`/`user.rs`
  里因此不再使用的 `InputValue` import。转换语义逐分支对齐旧版（Null 与上传文件都仍降级为 JSON null）。
- 按升级文档的 "What to search for" 逐项核查，其余 0.4.0 破坏性变更**本项目全部不适用**：
  1. 校验规则数组化（`one_of`/`not_one_of`/`contains`/`doesnt_contain` 要加方括号）只影响
     `#[validate]` 属性宏；我们只用 builder API，且 `Rule::one_of` 新签名仍是
     `impl IntoIterator<Item = impl IntoRuleChoice>`，`values.iter().copied()` 无需改。
  2. `required_if` 我们传标量字符串（`"uid"`/`"email"`），不涉及「数组按任一值匹配」的语义变化。
  3. `laravel::str::Ulid` 改小写自持类型：项目零命中（无 `Ulid::new`/`to_str`/`increment`/`ulid =`）。
  4. 模型 `load_where` 冲突、`TypesenseEngine`、`S3Disk` 新字段、`impl RequestGuard`：均零命中。
  5. **作用域路由绑定改为「无关系则 500」**：项目路由里没有嵌套自定义键参数
     （`{child:key}` 嵌在另一参数下），也没有 `scope_bindings`，故不会在运行期炸 500。
  6. Remember-me 现在校验 cookie 内过期字段：我们的 `support/remember.rs` 是手写三段
     `uid|token|mac`（刻意与 PHP `EncryptCookies` 格式不同、契约敏感），未走框架实现，不受影响。
- 验证：`cargo fmt --check` 干净；`cargo clippy --all-targets -- -D warnings` 零警告；
  `cargo test --lib` 73 全过；`cargo test --tests` 67 http 集成全过（db_matrix 由 CI 矩阵覆盖）。

### 2026-12-31（框架升级：laravel-rust 0.4.0 → 0.7.0）
- `Cargo.toml` 依赖改为 `laravel-rust = "0.7"`，`cargo update -p laravel-rust` 把子 crate 从
  21 个带到 **25 个（全部 0.7.0）**：新增 `laravel-rust-inflector`（替换被移除的 `pluralizer`）、
  `laravel-rust-ai` / `laravel-rust-ai-macros`；传递依赖新增 `fixed_decimal`、`h2`、
  `icu_locale_fallback`、`icu_plurals`、`qrcode`，移除 `pluralizer`；`laravel-vite-rust 0.1.1 → 0.1.2`。
- **跨三个小版本仍然零源码改动**：`cargo check --all-targets` 一次通过、0 warning，
  `fmt --check` 与 `clippy --all-targets -- -D warnings` 均干净——本次文档里列的破坏项
  没有一条落在我们身上（与 0.4.0 那次的 `InputValue` 结构体化不同，文档没漏项）。
- 按 v0.5.0 / v0.6.0 / v0.7.0 各 "What to search for" 逐词检索，命中全部为零：
  1. **v0.7.0 `config::app::App` 新增 `asset_url`**（以及 0.5.0 的 `locale`/`fallback_locale`）：
     `App {` 字面量在 `src/` 与 `tests/` 零命中——`src/config/` 只有 `database.rs`，
     app 配置全走框架 `from_env` 默认值，所以「列全字段的字面量不再能编译」碰不到我们。
  2. **v0.6.0 复数规则改表名/资源参数**：项目**完全不用 `#[model]` 宏**（`src/models/mod.rs`
     明确说明表结构由 PHP 定义、四端逐列一致，改用 `db::FromRow` + 显式表名），
     故 `Feedback/Medium/Schema/CameraLens/Travel/Energy` 的默认表名变化无影响；
     `.constrained()`、`resource!`、`.plural()`、`.singular()` 零命中。
  3. **v0.6.0 `isolation_lock_expires_at → isolated_for`**、**`RelationCount → RelationAggregate<u64>`**：
     零命中（无隔离命令、无关系计数类型）。
  4. **v0.6.0 配置结构体新增字段**（`S3Disk`/`Mail`/`Anthropic`/`Cloud`）与 **AI SDK 类型新增字段**
     （`Step`/`StepResponse`/`ProviderError`/`Event::StreamStart`）：`S3Disk {`、`Mail {`、
     `Anthropic {`、`Cloud {`、`Step {`、`StepResponse {`、`ProviderError {`、`StreamStart {` 全零命中
     （邮件是自研 `support/mail.rs` 实现框架 `mail::Transport::send(&Email)`，不构造配置字面量）。
  5. **v0.6.0 `#[derive(Authenticatable)]` 占用 `token_can` / `two_factor`**：项目无任何
     `Authenticatable` derive，`src/models/user.rs` 只有 `#[derive(Debug, Clone, db::FromRow)]`。
  6. **v0.6.0 `#[validate(distinct)]` 需要列表**：唯一的属性宏校验是
     `src/http/handlers/admin_update.rs` 的 `#[validate(anyone)]`，无 `distinct`。
  7. **v0.5.0 `queue::dispatch/bulk/chain` 返回 `Option`、`retry_on_lost_connection` 移除**：
     零命中（业务代码不使用框架队列；`retry_on_lost_connection` 从未调用）。
- 行为变更里可能影响「接口零变更」的项，逐条判定：
  1. **登录限流（默认 5 次/分钟、JSON 客户端从 422 改 429）**：`src/http/handlers/auth.rs`
     是 `laravel::hash::check` + 自研 `support/auth::login(session, uid)`，**没有**调用框架
     `attempt`/`validate`，失败计数由 `support/login_fails.rs`（框架 cache、滑动 1h）按 PHP
     语义维护，因此框架新增的默认限流不会插入我们的响应流，429/422 形状不变。
  2. **`ASSET_URL` 现在生效**：两仓 `.env*`/CI/文档/代码零引用，静态资源仍走本地 `public/app`。
  3. **IPv6 `/64` 归并（0.5.0）**：**刻意保留 `request.ip()`**。PHP 原版按单 IP 计数
     （`sha1('login_fails_' . $ip)`），换 `request.ip_network()` 会把同段 IPv6 用户合并惩罚，
     偏离原版语义；文档也只把它列为自建键的可选对齐项。
  4. **PostgreSQL `table.ip_address()` 改为 `inet`（0.6.0）**：迁移里 ip 列是
     `2026_12_03_000001_create_core_tables.rs:45` 的 `table.string("ip").length(45)`，
     未用 `ip_address()` 助手，故新建库与存量库都不变（文档给的规避写法正是我们现有的写法）。
  5. **MySQL/MariaDB upsert 唯一冲突改为报错**：`upsert` 零命中。
  6. **断线自动重连后重写一次（0.5.0）**：Rust 端所有写都是「读绝对值后 `values!` 写绝对值」
     （如 `report.rs::add_score`、`user.rs` 改资料），重复执行幂等；无 `increment` 式相对 SQL。
  7. **`zh_TW`/`zh_HK` 不再回读 `lang/zh.json`**：翻译是自研 `support/i18n.rs` 读
     `resources/lang/<locale>/*.yml`（该模块连 `laravel::` 都不 import），不走框架语言回退。
  8. **AI 会话附件 / web search 域名过滤 / Typesense null 过滤 / `workflow:recover` / SQS region /
     `.agents/skills`**：项目不使用这些能力，且仓库内没有 `.agents/skills` 目录，均不适用。
- 验证：`cargo check --all-targets` 0 error 0 warning；`cargo fmt --check` 干净；
  `cargo clippy --all-targets -- -D warnings` 零警告；
  `cargo test --lib --tests` 全绿——**73 lib + 67 http + 2 db_matrix + 0 main**，与 0.4.0 基线逐项一致。

### 2027-01-01（CI：macOS arm64 runner 固定为 macos-15）
- 推送后 `Platform (macos-latest / arm64)` 连续 3 次被取消（job `164054492494` /
  `164072362856` / `164081080235`）：`runner_name` 为空、steps 列表为空、日志端点 `BlobNotFound`，
  started→completed 恒为 ~15 分钟——job 从未被分配 runner 就到期取消，**与 0.7.0 升级无关**
  （同 run 的 Format/clippy、DB matrix×3、macos-15-intel、ubuntu×2、windows×2 全绿）。
- 根因：GitHub 已把 `macos-latest` 指向 **macOS 26 arm64**（M1 3 核池），该池近期容量紧张，
  官方文档亦说明 macOS 池高需求时任务起不来。同期 Go 仓同一 job 第 3 次侥幸通过，佐证是池而非代码。
- 处理（两仓一致）：`ci.yml` 与 `release.yml` 矩阵里的 `macos-latest` 固定为 `macos-15`，
  同为 M1 arm64 VM，产物目标不变（`darwin/arm64`、`macos-arm64` 资产名不改），只是暂不覆盖 macOS 26。


