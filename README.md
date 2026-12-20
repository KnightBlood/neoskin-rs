# NeoSkinRS

> 最后更新：2026-12-04

> 仓库：<https://github.com/KnightBlood/neoskin-rs>（`main`）
> CI：<https://github.com/KnightBlood/neoskin-rs/actions/workflows/ci.yml>

**NeoSkin** 的 Rust 实现（Minecraft 皮肤托管平台），迁移自 `blessing-skin-server-Laravel13`（6.0.11_patch）。

## 技术栈

- **语言**：Rust 1.99+（CI 用 1.100.1）
- **框架**：`laravel-rust` 0.4（axum + 内置 DB 驱动层，Laravel 13 风格）
- **数据层**：`laravel::db` 查询构造器（`db::table` / `col(..)` / `values!`）+ `db::FromRow`，迁移用 `database/migrations`；业务代码不含裸 SQL
- **数据库**：SQLite / MySQL / MariaDB / PostgreSQL（SQL Server 待框架提供驱动）
- **认证**：Session + Cookie、remember cookie、CSRF、OAuth2（Passport 兼容，RS256 + `oauth_access_tokens`）
- **模板**：MiniJinja（`laravel::view`），保持 PHP 侧的 Twig 契约
- **前端**：legacy `public/app`（webpack + yarn 1.x）+ NeoSkin 共享前端 `public/app-next`（React 19 / Vite 8，`FRONTEND_MODE=legacy|next`）
- **图像**：`image` crate（皮肤渲染、3D 等距视图、头像）
- **TLS**：rustls（`reqwest` / `lettre` 均不依赖 OpenSSL）

## 项目结构

```
NeoSkinRS/
├── Cargo.toml
├── src/
│   ├── lib.rs               # Application::configure()：命令、迁移、路由、健康检查、中间件
│   ├── main.rs
│   ├── routes.rs            # 全部路由声明
│   ├── config/              # app / database 配置段
│   ├── console/             # neoskin:install（幂等写入默认选项）
│   ├── http/
│   │   ├── handlers/        # auth / user / player / skinlib / admin* / oauth / setup / spa ...
│   │   └── middleware/      # translations 等
│   ├── models/              # 表级查询（查询构造器 + db::FromRow，逐列对齐 PHP）
│   ├── support/             # i18n、options、storage（框架 textures 盘 + 时间格式）、skin/skin3d、
│   │                        # hash（SHA-256/随机串）、oauth、plugin、update、semver ...
│   └── testing.rs           # 测试装配（可用外部数据库跑矩阵）
├── database/migrations/     # 17 张表
├── resources/
│   ├── views/               # MiniJinja 模板（82 个，Twig 契约）
│   ├── lang/                # 翻译源（`/lang/<locale>.js` 由后端生成）
│   └── textures/            # 内置纹理
├── public/                  # 静态资源（app/、app-next/）
├── scripts/                 # build.ps1 / serve.ps1 / matrix_db.py
├── storage/                 # 运行时数据（不入库）
└── tests/                   # http.rs（集成）、db_matrix.rs（四库矩阵）
```

## 快速开始

```bash
# 1. 配置
cp .env.example .env
cargo run -- key:generate        # 写入 APP_KEY

# 2. 建表 + 写入默认选项
cargo run -- migrate
cargo run -- neoskin:install

# 3. 启动（默认 http://127.0.0.1:8765）
cargo run -- serve
```

Windows 也可以直接用脚本：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
powershell -ExecutionPolicy Bypass -File scripts\serve.ps1
```

### 常用命令

```bash
cargo run -- route:list          # 列出所有路由
cargo run -- migrate:status      # 迁移状态
cargo run -- migrate:fresh       # 清库重建（开发用）
cargo run -- neoskin:install     # 幂等写入默认 options

cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --lib --tests
```

## 测试

| 目标 | 内容 |
| --- | --- |
| `cargo test --lib` | 74 个单元测试（哈希、i18n、skin3d、semver、storage、signed…） |
| `cargo test --test http` | 67 个 HTTP 集成测试（认证、皮肤库、管理端、OAuth、安装向导、SPA） |
| `cargo test --test db_matrix` | 2 个跨方言用例（迁移建表、保留字列、分页、时间/布尔往返） |

数据库矩阵用 `NEOSKIN_TEST_DATABASE_URL` 指定目标库，未设置时用内存 SQLite：

```bash
NEOSKIN_TEST_DATABASE_URL=postgres://postgres:123456@127.0.0.1:5432/neoskin cargo test --test db_matrix
```

框架的 `refresh_database` 会为每个测试借一个独立的 slot 库（`<库名>_test_<n>`），
所以连接用户需要有 `CREATE DATABASE` 权限。

## 文档索引

| 文档 | 内容 |
| --- | --- |
| [README.md](README.md) | 项目入口、快速开始 |
| [AGENTS.md](AGENTS.md) | agent 行为约束、技术栈锁定、验证清单 |
| [PROGRESS.md](PROGRESS.md) | 进度快照与变更记录 |
| [ACCEPTANCE.md](ACCEPTANCE.md) | 验收清单（路由/数据/认证/OAuth/测试与 CI） |
| [MIGRATION-LARAVEL-RUST.md](MIGRATION-LARAVEL-RUST.md) | **从 Suprnova 迁移到 laravel-rust 的实录**（当前） |
| [DEPLOYMENT.md](DEPLOYMENT.md) | 构建、配置、部署与升级 |
| [DB-MATRIX.md](DB-MATRIX.md) | 数据库矩阵与各方言坑位 |
| [MIGRATION.md](MIGRATION.md) | 最初的迁移计划（**历史存档**） |
| [PORT-NOTES.md](PORT-NOTES.md) | 偏差、决策与踩坑（**历史存档**） |

## 支持平台

| 平台 | 架构 | CI |
| --- | --- | --- |
| Linux | x86_64 / aarch64 | `Platform` 矩阵：`cargo test --lib --tests` |
| Windows | x86_64 / arm64 | 同上 |
| macOS | x86_64 / arm64 | 同上 |

CI 三个 job：`Format, clippy & test`、`Platform (os / arch)`（6 个组合）、`DB matrix (db)`（MySQL 8.4 / MariaDB 11.8 / PostgreSQL 18）。
失败时会把 `cargo-test.log` / `db-matrix.log` 末尾 20 行写成 annotation，没有日志下载权限也能定位。

## 硬约束

1. HTTP 接口零变更（路径/参数/响应结构）
2. 数据完全兼容（17 张表 + 存量数据 + bcrypt 密码）
3. 插件清单契约保持（`package.json` / `plugins_enabled` / 市场协议）
4. patch 定制功能保留

## 许可证

与源项目一致。

## 发布

推送 `v*` tag 后，`.github/workflows/release.yml` 在 Linux / Windows / macOS 的
x64 与 arm64 runner 上构建并发布：

```bash
git tag v6.0.11
git push origin v6.0.11
```

Release 产物：`neoskin-rs_<version>_<platform>.zip`，包含二进制、
`resources`、`public/app`、`public/app-next`、`.env.example` 与部署文档。
