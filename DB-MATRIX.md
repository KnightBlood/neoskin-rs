# NeoSkinRS — 数据库矩阵

> 最后更新：2026-12-04
> 结论：SQLite / MySQL / MariaDB / PostgreSQL 通过（本机 + CI）；**SQL Server 暂不支持**
> （`laravel-rust` 只提供 `database-sqlite` / `database-postgres` / `database-mysql`）。

## 1. 本机数据库

| 方言 | 端口 | 账号 | 备注 |
| --- | --- | --- | --- |
| SQLite | — | — | 默认 `database.sqlite`（测试用内存库 `sqlite::memory:`） |
| MySQL | 3307 | `root` / 空 | 共享脚本 `tools/scripts/db.ps1` |
| MariaDB | 3308 | `root` / 空 | 同上 |
| PostgreSQL | 5433 | `postgres` / `123456` | 同上 |
| SQL Server（WiltonDB） | 1433 | `wilton` / `123456` | Rust 端不使用 |

启动/停止：

```powershell
D:\WORKspace\NeoSkin\tools\scripts\db.ps1 start all
D:\WORKspace\NeoSkin\tools\scripts\db.ps1 status
D:\WORKspace\NeoSkin\tools\scripts\db.ps1 stop all
```

## 2. 环境变量契约

运行时（应用本体）与测试用两套变量：

| 变量 | 用于 | 取值 |
| --- | --- | --- |
| `DATABASE_URL` | 应用 | 完整连接串，优先于 `DB_*` |
| `DB_CONNECTION` | 应用 | `sqlite` / `mysql` / `mariadb` / `pgsql`（未给 URL 时合成） |
| `DB_HOST` / `DB_PORT` / `DB_DATABASE` / `DB_USERNAME` / `DB_PASSWORD` | 应用 | 见上表 |
| `NEOSKIN_TEST_DATABASE_URL` | 测试 | 矩阵测试的连接串；未设置时用内存 SQLite |
| `NEOSKIN_STORAGE_ROOT` | 两者 | 存储根目录（测试用临时目录） |

> 框架的 `refresh_database` 会为每个测试借一个独立 slot 库（`<库名>_test_<n>`），
> 所以矩阵测试用的账号必须有 `CREATE DATABASE` 权限——CI 里一律用服务端超级用户。

## 3. 运行矩阵测试

```bash
# SQLite（默认，无需变量）
cargo test --test db_matrix

# MySQL
NEOSKIN_TEST_DATABASE_URL='mysql://root:@127.0.0.1:3307/blessing_skin' cargo test --test db_matrix

# MariaDB
NEOSKIN_TEST_DATABASE_URL='mariadb://root:@127.0.0.1:3308/blessing_skin' cargo test --test db_matrix

# PostgreSQL
NEOSKIN_TEST_DATABASE_URL='postgres://postgres:123456@127.0.0.1:5433/blessing_skin' cargo test --test db_matrix
```

PowerShell：

```powershell
$env:NEOSKIN_TEST_DATABASE_URL='postgres://postgres:123456@127.0.0.1:5433/blessing_skin'
cargo test --test db_matrix
```

CI：`.github/workflows/ci.yml` 的 `db-matrix` job 起 MySQL 8.4 / MariaDB 11.8 / PostgreSQL 18
服务，用 `matrix.url` 注入 `NEOSKIN_TEST_DATABASE_URL` 后跑同一命令。

## 4. 覆盖内容

`tests/db_matrix.rs` 两个用例，只覆盖真正有方言差异的部分：

- `migrations_create_core_tables`：迁移跑通，`users` / `players` / `textures` / `options` /
  `language_lines` / `communications` 六张核心表可查
- `reserved_columns_paging_and_user_roundtrip`：
  - 保留字列 `group` / `key`（MySQL）与 `public`（PostgreSQL）写入与读回
  - `ORDER BY id DESC` + `LIMIT/OFFSET` 分页
  - 用户表自增主键、布尔列、时间列往返（`Y-m-d H:i:s`）

## 5. 已知差异

| 方言 | 差异 | 处理 |
| --- | --- | --- |
| PostgreSQL | `public` 是 schema 关键字，裸写列名会被当成 schema | 业务查询一律走构造器 `db::table(..)`，由它按方言给标识符加引号 |
| PostgreSQL | `boolean` 列不接受整数表达式 | 布尔绑定 `bool`，不要用 `0`/`1` |
| PostgreSQL | `timestamp without time zone` 不接受 text 表达式 | 时间绑定 `DateTime`，不要绑字符串 |
| PostgreSQL（裸查询） | `{}` 占位只接受标识符/字段路径，不接受字面量 `{true}` | 业务代码已无裸 SQL；安装向导的 `SELECT 1` 探测不涉及绑定值 |
| MySQL / MariaDB | `group` / `key`（以及 `type` / `public`）是保留字 | 全部走查询构造器，自动加引号；不要再为这些表写裸 SQL |
| MySQL / MariaDB | 无 `CREATE INDEX IF NOT EXISTS` | 迁移里先查后建 |
| SQLite | 对类型极其宽容（text 写进 timestamp、整数写进 boolean 都能过） | 不能靠 SQLite 验证方言问题，矩阵必须跑真库 |
| SQL Server | `laravel-rust` 无驱动的 | 不在支持范围；连接串返回明确的「暂不支持」 |

## 6. 结果

| 方言 | 本机 | CI |
| --- | --- | --- |
| SQLite | ✅ | ✅ |
| MySQL 8.4 | ✅ | ✅ |
| MariaDB 11.8 | ✅ | ✅ |
| PostgreSQL 18 | ✅ | ✅ |
| SQL Server | ❌（无驱动） | ❌ |
