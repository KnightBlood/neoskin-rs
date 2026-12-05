# NeoSkinRS → Laravel for Rust 迁移计划

> 分支：`laravel-migration`（18 个提交，已快进合入 `main` 并推送）
> 旧框架（suprnova/SeaORM）的源码已移除，历史实现见 git 历史与 PHP 原版。
> 最后更新：2026-12-04

## 1. 为什么不能照搬 Go 的做法

Go 侧能一次性迁完，是因为 Goravel 的 `http.Context` 只被控制器用到 20 个方法，
包一层适配器即可。Rust 侧不同：

| 差异 | 影响 |
| --- | --- |
| `#[suprnova::model]` 宏生成 SeaORM 实体 | 12 个模型要逐个改写为 `laravel::model` 或保留 SeaORM |
| `#[handler]` / `attrs!` 宏绑定路由与参数 | 19 个控制器（约 9k 行）要改函数签名与提取器 |
| 框架自带 i18n、插件 Filter/Hook、原生插件 ABI | laravel-rust 没有对应能力，需在应用层补齐 |
| 静态资源中间件、install.lock 引导 | laravel-rust 的静态服务与中间件模型不同 |

结论：Rust 侧要**按模块分批**迁移，不能像 Go 那样一次性机械替换。

## 2. 能力对照

| 能力 | suprnova（旧） | laravel-rust（新） | 处理方式 |
| --- | --- | --- | --- |
| 路由 | `#[handler]` 宏 + `routes::register` | `Router` + axum 提取器 | 逐条改写 |
| 请求 | `Request`（内置 input） | `Request` + `#[laravel::input]` / `Params` | 逐条改写 |
| 响应 | `Response` / `HttpResponse` | `impl IntoResponse` / `Json` / `Redirect` | 逐条改写 |
| 会话/CSRF | `SessionMiddleware` / `CsrfMiddleware` | 默认 web 中间件 | 配置层替换 |
| 数据库 | SeaORM + `DB::init` | `laravel::db` / `model` | 二选一，倾向保留 SeaORM 复用现有仓储 |
| 校验 | `validator` crate | `laravel::validation` | 保留 validator，避免重写规则 |
| 视图 | minijinja 直用 | `laravel::view`（minijinja） | 复用模板，换调用点 |
| i18n | 自带 `localization` feature | **无** | 已移植 `support/i18n.rs`，纯文件实现，零框架依赖 |
| 插件 | Filter/Hook + 原生库 ABI | **无** | 二期自建 `support/plugin`，接口保持兼容 |
| 限流 | 框架中间件 | `laravel::rate_limit` | 配置层替换 |

## 3. 分期

### 一期：骨架与只读端点

- [x] `Cargo.toml` 切到 `laravel-rust 0.1`（sqlite / postgres / mysql）
- [x] `src/main.rs` / `src/lib.rs`：`Application::configure()` + 健康检查
- [x] `/lang/{locale}.js`：复用 `support/i18n.rs`（框架无关）
- [x] 静态资源（`public/`）、`/textures/*`、`/avatar/*`（只读图片，不依赖会话）
- [x] 数据库连接与 `neoskin:install` 等价的建表入口
- [x] SPA 壳 `/app-next/{mode}/*`：产物 + `csrf-token` meta + `neoskin-bootstrap` 注入

### 二期：认证与写操作

- [x] 会话登录、CSRF、remember cookie
- [x] Bearer token 与 scope（RS256 JWT + `oauth_access_tokens`，Passport 兼容；
  session 登录等价 transient token 全通过，scope 缺失返回 Passport 风格 403）
- [x] `/user`、`/user/player`、`/user/closet`、`/skinlib` 的 JSON 端点
- [x] OAuth2（authorize/token/refresh/personal-access-tokens；RS256 + `oauth_access_tokens`，
  与 PHP Passport 共库）

### 三期：管理端与扩展

- [x] `/admin/*`（仪表盘、图表、状态、选项组、用户、角色、衣柜、举报、通知、
  公告、i18n、插件与插件市场、在线更新）
- [x] 安装向导 `/setup/*` 与在线更新（含运行包校验、暂存、安装）
- [ ] 插件系统：Filter/Hook 事件与原生插件加载——**不移植**。Rust 端只做
  「目录 + 清单」层面的管理（启用状态、README、依赖检查、zip 安装），
  与 Go 端一致；执行 PHP 插件本体不在迁移范围内

## 3.1 本期落地清单（本地分支已验证）

| 模块 | 文件 | 状态 |
| --- | --- | --- |
| 装配 | `src/lib.rs`、`src/config/{mod,database}.rs` | 17 表迁移 + `DB_*` 变量接入；MSSQL 预留 `sqlsrv://` |
| 模型 | `src/models/*.rs` | 查询构造器（`db::table`）读、`values!` 写，`db::FromRow` 逐列对齐 PHP 表 |
| 支撑 | `src/support/*` | i18n、locale、options、storage、skin/skin3d、hash、captcha、remember、validation、paths |
| 端点 | `src/http/handlers/*` | lang、spa（bootstrap + 壳）、assets、auth、texture |
| 控制台 | `src/console/mod.rs` | `neoskin:install`（幂等写入 40 个默认选项） |
| 测试 | `tests/http.rs`、`tests/db_matrix.rs`、`src/**/tests` | 74 单元 + 67 集成 + 2 数据库矩阵 |

已知取舍：

- `/lang/*` 由应用从 `resources/lang` 生成，不走 `public/lang` 静态文件（内容与 PHP 一致）。
- 静态资源用路由（`/app/{*path}`、`/plugins/{*path}`）而非中间件——laravel-rust 的中间件
  拿不到「处理器之前短路」的语义，路由更直接。
- `storage_root()` 优先读 `NEOSKIN_STORAGE_ROOT`，测试通过 `set_root_override()` 注入
  `target/test-storage`（框架的 `Env` 不进进程环境，`std::env::var` 读不到）。

## 4. 验收口径

与 Go 侧一致：`cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` /
`cargo test --lib --tests` 全绿；E2E 覆盖健康检查、语言切换、登录链路、皮肤库读写；
四库矩阵（SQLite / MySQL / MariaDB / PostgreSQL）通过。
MSSQL 与 Go 一样只做预留：`database/mssql` 不启用，连接串给出明确「暂不支持」。

**结果（2026-12-04）**：`CI#34` 全绿——`Format, clippy & test` + `Platform`（6 个 os/arch）+
`DB matrix`（MySQL 8.4 / MariaDB 11.8 / PostgreSQL 18）。
