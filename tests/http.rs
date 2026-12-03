//! HTTP 集成测试：语言包、bootstrap 契约、纹理服务与认证链路。
//!
//! 用 `neoskin_rs::testing` 的内存库与内存 session，不依赖外部服务。

use laravel::db;
use laravel::testing::prelude::*;

use neoskin_rs::support::hash::hash_password;

const SKIN_HASH: &str = "eb1ec525d65ba17f27e06844fc091e9eb62d855de356d2485943368537dee348";

/// 造一个用户 + 角色 + 纹理（64×64 PNG），返回 (uid, tid)。
async fn seed_player() -> (i64, i64) {
    let password = hash_password("password", Some(4)).expect("hash");
    let now = "2026-12-01 08:00:00";

    // 纹理内容真的落到存储目录，图片端点才有东西可读。
    let skin_size = neoskin_rs::testing::install_sample_skin(SKIN_HASH);
    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ('steve@example.com', 'Steve', 1000, 0, {password}, '127.0.0.1', 0, 0, {now}, {now}, 1, '')"
    )
    .insert()
    .await
    .expect("insert user");

    let user = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query user")
        .expect("user exists");

    db::query!(
        "INSERT INTO players (uid, name, tid_cape, last_modified, tid_skin) \
         VALUES ({user.uid}, 'Steve', 0, {now}, 1)"
    )
    .insert()
    .await
    .expect("insert player");

    db::query!(
        "INSERT INTO textures (tid, name, type, hash, size, uploader, public, upload_at, likes) \
         VALUES (1, 'skin', 'steve', {SKIN_HASH}, {skin_size}, {user.uid}, 1, {now}, 0)"
    )
    .insert()
    .await
    .expect("insert texture");

    (user.uid, 1)
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn health_and_lang_bundle(app: Application) {
    app.get("/__neoskin/health").await.assert_ok();

    let response = app.get("/lang/zh_CN.js").await;
    response.assert_ok();
    response.assert_header("content-type", "application/javascript; charset=utf-8");
    response.assert_see("blessing.i18n");
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn bootstrap_matches_contract(app: Application) {
    let response = app.get("/api/bootstrap?mode=site").await;

    response.assert_ok();
    response.assert_json_path("data.contractVersion", json!(1));
    response.assert_json_path("data.locale", json!("zh_CN"));
    response.assert_json_path("data.mode", json!("site"));
    response.assert_json_path("data.basePath", json!("/app-next/site/"));
    response.assert_json_path("data.user", json!(null));

    let payload = response.json();
    assert_eq!(payload["data"]["locales"].as_array().map(Vec::len), Some(13));
    assert!(
        payload["data"]["csrfToken"]
            .as_str()
            .is_some_and(|token| !token.is_empty())
    );
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn player_json_reports_skin(app: Application) {
    seed_player().await;

    let response = app.get("/Steve").await;
    response.assert_ok();
    response.assert_json_path("username", json!("Steve"));
    response.assert_json_path("skins.default", json!(SKIN_HASH));
    response.assert_json_path("cape", json!(null));

    // 未知角色仍然是 404。
    app.get("/Nobody").await.assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn texture_and_avatar_endpoints(app: Application) {
    seed_player().await;

    app.get(&format!("/textures/{SKIN_HASH}"))
        .await
        .assert_ok()
        .assert_header("content-type", "image/png");

    app.get("/avatar/1").await.assert_ok();
    app.get("/avatar/player/Steve").await.assert_ok();
    app.get(&format!("/avatar/hash/{SKIN_HASH}")).await.assert_ok();
    app.get("/preview/1").await.assert_ok();

    // 非法 hash 不会穿越目录。
    app.get("/textures/..%2F..%2Fetc%2Fpasswd").await.assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn login_grants_session_and_logout_clears_it(app: Application) {
    let (uid, _) = seed_player().await;

    let login = app
        .post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "password" }))
        .await;

    login.assert_ok();
    login.assert_json_path("code", json!(0));
    login.assert_json_path("data.uid", json!(uid));

    let me = app.get("/api/user").with_cookies_from(&login).await;
    me.assert_ok();
    me.assert_json_path("code", json!(0));
    me.assert_json_path("data.nickname", json!("Steve"));

    let logout = app.post("/auth/logout").with_cookies_from(&login).await;
    logout.assert_ok();
    logout.assert_json_path("code", json!(0));
    logout.assert_session_missing("neoskin_uid");
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn login_rejects_wrong_password(app: Application) {
    seed_player().await;

    let response = app
        .post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "nope1234" }))
        .await;

    response.assert_ok();
    response.assert_json_path("code", json!(1));
    response.assert_json_path("data.reason", json!("password"));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn login_validates_empty_fields(app: Application) {
    let response = app
        .post("/auth/login")
        .json(json!({ "identification": "", "password": "" }))
        .await;

    response.assert_status(422);
    // 本地化文案：字段名必须出现在 `errors` 里，且不是框架默认的英文 required。
    response.assert_json_path_where::<Vec<String>>("errors.identification", |messages| {
        messages
            .first()
            .is_some_and(|text| text.contains("不能为空") && !text.contains("field is required"))
    });
    response.assert_json_path_where::<Vec<String>>("errors.password", |messages| {
        messages
            .first()
            .is_some_and(|text| text.contains("密码"))
    });
    // Laravel 在多个错误时追加 "(and N more errors)"。
    response.assert_json_path_where::<String>("message", |text| text.contains("more error"));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn bootstrap_carries_authenticated_user(app: Application) {
    let (uid, _) = seed_player().await;

    let login = app
        .post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "password" }))
        .await;
    login.assert_ok();

    let response = app
        .get("/api/bootstrap?mode=admin")
        .with_cookies_from(&login)
        .await;

    response.assert_ok();
    response.assert_json_path("data.mode", json!("admin"));
    response.assert_json_path("data.basePath", json!("/app-next/admin/"));
    response.assert_json_path("data.user.uid", json!(uid));
    // 契约要求这四个是布尔值：数字会让前端 `assertBootstrap` 抛错并白屏。
    response.assert_json_path("data.user.verified", json!(true));
    response.assert_json_path("data.user.darkMode", json!(false));
    response.assert_json_path("data.user.isAdmin", json!(false));
    response.assert_json_path("data.user.isBanned", json!(false));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn me_requires_authentication(app: Application) {
    app.get("/api/user").await.assert_unauthorized();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn shell_injects_csrf_and_bootstrap(app: Application) {
    let response = app.get("/app-next/site").await;

    response.assert_ok();
    response.assert_header("content-type", "text/html; charset=utf-8");
    // 壳里必须有 CSRF meta 与 bootstrap JSON，前端才能启动。
    response.assert_see("<meta name=\"csrf-token\"");
    response.assert_see("id=\"neoskin-bootstrap\"");
    response.assert_see("\"contractVersion\":1");

    // 产物自带 `neoskin-mode`，注入时不能再加一个。
    let body = response.text();
    assert_eq!(
        body.matches("name=\"neoskin-mode\"").count(),
        1,
        "neoskin-mode meta 重复"
    );

    // 前端 history 路由回落到同一个壳。
    app.get("/app-next/site/user/profile").await.assert_ok();

    // 未知端名与缺失的静态文件是 404。
    app.get("/app-next/nope").await.assert_not_found();
    app.get("/app-next/site/assets/does-not-exist.js")
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn shell_serves_hashed_assets(app: Application) {
    let response = app
        .get("/app-next/site/assets/index-fU0N2UJu.js")
        .await;

    response.assert_ok();
    response.assert_header("content-type", "application/javascript; charset=utf-8");
    response.assert_header("cache-control", "public, max-age=31536000, immutable");

    // 目录穿越被拒绝。
    app.get("/app-next/site/assets/..%2F..%2F..%2Fsrc%2Fmain.rs")
        .await
        .assert_not_found();
}
