# NeoSkinRS — 部署指南

> 最后更新：2026-12-04
> 框架：`laravel-rust` 0.3（axum + 内置 DB 驱动层）

## 1. 构建环境

| 组件 | 版本 / 说明 |
| --- | --- |
| Rust | 1.99+（CI 用 1.100.1） |
| 框架 | `laravel-rust` 0.3（crates.io） |
| 系统依赖 | 无。TLS 走 rustls，不需要 OpenSSL / Perl / NASM |
| 目标 | Linux x64 / arm64、Windows x64 / arm64、macOS x64 / arm64 |

本地构建：

```bash
cargo build --release
```

Windows 可用脚本（等价）：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 -Release
```

产物：`target/release/neoskin_rs`（单一二进制，CLI 与服务同一个可执行文件）。

## 2. 配置（`.env` / 环境变量）

| 变量 | 说明 |
| --- | --- |
| `APP_NAME` / `APP_ENV` / `APP_DEBUG` | 应用名、环境、调试开关 |
| `APP_URL` | 站点根 URL（如 `https://skin.example.com`）；影响绝对 URL 与邮件链接 |
| `APP_KEY` | 32 字节 AES-256 密钥（URL-safe base64，无填充）；`cargo run -- key:generate` 生成 |
| `SERVER_HOST` / `SERVER_PORT` | 监听地址，默认 `127.0.0.1:8765` |
| `DATABASE_URL` | 连接串，优先于 `DB_*`：`sqlite://database.sqlite`、`postgres://u:p@h:5432/db`、`mysql://u:p@h:3306/db`、`mariadb://...` |
| `DB_CONNECTION` + `DB_HOST` / `DB_PORT` / `DB_DATABASE` / `DB_USERNAME` / `DB_PASSWORD` | 未给 `DATABASE_URL` 时按这组变量合成 URL（与 PHP/Go/.NET/Spring 四端一致） |
| `DB_MAX_CONNECTIONS` | 连接池上限 |
| `SESSION_COOKIE` | 会话 cookie 名，与 PHP 版一致：`blessing_skin_session` |
| `SESSION_SECURE` | 生产 HTTPS 置 `true` |
| `SECURITY_HEADERS` / `SECURITY_HEADERS_CSP_REPORT_ONLY` / `SECURITY_HEADERS_HSTS_PRELOAD` | 安全响应头策略 |
| `NEOSKIN_STORAGE_ROOT` | 存储根目录（默认 `storage/`） |
| `TEXTURES_DIR` | 纹理目录（优先于 `<storage>/textures`） |
| `APP_BASE_PATH` | 站点根目录（默认进程工作目录） |
| `MAIL_HOST` / `MAIL_USERNAME` / `MAIL_PASSWORD` | SMTP；未配置时跳过发信 |

注意：`NEOSKIN_STORAGE_ROOT` 必须可写；安装锁写在 `<storage>/install.lock`。

## 3. 数据库初始化与升级

首次安装：

```bash
cargo run -- migrate          # 建表（17 张）
cargo run -- neoskin:install  # 幂等写入默认 options
```

也可以启动服务后走浏览器安装向导 `/setup`（完成后写 `storage/install.lock`）。

日常升级：

```bash
cargo run -- migrate          # 应用新迁移
cargo run -- migrate:status   # 查看迁移状态
cargo run -- migrate:fresh    # 清库重建（仅开发）
```

请求期自动升级：已安装且 `options.version < app.version` 时，中间件会执行同一套
升级流程（迁移 + 版本号 + 补锁）。管理端 `/admin/update` 也可显式触发。

## 4. 前端静态资源

1. 部署包自带 `public/app/`（legacy，webpack/yarn 1.x 预编译产物）与 `public/app-next/`（React 19 + Vite 8）。
2. `/lang/<locale>.js` 由后端从 `resources/lang` 即时生成，无需额外构建。
3. 保留 `resources/views/`（MiniJinja 运行时读取）与 `resources/textures/`（内置纹理）。
4. `FRONTEND_MODE=legacy|next` 切换默认前端。

## 5. 启动

```bash
SERVER_PORT=8765 ./neoskin_rs serve
```

Linux systemd 示例：

```ini
[Unit]
Description=NeoSkinRS
After=network.target

[Service]
WorkingDirectory=/srv/neoskin
ExecStart=/srv/neoskin/neoskin_rs serve
Restart=always
Environment=SERVER_PORT=8765
Environment=APP_ENV=production

[Install]
WantedBy=multi-user.target
```

## 6. 反向代理

Nginx 示例：

```nginx
location / {
    proxy_pass http://127.0.0.1:8765;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

需要透传 `Host`，否则绝对 URL / 邮件链接会使用错误域名。

## 7. 在线更新

运行包是一个 ZIP，解压后与站点根目录同构：

```text
config/app.php     # 包内版本号（PHP 兼容格式：`'version' => '6.0.12'`）
payload/...        # 其余文件（二进制、resources、public、.env.example）
```

- 管理端 `/admin/update`：检查 → 下载/上传 → 安装
- 校验：单个包 ≤ 1 GiB、≤ 30000 个文件、条目路径不含 `..`/绝对路径/反斜杠；
  有 `sha256` 时校验整包
- 安装：先暂存到 `<storage>/app/system-updates/<id>/`，再覆盖站点根目录；
  正在运行的二进制写为 `*.new`，重启后生效
- 更新源 JSON 的 `spec` 必须为 `2`；PHP patch 包不会被识别为 Rust 运行包

## 8. 从 PHP 迁移

1. 备份 PHP 站点与数据库。
2. 配置相同的 `APP_KEY`、数据库连接（`DATABASE_URL` 或 `DB_*`）、`NEOSKIN_STORAGE_ROOT`。
3. 把 `public/app/` 与 `storage/textures/` 复制到部署目录。
4. 执行 `cargo run -- migrate`；已有用户但缺 `install.lock` 时启动会自动补锁。
5. 首次请求会按 `options.version` 自动执行升级流程。
6. 验证登录、皮肤库、衣柜、管理端与 Minecraft `.json` 端点。

## 9. 常见问题

| 现象 | 处理 |
| --- | --- |
| 页面 302 `/setup` | 缺少 `storage/install.lock`；完成安装或从 PHP 迁移 |
| 升级后表结构旧 | 执行 `migrate`，或检查 `options.version` |
| 更新安装后仍是旧版本 | 运行中的二进制写成了 `*.new`，重启服务 |
| `column "x" is of type boolean but expression is of type integer` | PostgreSQL 上布尔列必须绑 `bool`，不要绑整数 |
| SQL Server 连接失败 | 当前版本不支持 sqlsrv：`laravel-rust` 没有 `database-sqlserver` |
| CI 报 feature 不存在 | 本项目没有 `vendored-openssl` feature，TLS 全走 rustls |
