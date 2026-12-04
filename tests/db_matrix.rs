//! DB 矩阵：在 SQLite / MySQL / MariaDB / PostgreSQL 上验证迁移与核心查询。
//!
//! 连接串由 `NEOSKIN_TEST_DATABASE_URL` 指定（CI 的 `db-matrix` job 会设置），
//! 未设置时用内存 SQLite。框架的 `refresh_database` 会为每个测试借一个独立的
//! slot 库（`<库名>_test_<n>`），所以这些用例可以并行跑在同一个服务器上。
//!
//! 这里只覆盖真正有方言差异的部分：建表迁移、带引号的保留字列、`ORDER BY` +
//! `LIMIT/OFFSET` 分页、时间列的往返。

use laravel::db;
use laravel::testing::prelude::*;

use neoskin_rs::models::language_line::LanguageLine;
use neoskin_rs::models::user::User;
use neoskin_rs::support::hash::hash_password;
use neoskin_rs::support::storage;

#[laravel::test(app = neoskin_rs::testing::create)]
async fn migrations_create_core_tables(app: Application) {
    // 迁移跑通、核心表都能查（结果为空也算通过）。
    for table in [
        "users",
        "players",
        "textures",
        "options",
        "language_lines",
        "communications",
    ] {
        let count = db::table(table)
            .count()
            .await
            .unwrap_or_else(|error| panic!("{table} 查询失败：{error}"));

        assert_eq!(count, 0, "{table} 应为空表");
    }

    let _ = &app;
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn reserved_columns_paging_and_user_roundtrip(app: Application) {
    let now = storage::now_datetime();

    // ---- 保留字列（`group` / `key`）：MySQL 上必须被正确加引号 ----
    for (group, key, text) in [
        ("front-end", "auth.login", r#"{"zh_CN":"登录"}"#),
        ("front-end", "auth.register", r#"{"zh_CN":"注册"}"#),
        ("admin", "index.title", r#"{"zh_CN":"仪表盘"}"#),
    ] {
        LanguageLine::create(group, key, text, now)
            .await
            .expect("插入翻译覆盖项");
    }

    assert_eq!(LanguageLine::count().await.expect("计数"), 3);

    // ---- 分页：新的在前，`LIMIT/OFFSET` 在各库都成立 ----
    let first = LanguageLine::page(2, 0).await.expect("第一页");
    assert_eq!(first.len(), 2);
    assert!(first[0].id > first[1].id, "应按 id 倒序");

    let second = LanguageLine::page(2, 2).await.expect("第二页");
    assert_eq!(second.len(), 1);

    // 保留字列读回来要原样。
    let found = LanguageLine::find(first[0].id)
        .await
        .expect("查询")
        .expect("应存在");
    assert_eq!(found.group, first[0].group);
    assert_eq!(found.key, first[0].key);

    LanguageLine::set_text(found.id, r#"{"zh_CN":"改过"}"#, now)
        .await
        .expect("更新");
    let updated = LanguageLine::find(found.id)
        .await
        .expect("查询")
        .expect("应存在");
    assert_eq!(updated.text, r#"{"zh_CN":"改过"}"#);

    LanguageLine::delete(found.id).await.expect("删除");
    assert_eq!(LanguageLine::count().await.expect("计数"), 2);

    // ---- 用户表：自增主键、布尔、时间列往返 ----
    // 布尔列必须绑定 bool：PostgreSQL 的 `boolean` 不接受整数表达式。
    // 时间列必须绑定 DateTime：PostgreSQL 的 `timestamp` 不接受 text（SQLite 宽容，
    // MySQL 会隐式转换，只有 PG 会直接报错）。
    let password = hash_password("password", Some(4)).expect("hash");
    let stamp = "2026-12-01 08:00:00"
        .parse::<laravel::time::civil::DateTime>()
        .expect("时间");
    let stamp_text = storage::datetime_string(stamp);
    let dark_mode = true;
    let verified = true;
    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ('matrix@example.com', '矩阵', 1000, 0, {password}, '127.0.0.1', {dark_mode}, 2, \
                 {stamp}, {stamp}, {verified}, '')"
    )
    .insert()
    .await
    .expect("插入用户");

    let user = User::find_by_email("matrix@example.com")
        .await
        .expect("查询用户")
        .expect("用户应存在");

    assert_eq!(user.nickname, "矩阵");
    assert_eq!(user.permission, 2);
    assert!(user.is_dark_mode);
    assert!(user.verified);
    assert!(user.uid > 0);
    // 时间列读回来要能格式化成 PHP 的 `Y-m-d H:i:s`。
    assert_eq!(storage::datetime_string(user.register_at), stamp_text);
    assert_eq!(stamp_text, "2026-12-01 08:00:00");

    let _ = &app;
}
