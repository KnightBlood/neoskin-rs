# NeoSkinRS — 验收清单

> 最后更新：2026-12-04
> 基准：`blessing-skin-server-Laravel13`（6.0.11_patch，只读）
> 框架：`laravel-rust 0.4.0`（axum + 内置 DB 驱动层）
> 当前结论：路由/数据/认证/OAuth/视图契约/插件清单/更新流程均通过；四库矩阵（SQLite / MySQL / MariaDB / PostgreSQL）与六个平台矩阵在 CI 全绿；SQL Server 因框架驱动缺失暂不支持。

## 1. 路由

| 项 | 结果 |
| --- | --- |
| PHP 源路由 | 174 条 / 145 唯一路径 / 227 个「方法×路径」 |
| Rust 注册 | `cargo run -- route:list` 输出 192 行（含框架内部与 `_workflow` 路由），业务路由与源一致 |
| 未接通 | 0 |
| 备注 | `/{player}.json`、`/csl/{player}.json` 共用根级动态段处理器 |

验收命令：

```bash
cargo run -- route:list        # 路由表（人工比对 PHP 的 codegraph/routes.json）
cargo test --test http         # 端点行为（67 个集成用例）
```

## 2. 数据与兼容性

| 项 | 结果 |
| --- | --- |
| 表 | 17 / 17（16 业务表 + `migrations`） |
| 主键 | `u32` 无符号（`increments`）；`u64` 大无符号走 `StoredU64`；PHP `integer()` 外键保持 `i32` |
| 密码 | bcrypt `$2y$` / `$2a$` / `$2b$` 验证通过 |
| 纹理 | SHA-256 十六进制 hash |
| 时间 | `Y-m-d H:i:s`，Asia/Shanghai |
| 存量 PHP 库 | SQLite 副本登录/页面/衣柜冒烟通过；迁移表/索引 `IF NOT EXISTS` 幂等 |

## 3. 认证与授权

- Session、记住我、验证码、CSRF（`XSRF-TOKEN` / `X-XSRF-TOKEN`）
- 登录 / 注册 / 登出 / 找回 / 重置 / 邮箱验证 / 绑定邮箱
- `auth:web`、`guest`、`role:*`、`verified`、`auth:oauth`、`scope:*`
- 插件 Filter（`client_ip` / `can_login` / `can_register` / `verify_password` / `user_password`）
  随插件系统一并移除：PHP 插件不可执行，这些钩子由应用层直接实现

## 4. OAuth2（Passport 兼容）

- scopes、clients CRUD、tokens CRUD、personal access tokens
- `authorize` / `approve` / `deny`
- `POST /oauth/token`：`authorization_code`、`refresh_token`、`client_credentials`
- HTTP Basic 或表单客户端凭据；refresh token 一次性使用
- `laravel_token` transient cookie（HS256 JWT）
- 未实现：PKCE（源库无 `code_challenge` 列）、`password` grant（PHP 默认关闭）

## 5. 视图 / 前端契约

- `window.blessing`、`#blessing-extra`、`#logout-button`、`data-mark="nickname"`
- `.locale`、`<main></main>`、`data-*` 钩子
- `/lang/<locale>.js` 由后端生成
- 模板：82 个 HTML（含 partials；与 PHP 的 include 结构不同但 DOM 契约一致）
- `?3d` 头像：`support/skin3d.rs`，与 Go 端口像素级一致（318×338 / 45×45 均 0 差异）

## 6. 插件

- 清单扫描、`plugins_enabled`、依赖/冲突（`support/semver`）、启停/删除、README、市场
- `support/plugin.rs` 是 PHP `PluginManager` 的可移植子集：只做「目录 + 清单」层面的管理，
  与 Go 端 `internal/plugin` 同一套语义
- **不移植**：PHP 插件的 Hook/Filter/24 Event 与原生动态库 ABI。PHP 插件本体不可执行（D-001），
  需要的能力由应用层直接实现

## 7. 更新

- `GET /admin/update` 检测（spec=2、runtime/platform、semver）
- `download` / `upload` 校验 SHA-256 并暂存 ZIP
- `install` 写入 `payload/`；运行中的二进制写为 `*.new` 并提示重启
- PHP patch 包不会被当作 Rust 运行包

## 8. 测试与 CI

| 项 | 结果 |
| --- | --- |
| `cargo test --lib --tests` | 74 单元 + 67 集成（`tests/http.rs`）+ 2 数据库矩阵（`tests/db_matrix.rs`），全绿 |
| `cargo fmt --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| 数据库矩阵 | SQLite / MySQL / MariaDB / PostgreSQL（CI `db-matrix`，连真实服务端） |
| 平台矩阵 | ubuntu-latest / ubuntu-24.04-arm / windows-latest / windows-11-arm / macos-15-intel / macos-latest（CI `platform`） |
| 浏览器 E2E | 已移除：`tests/browser.rs` 不存在，同源的 Go 端覆盖，两边共用前端产物与 `/api/*` 契约 |

CI 由 `.github/workflows/ci.yml` 的三个 job 组成：`Format, clippy & test`、`Platform (os / arch)`、`DB matrix (db)`。
失败时 workflow 会把 `cargo-test.log` / `db-matrix.log` 末尾 20 行写成 annotation，无需下载日志即可定位。

## 9. 已知限制

1. **SQL Server 不支持**：`laravel-rust` 只提供 `database-sqlite` / `database-postgres` / `database-mysql`，
   没有 `database-sqlserver`；`sqlsrv://` 连接串会返回明确的「暂不支持」。等上游补齐后再接。
2. 动态插件无沙箱、无法安全卸载；更新包无回滚/签名。
3. 模板引擎为 MiniJinja（非 Twig），部分 Twig 语法已转换。
4. 认证接口的部分提示仍为中文；后台/业务接口未完全本地化。
5. 输出固定 PNG（PHP 默认 WebP）。
6. TLS 全部走 rustls（`reqwest` / `lettre` 均不依赖 OpenSSL），因此没有 `vendored-openssl` feature。
