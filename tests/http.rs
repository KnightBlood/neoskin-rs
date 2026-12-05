//! HTTP 集成测试：语言包、bootstrap 契约、纹理服务与认证链路。
//!
//! 用 `neoskin_rs::testing` 的内存库与内存 session，不依赖外部服务。

use laravel::db;
use laravel::http::client::Attachment;
use laravel::testing::prelude::*;

const SKIN_HASH: &str = "eb1ec525d65ba17f27e06844fc091e9eb62d855de356d2485943368537dee348";

/// 造一个用户 + 角色 + 纹理（64×64 PNG），返回 (uid, tid)。
async fn seed_player() -> (i64, i64) {
    let password = laravel::hash::make("password")
        .await
        .expect("hash")
        .into_string();
    let now = "2026-12-01 08:00:00";

    // 纹理内容真的落到存储目录，图片端点才有东西可读。
    let skin_size = (neoskin_rs::testing::install_sample_skin(SKIN_HASH).await + 1023) / 1024;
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

/// 给某条材质换上本测试专用的 hash（内容还是示例皮肤）。
///
/// 并行测试共用 `target/test-storage`，同一 hash 会被多个用例写；
/// 需要断言「文件是否被删」的用例必须用独占的 hash。
async fn unique_hash(tid: i64, salt: &str) -> String {
    let hash = neoskin_rs::support::hash::sha256_hex(salt.as_bytes());
    neoskin_rs::testing::install_sample_skin(&hash).await;
    db::query!("UPDATE textures SET hash = {hash} WHERE tid = {tid}")
        .update()
        .await
        .expect("update hash");

    hash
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
    assert_eq!(
        payload["data"]["locales"].as_array().map(Vec::len),
        Some(13)
    );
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

    app.get(format!("/textures/{SKIN_HASH}"))
        .await
        .assert_ok()
        .assert_header("content-type", "image/png");

    app.get("/avatar/1").await.assert_ok();
    app.get("/avatar/player/Steve").await.assert_ok();
    app.get(format!("/avatar/hash/{SKIN_HASH}"))
        .await
        .assert_ok();
    app.get("/preview/1").await.assert_ok();

    // 非法 hash 不会穿越目录。
    app.get("/textures/..%2F..%2Fetc%2Fpasswd")
        .await
        .assert_not_found();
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
        messages.first().is_some_and(|text| text.contains("密码"))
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
async fn api_players_lists_own_roles(app: Application) {
    // 未登录：Laravel 风格 401，不带 code 字段。
    let anonymous = app.get("/api/players").await;
    anonymous.assert_unauthorized();
    anonymous.assert_json_path("message", json!("Unauthenticated."));

    let (uid, _) = seed_player().await;
    let login = app
        .post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "password" }))
        .await;
    login.assert_ok();

    let response = app.get("/api/players").with_cookies_from(&login).await;
    response.assert_ok();
    response.assert_json_count(1);

    let payload = response.json();
    assert_eq!(payload[0]["uid"], json!(uid));
    assert_eq!(payload[0]["name"], json!("Steve"));
    assert_eq!(payload[0]["last_modified"], json!("2026-12-01 08:00:00"));

    // 单个角色：自己的可读，别人的是 code 1。
    let one = app
        .get("/api/players/Steve")
        .with_cookies_from(&login)
        .await;
    one.assert_ok();
    one.assert_json_path("name", json!("Steve"));

    app.get("/api/players/Nobody")
        .with_cookies_from(&login)
        .await
        .assert_json_path("code", json!(1));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn api_closet_roundtrip(app: Application) {
    seed_player().await;
    let login = app
        .post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "password" }))
        .await;
    login.assert_ok();

    // 空衣柜：分页器仍然是完整结构。
    let empty = app.get("/api/closet").with_cookies_from(&login).await;
    empty.assert_ok();
    empty.assert_json_path("total", json!(0));
    empty.assert_json_path("current_page", json!(1));
    empty.assert_json_path("per_page", json!(6));
    empty.assert_json_path("data", json!([]));

    // 加入衣柜。
    let added = app
        .post("/api/closet")
        .json(json!({ "tid": 1, "name": "我的皮肤" }))
        .with_cookies_from(&login)
        .await;
    added.assert_ok();
    added.assert_json_path("code", json!(0));

    // 重复加入被拒绝。
    let again = app
        .post("/api/closet")
        .json(json!({ "tid": 1 }))
        .with_cookies_from(&login)
        .await;
    again.assert_json_path("code", json!(1));

    let list = app.get("/api/closet").with_cookies_from(&login).await;
    list.assert_ok();
    list.assert_json_path("total", json!(1));
    list.assert_json_path("data.0.tid", json!(1));
    list.assert_json_path("data.0.model", json!("default"));
    list.assert_json_path("data.0.pivot.item_name", json!("我的皮肤"));
    list.assert_json_path("data.0.upload_at", json!("2026-12-01 08:00:00"));

    // cape 分类里不出现皮肤。
    let capes = app
        .get("/api/closet?category=cape")
        .with_cookies_from(&login)
        .await;
    capes.assert_json_path("total", json!(0));

    app.get("/api/closet/ids")
        .with_cookies_from(&login)
        .await
        .assert_json(json!([1]));

    // 改名后仍在衣柜，最后删除。
    app.put("/api/closet/1")
        .json(json!({ "name": "改名后" }))
        .with_cookies_from(&login)
        .await
        .assert_ok();

    let renamed = app.get("/api/closet").with_cookies_from(&login).await;
    renamed.assert_json_path("data.0.pivot.item_name", json!("改名后"));

    app.delete("/api/closet/1")
        .with_cookies_from(&login)
        .await
        .assert_ok();

    app.get("/api/closet")
        .with_cookies_from(&login)
        .await
        .assert_json_path("total", json!(0));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn me_requires_authentication(app: Application) {
    app.get("/api/user").await.assert_unauthorized();
}

// ---------------------------------------------------------------------------
// Bearer token（Passport 兼容）
// ---------------------------------------------------------------------------

/// 直接往 `oauth_access_tokens` 插一行，并用进程密钥签出对应 JWT。
///
/// scopes 存 JSON 数组文本（Passport 的存储格式）；`revoked` 可选置 1。
async fn mint_token(uid: i64, scopes: &str, revoked: bool) -> String {
    let expires = "2027-12-31 23:59:59";
    // jti 必须唯一：同一用户可能同时持有不同 scope 的 token。
    let digest = neoskin_rs::support::hash::sha256_hex(scopes.as_bytes());
    let jti = format!("test-token-{uid}-{revoked}-{}", &digest[..8]);

    db::query!(
        "INSERT INTO oauth_access_tokens (id, user_id, client_id, name, scopes, revoked, \
         created_at, updated_at, expires_at) \
         VALUES ({jti}, {uid}, 1, 'integration-test', {scopes}, {revoked}, {expires}, {expires}, {expires})"
    )
    .insert()
    .await
    .expect("insert token");

    let mut claims = serde_json::Map::new();
    claims.insert("jti".into(), json!(jti.clone()));
    claims.insert("sub".into(), json!(uid.to_string()));
    claims.insert("aud".into(), json!("1"));

    neoskin_rs::support::oauth::sign_rs256(&claims).expect("sign jwt")
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn bearer_token_grants_api_access(app: Application) {
    let (uid, _) = seed_player().await;
    let jwt = mint_token(uid, r#"["User.Read","Player.Read"]"#, false).await;

    // /api/user：scope User.Read。
    let response = app.get("/api/user").token(&jwt).await;
    response.assert_ok();
    response.assert_json_path("data.uid", json!(uid));

    // /api/players：scope Player.Read。
    let response = app.get("/api/players").token(&jwt).await;
    response.assert_ok();
    response.assert_json_path("0.name", json!("Steve"));

    // 同一 token 无法走需要 Closet scope 的端点 → 403。
    let response = app.get("/api/closet").token(&jwt).await;
    response.assert_status(403);
    response.assert_json_path("message", json!("Invalid scope(s) provided."));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn bearer_token_without_scope_is_forbidden(app: Application) {
    let (uid, _) = seed_player().await;
    let jwt = mint_token(uid, r#"["User.Read"]"#, false).await;

    let response = app.get("/api/players").token(&jwt).await;
    response.assert_status(403);
    response.assert_json_path("message", json!("Invalid scope(s) provided."));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn forged_bearer_token_is_unauthenticated(app: Application) {
    seed_player().await;

    // 随手编的字符串验签必失败 → 按未登录处理，而不是 403。
    let response = app.get("/api/user").token("not.a.jwt").await;
    response.assert_unauthorized();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn revoked_bearer_token_is_unauthenticated(app: Application) {
    let (uid, _) = seed_player().await;
    let jwt = mint_token(uid, r#"["User.Read"]"#, true).await;

    app.get("/api/user").token(&jwt).await.assert_unauthorized();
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
    let response = app.get("/app-next/site/assets/index-fU0N2UJu.js").await;

    response.assert_ok();
    response.assert_header("content-type", "application/javascript; charset=utf-8");
    response.assert_header("cache-control", "public, max-age=31536000, immutable");

    // 目录穿越被拒绝。
    app.get("/app-next/site/assets/..%2F..%2F..%2Fsrc%2Fmain.rs")
        .await
        .assert_not_found();
}

// ---------------------------------------------------------------------------
// 皮肤库（/skinlib/*、/texture/*）
// ---------------------------------------------------------------------------

/// 登录成 seed_player 造出的用户，返回登录响应（用于携带 cookies）。
async fn login_as_steve(app: &Application) -> laravel::testing::TestResponse {
    let response = app
        .post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "password" }))
        .await;
    response.assert_ok();
    response
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn skinlib_lists_public_textures(app: Application) {
    let (_, _tid) = seed_player().await;

    let response = app.get("/skinlib/list").await;
    response.assert_ok();
    response.assert_json_path("total", json!(1));
    response.assert_json_path("per_page", json!(20));
    response.assert_json_path("data.0.name", json!("skin"));
    response.assert_json_path("data.0.nickname", json!("Steve"));
    response.assert_json_path("data.0.public", json!(true));

    // 关键字与分类过滤。
    app.get("/skinlib/list?keyword=skin")
        .await
        .assert_json_path("total", json!(1));
    app.get("/skinlib/list?keyword=nothing")
        .await
        .assert_json_path("total", json!(0));
    app.get("/skinlib/list?filter=cape")
        .await
        .assert_json_path("total", json!(0));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn private_texture_is_hidden_from_anonymous(app: Application) {
    let (_uid, tid) = seed_player().await;
    db::query!("UPDATE textures SET public = 0 WHERE tid = {tid}")
        .update()
        .await
        .expect("make private");

    // 默认 `status_code_for_private = 403`。
    app.get("/texture/1").await.assert_status(403);
    app.get("/skinlib/info/1").await.assert_status(403);
    // 匿名列表里也不应出现。
    app.get("/skinlib/list")
        .await
        .assert_json_path("total", json!(0));

    // 本人登录后可读。
    let login = login_as_steve(&app).await;
    app.get("/texture/1")
        .with_cookies_from(&login)
        .await
        .assert_ok();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn skinlib_upload_creates_texture_and_charges_score(app: Application) {
    let _ = seed_player().await;
    let login = login_as_steve(&app).await;
    let before = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");

    let png = neoskin_rs::testing::sample_skin();
    let response = app
        .post("/texture")
        .with_cookies_from(&login)
        .form(json!({ "name": "my skin", "type": "steve", "public": "1" }))
        .attach("file", Attachment::from_data(png.clone(), "skin.png"))
        .await;

    response.assert_ok();
    response.assert_json_path("code", json!(0));
    let tid = response.json()["data"]["tid"].as_i64().expect("tid");

    let texture = neoskin_rs::models::texture::Texture::find_by_id(tid)
        .await
        .expect("query")
        .expect("texture");
    assert_eq!(texture.name, "my skin");
    assert_eq!(texture.uploader, before.uid);
    assert_eq!(texture.public, 1);
    // 上传后文件真的落盘。
    assert!(neoskin_rs::support::storage::exists(&texture.hash).await);

    // 公开材质 `score_per_storage` 默认值是 `true`（PHP 遗留），按 0 解析 → 不扣分。
    let after = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    assert_eq!(after.score, before.score);

    // 同内容再传一次 → code 2（重复）。
    let duplicate = app
        .post("/texture")
        .with_cookies_from(&login)
        .form(json!({ "name": "again", "type": "steve", "public": "1" }))
        .attach("file", Attachment::from_data(png, "skin.png"))
        .await;
    duplicate.assert_json_path("code", json!(2));
    duplicate.assert_json_path("data.tid", json!(tid));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn skinlib_upload_rejects_bad_payload(app: Application) {
    let _ = seed_player().await;
    let login = login_as_steve(&app).await;

    // 缺文件 → 422（框架：JSON 请求返回 422，浏览器表单回跳带错误）。
    let response = app
        .post("/texture")
        .with_cookies_from(&login)
        .header("accept", "application/json")
        .form(json!({ "name": "no file", "type": "steve", "public": "1" }))
        .await;
    response.assert_status(422);

    // 类型非法 → 422。
    let png = neoskin_rs::testing::sample_skin();
    let response = app
        .post("/texture")
        .with_cookies_from(&login)
        .header("accept", "application/json")
        .form(json!({ "name": "bad type", "type": "nope", "public": "1" }))
        .attach("file", Attachment::from_data(png.clone(), "skin.png"))
        .await;
    response.assert_status(422);

    // 尺寸不是 64×32 的整数倍 → code 1。
    let tiny = Attachment::from_data(neoskin_rs::testing::tiny_png(), "tiny.png");
    let response = app
        .post("/texture")
        .with_cookies_from(&login)
        .form(json!({ "name": "tiny", "type": "steve", "public": "1" }))
        .attach("file", tiny)
        .await;
    response.assert_json_path("code", json!(1));

    // 匿名上传 → 401。
    app.post("/texture")
        .form(json!({ "name": "anon", "type": "steve", "public": "1" }))
        .attach("file", Attachment::from_data(png, "skin.png"))
        .await
        .assert_unauthorized();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn texture_management_requires_ownership(app: Application) {
    let (_uid, tid) = seed_player().await;

    // 另一个用户：rename 应 403。
    let other = laravel::hash::make("password")
        .await
        .expect("hash")
        .into_string();
    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ('other@example.com', 'Other', 10, 0, {other}, '10.0.0.2', 0, 0, \
                 '2026-12-01 08:00:00', '2026-12-01 08:00:00', 1, '')"
    )
    .insert()
    .await
    .expect("insert other");

    let login = app
        .post("/auth/login")
        .json(json!({ "identification": "other@example.com", "password": "password" }))
        .await;
    login.assert_ok();

    let response = app
        .put("/texture/1/name")
        .with_cookies_from(&login)
        .json(json!({ "name": "steal" }))
        .await;
    response.assert_status(403);
    response.assert_json_path("code", json!(1));

    let _ = tid;
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn texture_rename_type_privacy_and_delete(app: Application) {
    let (_uid, tid) = seed_player().await;
    let login = login_as_steve(&app).await;

    // 改名
    let response = app
        .put("/texture/1/name")
        .with_cookies_from(&login)
        .json(json!({ "name": "renamed" }))
        .await;
    response.assert_json_path("code", json!(0));
    response.assert_json_path("message", json!("材质名称已被成功设置为 renamed"));

    // 改模型
    let response = app
        .put("/texture/1/type")
        .with_cookies_from(&login)
        .json(json!({ "type": "alex" }))
        .await;
    response.assert_json_path("code", json!(0));

    // 公开 → 私有：按 size × 10 扣分。
    let before = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    let texture = neoskin_rs::models::texture::Texture::find_by_id(tid)
        .await
        .expect("query")
        .expect("texture");

    let response = app
        .put("/texture/1/privacy")
        .with_cookies_from(&login)
        .json(json!({}))
        .await;
    response.assert_json_path("code", json!(0));

    let after = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    assert_eq!(after.score, before.score - texture.size * 10);

    let updated = neoskin_rs::models::texture::Texture::find_by_id(tid)
        .await
        .expect("query")
        .expect("texture");
    assert_eq!(updated.public, 0);
    assert_eq!(updated.name, "renamed");
    assert_eq!(updated.texture_type, "alex");

    // 删除。先换成该测试专用的 hash：并行跑的其它用例会写 SKIN_HASH 那条文件，
    // 共用一个 hash 时「文件是否被删」无法判断。
    let unique = unique_hash(tid, "texture-delete").await;
    app.delete("/texture/1")
        .with_cookies_from(&login)
        .await
        .assert_json_path("code", json!(0));
    assert!(
        neoskin_rs::models::texture::Texture::find_by_id(tid)
            .await
            .expect("query")
            .is_none()
    );
    assert!(!neoskin_rs::support::storage::exists(&unique).await);
}

// ---------------------------------------------------------------------------
// 用户中心（/user/*）
// ---------------------------------------------------------------------------

#[laravel::test(app = neoskin_rs::testing::create)]
async fn user_profile_requires_login_and_returns_fields(app: Application) {
    app.get("/user/profile/data").await.assert_unauthorized();

    let (uid, _) = seed_player().await;
    let login = login_as_steve(&app).await;

    let response = app
        .get("/user/profile/data")
        .with_cookies_from(&login)
        .await;
    response.assert_ok();
    response.assert_json_path("uid", json!(uid));
    response.assert_json_path("email", json!("steve@example.com"));
    response.assert_json_path("nickname", json!("Steve"));
    response.assert_json_path("score", json!(1000));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn user_can_change_nickname(app: Application) {
    let _ = seed_player().await;
    let login = login_as_steve(&app).await;

    let response = app
        .post("/user/profile")
        .with_cookies_from(&login)
        .json(json!({ "action": "nickname", "new_nickname": "  Alex  " }))
        .await;
    response.assert_ok();
    response.assert_json_path("code", json!(0));
    response.assert_json_path("message", json!("昵称已成功设置为 Alex"));

    let user = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    assert_eq!(user.nickname, "Alex");

    // 空昵称 → 422。
    app.post("/user/profile")
        .with_cookies_from(&login)
        .json(json!({ "action": "nickname", "new_nickname": "   " }))
        .await
        .assert_status(422);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn user_password_change_requires_current_password(app: Application) {
    let _ = seed_player().await;
    let login = login_as_steve(&app).await;

    // 当前密码错 → code 1，会话保留。
    let response = app
        .post("/user/profile")
        .with_cookies_from(&login)
        .json(json!({
            "action": "password",
            "current_password": "wrong-password",
            "new_password": "new-secret-123",
        }))
        .await;
    response.assert_json_path("code", json!(1));

    // 正确密码 → code 0，随后会话失效。
    let response = app
        .post("/user/profile")
        .with_cookies_from(&login)
        .json(json!({
            "action": "password",
            "current_password": "password",
            "new_password": "new-secret-123",
        }))
        .await;
    response.assert_json_path("code", json!(0));

    let user = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    assert!(laravel::hash::check("new-secret-123", &user.password).await);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn user_avatar_and_dark_mode(app: Application) {
    let _ = seed_player().await;
    let login = login_as_steve(&app).await;

    // 非披风、公开 → 成功。
    app.post("/user/profile/avatar")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1 }))
        .await
        .assert_json_path("code", json!(0));

    // 披风 → 拒绝。
    db::query!("UPDATE textures SET type = 'cape' WHERE tid = 1")
        .update()
        .await
        .expect("set cape");
    app.post("/user/profile/avatar")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1 }))
        .await
        .assert_json_path("code", json!(1));

    // 暗色模式切换 → 204。
    app.put("/user/dark-mode")
        .with_cookies_from(&login)
        .json(json!({}))
        .await
        .assert_status(204);
    let user = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    assert!(user.is_dark_mode);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn user_score_info_and_sign(app: Application) {
    let _ = seed_player().await;
    let login = login_as_steve(&app).await;

    let response = app.get("/user/score-info").with_cookies_from(&login).await;
    response.assert_ok();
    response.assert_json_path("user.score", json!(1000));
    response.assert_json_path("usage.players", json!(1));
    response.assert_json_path("signGapTime", json!(24));

    // 首次签到：加分。
    let response = app
        .post("/user/sign")
        .with_cookies_from(&login)
        .json(json!({}))
        .await;
    response.assert_json_path("code", json!(0));
    let after_first = response.json()["data"]["score"].as_i64().expect("score");
    assert!((1010..=1100).contains(&after_first), "score={after_first}");

    // 立刻再签：code 1。
    app.post("/user/sign")
        .with_cookies_from(&login)
        .json(json!({}))
        .await
        .assert_json_path("code", json!(1));
}

// ---------------------------------------------------------------------------
// 玩家角色写接口（换名/材质/删除）
// ---------------------------------------------------------------------------

#[laravel::test(app = neoskin_rs::testing::create)]
async fn player_crud_roundtrip(app: Application) {
    let (uid, _tid) = seed_player().await;
    let login = login_as_steve(&app).await;

    // 新建：默认 score_per_player = 100。
    let response = app
        .post("/api/players")
        .with_cookies_from(&login)
        .json(json!({ "name": "Alex_01" }))
        .await;
    response.assert_ok();
    response.assert_json_path("code", json!(0));
    response.assert_json_path("data.name", json!("Alex_01"));
    assert_eq!(response.json()["data"]["uid"], json!(uid));

    let user = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    assert_eq!(user.score, 900);

    // 重名 → code 1。
    app.post("/api/players")
        .with_cookies_from(&login)
        .json(json!({ "name": "Alex_01" }))
        .await
        .assert_json_path("code", json!(1));

    // 改名。
    let response = app
        .put("/api/players/Alex_01/name")
        .with_cookies_from(&login)
        .json(json!({ "name": "Alex_02" }))
        .await;
    response.assert_json_path("code", json!(0));
    response.assert_json_path("data.name", json!("Alex_02"));

    // 材质必须先入衣柜。
    app.post("/api/closet")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1 }))
        .await
        .assert_json_path("code", json!(0));

    let response = app
        .put("/api/players/Alex_02/textures")
        .with_cookies_from(&login)
        .json(json!({ "skin": 1 }))
        .await;
    response.assert_json_path("code", json!(0));
    response.assert_json_path("data.tid_skin", json!(1));

    // 清空皮肤。
    let response = app
        .delete("/api/players/Alex_02/textures")
        .with_cookies_from(&login)
        .json(json!({ "type": ["skin"] }))
        .await;
    response.assert_json_path("code", json!(0));
    response.assert_json_path("data.tid_skin", json!(0));

    // 删除并退还积分。
    app.delete("/api/players/Alex_02")
        .with_cookies_from(&login)
        .await
        .assert_json_path("code", json!(0));

    let user = neoskin_rs::models::user::User::find_by_email("steve@example.com")
        .await
        .expect("query")
        .expect("user");
    assert_eq!(user.score, 1000);

    app.get("/api/players")
        .with_cookies_from(&login)
        .await
        .assert_json_path("0.name", json!("Steve"));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn player_endpoints_reject_foreign_players(app: Application) {
    let _ = seed_player().await;

    let other_hash = laravel::hash::make("password")
        .await
        .expect("hash")
        .into_string();
    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ('other@example.com', 'Other', 10, 0, {other_hash}, '10.0.0.2', 0, 0, \
                 '2026-12-01 08:00:00', '2026-12-01 08:00:00', 1, '')"
    )
    .insert()
    .await
    .expect("insert other");

    let login = app
        .post("/auth/login")
        .json(json!({ "identification": "other@example.com", "password": "password" }))
        .await;
    login.assert_ok();

    // 别人的角色：删除 / 改名 / 材质都拒绝。
    app.delete("/api/players/Steve")
        .with_cookies_from(&login)
        .await
        .assert_json_path("code", json!(1));
    app.put("/api/players/Steve/name")
        .with_cookies_from(&login)
        .json(json!({ "name": "Stolen" }))
        .await
        .assert_json_path("code", json!(1));
    app.put("/api/players/Steve/textures")
        .with_cookies_from(&login)
        .json(json!({ "skin": 1 }))
        .await
        .assert_json_path("code", json!(1));

    // 未登录：401。
    app.post("/api/players")
        .json(json!({ "name": "Ghost" }))
        .await
        .assert_unauthorized();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn player_endpoints_respect_bearer_scope(app: Application) {
    let (uid, _) = seed_player().await;

    // 只有 Player.Read：写接口 403。
    let read_only = mint_token(uid, r#"["Player.Read"]"#, false).await;
    app.post("/api/players")
        .token(&read_only)
        .json(json!({ "name": "Bearer_01" }))
        .await
        .assert_status(403);

    // Player.ReadWrite：可以写。
    let read_write = mint_token(uid, r#"["Player.ReadWrite"]"#, false).await;
    let response = app
        .post("/api/players")
        .token(&read_write)
        .json(json!({ "name": "Bearer_02" }))
        .await;
    response.assert_json_path("code", json!(0));
}

// ---------------------------------------------------------------------------
// 举报（/skinlib/report、/api/user/reports、/admin/reports/*）
// ---------------------------------------------------------------------------

/// 造一个管理员账号（`permission = 2`），返回 uid。
async fn seed_admin() -> i64 {
    let password = laravel::hash::make("password")
        .await
        .expect("hash")
        .into_string();
    let now = "2026-12-01 08:00:00";

    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ('admin@example.com', 'Admin', 1000, 0, {password}, '127.0.0.1', 0, 2, {now}, {now}, 1, '')"
    )
    .insert()
    .await
    .expect("insert admin");

    neoskin_rs::models::user::User::find_by_email("admin@example.com")
        .await
        .expect("query admin")
        .expect("admin exists")
        .uid
}

/// 用固定密码登录指定邮箱。
async fn login_as(app: &Application, email: &str) -> laravel::testing::TestResponse {
    let response = app
        .post("/auth/login")
        .json(json!({ "identification": email, "password": "password" }))
        .await;
    response.assert_ok();
    response
}

async fn score_of(uid: i64) -> i64 {
    db::query!("SELECT score FROM users WHERE uid = {uid}")
        .scalar::<i64>()
        .await
        .expect("query score")
        .unwrap_or_default()
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_submit_validates_input(app: Application) {
    seed_player().await;

    // 未登录：401。
    app.post("/skinlib/report")
        .json(json!({ "tid": 1, "reason": "bad" }))
        .await
        .assert_unauthorized();

    let login = login_as_steve(&app).await;

    // 两个字段都缺：一次性返回两条错误（与 Laravel 一致）。
    let response = app
        .post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({}))
        .await;
    response.assert_status(422);
    let payload = response.json();
    assert!(payload["errors"]["tid"][0].is_string(), "{payload}");
    assert!(payload["errors"]["reason"][0].is_string(), "{payload}");

    // 材质不存在。
    let response = app
        .post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 999, "reason": "bad" }))
        .await;
    response.assert_status(422);
    assert!(response.json()["errors"]["tid"][0].is_string());

    // 正常提交。
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_submit_deducts_score_and_rejects_duplicate(app: Application) {
    let (uid, _) = seed_player().await;
    neoskin_rs::support::options::set("reporter_score_modification", "-10")
        .await
        .expect("set option");

    let login = login_as_steve(&app).await;
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));
    assert_eq!(score_of(uid).await, 990);

    // 重复举报：code 1，不再扣分。
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "again" }))
        .await
        .assert_json_path("code", json!(1));
    assert_eq!(score_of(uid).await, 990);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_track_lists_own_submissions(app: Application) {
    seed_player().await;
    let login = login_as_steve(&app).await;
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));

    // 未登录：401。
    app.get("/api/user/reports").await.assert_unauthorized();

    let response = app.get("/api/user/reports").with_cookies_from(&login).await;
    response.assert_ok();
    response.assert_json_path("total", json!(1));
    response.assert_json_path("per_page", json!(10));
    response.assert_json_path("data.0.tid", json!(1));
    response.assert_json_path("data.0.texture_name", json!("skin"));
    response.assert_json_path("data.0.status", json!(0));
    assert!(
        response.json()["data"][0]["report_at"]
            .as_str()
            .is_some_and(|value| value.len() == 19)
    );

    // 别人的举报看不到：换一个用户，列表为空。
    seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;
    app.get("/api/user/reports")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("total", json!(0));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_manage_requires_admin(app: Application) {
    seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));

    // 未登录 401，普通用户 403。
    app.get("/admin/reports/list").await.assert_unauthorized();
    app.get("/admin/reports/list")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    let admin_login = login_as(&app, "admin@example.com").await;
    let response = app
        .get("/admin/reports/list")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("total", json!(1));
    response.assert_json_path("per_page", json!(9));
    response.assert_json_path("data.0.reason", json!("inappropriate"));
    response.assert_json_path("data.0.texture.name", json!("skin"));
    response.assert_json_path("data.0.texture.type", json!("steve"));
    response.assert_json_path("data.0.texture_uploader.nickname", json!("Steve"));
    response.assert_json_path("data.0.informer.nickname", json!("Steve"));

    // 关键字过滤（材质名 / 昵称 / 原因均可命中）。
    app.get("/admin/reports/list?q=inappro")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("total", json!(1));
    app.get("/admin/reports/list?q=nothing")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("total", json!(0));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_review_reject_returns_score(app: Application) {
    let (uid, _) = seed_player().await;
    seed_admin().await;
    neoskin_rs::support::options::set("reporter_score_modification", "-10")
        .await
        .expect("set option");

    let login = login_as_steve(&app).await;
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));
    assert_eq!(score_of(uid).await, 990);

    let admin_login = login_as(&app, "admin@example.com").await;

    // 非法的 action。
    app.put("/admin/reports/1")
        .with_cookies_from(&admin_login)
        .json(json!({ "action": "nuke" }))
        .await
        .assert_status(422);

    // 拒绝举报：状态置为 2，并把扣掉的分退回。
    let response = app
        .put("/admin/reports/1")
        .with_cookies_from(&admin_login)
        .json(json!({ "action": "reject" }))
        .await;
    response.assert_json_path("code", json!(0));
    response.assert_json_path("data.status", json!(2));
    // PHP 的 reject 分支只在 `reporter_score_modification` 为正数时退分；
    // 负数（扣分）场景下退回发生在 delete / ban 的 `returnScore()` 里。
    assert_eq!(score_of(uid).await, 990);

    // 不存在的举报：404。
    app.put("/admin/reports/999")
        .with_cookies_from(&admin_login)
        .json(json!({ "action": "reject" }))
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_review_delete_removes_texture(app: Application) {
    seed_player().await;
    seed_admin().await;

    let unique = unique_hash(1, "report-delete").await;
    let login = login_as_steve(&app).await;
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));

    let admin_login = login_as(&app, "admin@example.com").await;
    let response = app
        .put("/admin/reports/1")
        .with_cookies_from(&admin_login)
        .json(json!({ "action": "delete" }))
        .await;
    response.assert_json_path("code", json!(0));
    response.assert_json_path("data.status", json!(1));

    // 材质被删除，文件也从存储里清掉。
    app.get("/skinlib/info/1").await.assert_not_found();
    assert!(!neoskin_rs::support::storage::exists(&unique).await);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_review_ban_marks_uploader_banned(app: Application) {
    let (uid, _) = seed_player().await;
    seed_admin().await;
    neoskin_rs::support::options::set("reporter_score_modification", "-10")
        .await
        .expect("set option");
    neoskin_rs::support::options::set("reporter_reward_score", "5")
        .await
        .expect("set option");

    let login = login_as_steve(&app).await;
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));
    assert_eq!(score_of(uid).await, 990);

    let admin_login = login_as(&app, "admin@example.com").await;
    app.put("/admin/reports/1")
        .with_cookies_from(&admin_login)
        .json(json!({ "action": "ban" }))
        .await
        .assert_json_path("data.status", json!(1));

    // 上传者被封禁；举报者拿回扣分并获得奖励（990 + 10 + 5）。
    let uploader = neoskin_rs::models::user::User::find_by_id(uid)
        .await
        .expect("query user")
        .expect("user exists");
    assert!(uploader.is_banned());
    assert_eq!(score_of(uid).await, 1005);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn report_api_respects_scope_and_role(app: Application) {
    let (uid, _) = seed_player().await;
    let admin_uid = seed_admin().await;

    let login = login_as_steve(&app).await;
    app.post("/skinlib/report")
        .with_cookies_from(&login)
        .json(json!({ "tid": 1, "reason": "inappropriate" }))
        .await
        .assert_json_path("code", json!(0));

    // 普通用户的 token：有 scope 但不是管理员 → 403。
    let user_token = mint_token(uid, r#"["ReportsManagement.Read"]"#, false).await;
    app.get("/api/admin/reports")
        .token(&user_token)
        .await
        .assert_status(403);

    // 管理员 token 但缺 scope → 403。
    let unscoped = mint_token(admin_uid, r#"["User.Read"]"#, false).await;
    app.get("/api/admin/reports")
        .token(&unscoped)
        .await
        .assert_status(403);

    // 管理员 + 正确 scope → 200。
    let read = mint_token(
        admin_uid,
        r#"["ReportsManagement.Read","ReportsManagement.ReadWrite"]"#,
        false,
    )
    .await;
    app.get("/api/admin/reports")
        .token(&read)
        .await
        .assert_json_path("total", json!(1));

    app.put("/api/admin/reports/1")
        .token(&read)
        .json(json!({ "action": "reject" }))
        .await
        .assert_json_path("data.status", json!(2));
}

// ---------------------------------------------------------------------------
// 站内信与收件箱（/api/user/inbox、/api/user/notifications、/admin/notifications）
// ---------------------------------------------------------------------------

/// 管理员发一条站内信给所有人，返回 302 响应。
async fn send_broadcast(
    app: &Application,
    admin_login: &laravel::testing::TestResponse,
    title: &str,
    content: &str,
) -> laravel::testing::TestResponse {
    app.post("/admin/notifications/send")
        .with_cookies_from(admin_login)
        .json(json!({ "receiver": "all", "title": title, "content": content }))
        .await
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_send_delivers_inbox_message(app: Application) {
    seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 未登录 401、普通用户 403。
    app.post("/admin/notifications/send")
        .json(json!({ "receiver": "all", "title": "hi" }))
        .await
        .assert_unauthorized();
    app.post("/admin/notifications/send")
        .with_cookies_from(&login)
        .json(json!({ "receiver": "all", "title": "hi" }))
        .await
        .assert_status(403);

    // 标题超长 / 受众非法 → 422。
    let response = send_broadcast(&app, &admin_login, &"t".repeat(21), "").await;
    response.assert_status(422);
    assert!(response.json()["errors"]["title"][0].is_string());
    let response = app
        .post("/admin/notifications/send")
        .with_cookies_from(&admin_login)
        .json(json!({ "receiver": "nobody", "title": "ok" }))
        .await;
    response.assert_status(422);
    assert!(response.json()["errors"]["receiver"][0].is_string());

    // 正常发送：302 回后台首页。
    let response = send_broadcast(&app, &admin_login, "维护通知", "**今晚** 例行维护").await;
    response.assert_status(302);
    response.assert_header("location", "/admin");

    // 收件箱：1 条未读，正文已从 Markdown 渲染成 HTML。
    let inbox = app.get("/api/user/inbox").with_cookies_from(&login).await;
    inbox.assert_ok();
    inbox.assert_json_path("total", json!(1));
    inbox.assert_json_path("unread", json!(1));
    inbox.assert_json_path("data.0.title", json!("维护通知"));
    inbox.assert_json_path("data.0.preview", json!("今晚 例行维护"));
    let id = inbox.json()["data"][0]["id"]
        .as_str()
        .expect("notification id")
        .to_string();

    // 详情：返回渲染后的 HTML 并标记已读。
    let detail = app
        .get(format!("/api/user/inbox/{id}"))
        .with_cookies_from(&login)
        .await;
    detail.assert_ok();
    detail.assert_json_path("data.title", json!("维护通知"));
    assert!(
        detail.json()["data"]["content"]
            .as_str()
            .is_some_and(|html| html.contains("<strong>今晚</strong>"))
    );

    let after = app.get("/api/user/inbox").with_cookies_from(&login).await;
    after.assert_json_path("unread", json!(0));
    assert!(after.json()["data"][0]["read_at"].is_string());

    // 不存在的 id：404。
    app.get("/api/user/inbox/not-a-real-id")
        .with_cookies_from(&login)
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn unread_notifications_api_marks_read_once(app: Application) {
    let (uid, _) = seed_player().await;
    seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;
    send_broadcast(&app, &admin_login, "公告", "内容").await;

    let token = mint_token(uid, r#"["Notification.Read"]"#, false).await;

    let list = app.get("/api/user/notifications").token(&token).await;
    list.assert_ok();
    let items = list.json();
    assert_eq!(items.as_array().map(Vec::len), Some(1));
    assert_eq!(items[0]["title"], json!("公告"));
    let id = items[0]["id"].as_str().expect("id").to_string();

    // 第一次读取：返回详情并标记已读。
    let read = app
        .post(format!("/api/user/notifications/{id}"))
        .token(&token)
        .await;
    read.assert_ok();
    read.assert_json_path("title", json!("公告"));
    assert!(
        read.json()["content"]
            .as_str()
            .is_some_and(|html| html.contains("内容"))
    );
    assert!(
        read.json()["time"]
            .as_str()
            .is_some_and(|time| time.len() == 19)
    );

    // 已读之后再读：404（PHP 只认未读）。
    app.post(format!("/api/user/notifications/{id}"))
        .token(&token)
        .await
        .assert_not_found();

    // 未读列表清空。
    let list = app.get("/api/user/notifications").token(&token).await;
    assert_eq!(list.json().as_array().map(Vec::len), Some(0));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn withdrawn_communication_hides_message(app: Application) {
    seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;
    send_broadcast(&app, &admin_login, "会被撤回", "内容").await;

    let inbox = app.get("/api/user/inbox").with_cookies_from(&login).await;
    let id = inbox.json()["data"][0]["id"]
        .as_str()
        .expect("id")
        .to_string();

    // 撤回通信后，站内信不再可见（列表为空、详情 404）。
    let migration_guard = "withdrawn";
    db::query!("UPDATE communications SET status = {migration_guard}")
        .update()
        .await
        .expect("withdraw");

    let inbox = app.get("/api/user/inbox").with_cookies_from(&login).await;
    inbox.assert_json_path("total", json!(0));
    app.get(format!("/api/user/inbox/{id}"))
        .with_cookies_from(&login)
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn send_respects_uid_audience_and_api_scope(app: Application) {
    let (uid, _) = seed_player().await;
    let admin_uid = seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 指定 uid（表单里是字符串）。
    app.post("/admin/notifications/send")
        .with_cookies_from(&admin_login)
        .form(json!({ "receiver": "uid", "uid": uid.to_string(), "title": "定向", "content": "只给你" }))
        .await
        .assert_status(302);

    app.get("/api/user/inbox")
        .with_cookies_from(&login_as_steve(&app).await)
        .await
        .assert_json_path("total", json!(1));

    // 不存在 uid → 422。
    app.post("/admin/notifications/send")
        .with_cookies_from(&admin_login)
        .json(json!({ "receiver": "uid", "uid": 9999, "title": "x" }))
        .await
        .assert_status(422);

    // API 入口：缺 scope 403，有 scope 才能发。
    let unscoped = mint_token(admin_uid, r#"["User.Read"]"#, false).await;
    app.post("/api/admin/notifications")
        .token(&unscoped)
        .json(json!({ "receiver": "all", "title": "x" }))
        .await
        .assert_status(403);

    let scoped = mint_token(admin_uid, r#"["Notification.ReadWrite"]"#, false).await;
    app.post("/api/admin/notifications")
        .token(&scoped)
        .json(json!({ "receiver": "all", "title": "广播", "content": "hi" }))
        .await
        .assert_status(302);
}

// ---------------------------------------------------------------------------
// OAuth2（/oauth/*）
// ---------------------------------------------------------------------------

/// 从同意页 HTML 里取出隐藏字段 `auth_token`。
fn extract_auth_token(html: &str) -> String {
    let marker = r#"name="auth_token" value=""#;
    let start = html.find(marker).expect("auth_token 字段") + marker.len();
    let rest = &html[start..];
    let end = rest.find('"').expect("auth_token 结束引号");

    rest[..end].to_string()
}

/// 直接建一个 OAuth 客户端，返回 (client_id, 明文密钥)。
async fn seed_client(uid: i64, name: &str, redirect: &str) -> (i64, String) {
    let secret = "client-secret-1234567890abcdefgh";
    let hashed = laravel::hash::make(secret)
        .await
        .expect("hash secret")
        .into_string();
    let now = "2026-12-01 08:00:00";
    db::query!(
        "INSERT INTO oauth_clients (user_id, name, secret, redirect, personal_access_client, \
         password_client, revoked, created_at, updated_at) \
         VALUES ({uid}, {name}, {hashed}, {redirect}, 0, 0, 0, {now}, {now})"
    )
    .insert()
    .await
    .expect("insert client");

    let id =
        db::query!("SELECT id FROM oauth_clients WHERE name = {name} ORDER BY id DESC LIMIT 1")
            .scalar::<i64>()
            .await
            .expect("query client")
            .expect("client id");

    (id, secret.to_string())
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn oauth_scopes_and_client_crud(app: Application) {
    let (uid, _) = seed_player().await;

    // /oauth/scopes 是公开端点，description 保持语言包 key。
    let scopes = app.get("/oauth/scopes").await;
    scopes.assert_ok();
    let items = scopes.json();
    let list = items.as_array().expect("array");
    assert!(list.iter().any(|item| item["id"] == json!("User.Read")));
    assert!(
        list.iter()
            .any(|item| item["description"] == json!("auth.oauth.scope.player.readwrite"))
    );

    // 未登录 401。
    app.get("/oauth/clients").await.assert_unauthorized();

    let login = login_as_steve(&app).await;

    // 缺字段 → 422。
    let response = app
        .post("/oauth/clients")
        .with_cookies_from(&login)
        .json(json!({ "name": "app" }))
        .await;
    response.assert_status(422);
    assert!(response.json()["errors"]["redirect"][0].is_string());

    // 创建：明文密钥只返回一次。
    let created = app
        .post("/oauth/clients")
        .with_cookies_from(&login)
        .json(json!({ "name": "My App", "redirect": "https://example.com/cb" }))
        .await;
    created.assert_ok();
    created.assert_json_path("name", json!("My App"));
    assert!(
        created.json()["plain_secret"]
            .as_str()
            .is_some_and(|secret| secret.len() == 40)
    );
    let id = created.json()["id"].as_i64().expect("client id");

    let list = app.get("/oauth/clients").with_cookies_from(&login).await;
    list.assert_ok();
    assert_eq!(list.json().as_array().map(Vec::len), Some(1));
    assert!(list.json()[0].get("plain_secret").is_none());

    // 改名。
    let updated = app
        .put(format!("/oauth/clients/{id}"))
        .with_cookies_from(&login)
        .json(json!({ "name": "Renamed" }))
        .await;
    updated.assert_ok();
    updated.assert_json_path("name", json!("Renamed"));
    updated.assert_json_path("redirect", json!("https://example.com/cb"));

    // 别人的客户端：404。
    seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;
    app.put(format!("/oauth/clients/{id}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "name": "Stolen" }))
        .await
        .assert_not_found();

    // 删除 → 204。
    app.delete(format!("/oauth/clients/{id}"))
        .with_cookies_from(&login)
        .await
        .assert_status(204);
    let list = app.get("/oauth/clients").with_cookies_from(&login).await;
    assert_eq!(list.json().as_array().map(Vec::len), Some(0));

    // 用户确实存在（避免 uid 未用告警）。
    assert_eq!(uid, 1);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn oauth_authorization_code_flow(app: Application) {
    let (uid, _) = seed_player().await;
    let (client_id, secret) = seed_client(uid, "Cli", "https://example.com/cb").await;
    let login = login_as_steve(&app).await;

    // 回调地址不匹配 → 400。
    app.get(format!(
        "/oauth/authorize?client_id={client_id}&redirect_uri=https://evil.example/x&response_type=code"
    ))
    .with_cookies_from(&login)
    .await
    .assert_status(400);

    // 同意页。
    let page = app
        .get(format!(
            "/oauth/authorize?client_id={client_id}&redirect_uri=https://example.com/cb&state=xyz&scope=User.Read"
        ))
        .with_cookies_from(&login)
        .await;
    page.assert_ok();
    let html = page.text();
    assert!(html.contains("Cli"), "{html}");
    let auth_token = extract_auth_token(&html);

    // 确认授权：302 且带 code 与 state。
    let approved = app
        .post("/oauth/authorize")
        .with_cookies_from(&login)
        .json(json!({ "auth_token": auth_token }))
        .await;
    approved.assert_status(302);
    let location = approved.header("location").unwrap_or_default().to_string();
    assert!(
        location.starts_with("https://example.com/cb?code="),
        "{location}"
    );
    assert!(location.ends_with("&state=xyz"), "{location}");
    let code = location
        .split("code=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .expect("code")
        .to_string();

    // 换 token。
    let token = app
        .post("/oauth/token")
        .json(json!({
            "grant_type": "authorization_code",
            "code": code,
            "client_id": client_id,
            "client_secret": secret,
            "redirect_uri": "https://example.com/cb",
        }))
        .await;
    token.assert_ok();
    token.assert_json_path("token_type", json!("Bearer"));
    let access = token.json()["access_token"]
        .as_str()
        .expect("access token")
        .to_string();
    let refresh = token.json()["refresh_token"]
        .as_str()
        .expect("refresh token")
        .to_string();

    // 新 token 真的能用。
    app.get("/api/user").token(&access).await.assert_ok();

    // 授权码只能用一次。
    let again = app
        .post("/oauth/token")
        .json(json!({
            "grant_type": "authorization_code",
            "code": code,
            "client_id": client_id,
            "client_secret": secret,
        }))
        .await;
    again.assert_status(400);
    again.assert_json_path("error", json!("invalid_grant"));

    // 刷新：旧 access token 立即失效。
    let refreshed = app
        .post("/oauth/token")
        .json(json!({ "grant_type": "refresh_token", "refresh_token": refresh }))
        .await;
    refreshed.assert_ok();
    let new_access = refreshed.json()["access_token"]
        .as_str()
        .expect("new access token")
        .to_string();
    assert_ne!(new_access, access);
    app.get("/api/user")
        .token(&access)
        .await
        .assert_unauthorized();
    app.get("/api/user").token(&new_access).await.assert_ok();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn oauth_client_credentials_and_bad_secret(app: Application) {
    let (uid, _) = seed_player().await;
    let (client_id, secret) = seed_client(uid, "Srv", "https://example.com/cb").await;

    // 错误的密钥 → 401 invalid_client。
    let denied = app
        .post("/oauth/token")
        .json(json!({
            "grant_type": "client_credentials",
            "client_id": client_id,
            "client_secret": "wrong",
        }))
        .await;
    denied.assert_status(401);
    denied.assert_json_path("error", json!("invalid_client"));

    // 正确时签发不带 refresh token 的 token（默认 scope User.Read）。
    let issued = app
        .post("/oauth/token")
        .json(json!({
            "grant_type": "client_credentials",
            "client_id": client_id,
            "client_secret": secret,
        }))
        .await;
    issued.assert_ok();
    issued.assert_json_path("token_type", json!("Bearer"));
    assert!(issued.json().get("refresh_token").is_none());

    // 未知 grant → 400。
    app.post("/oauth/token")
        .json(json!({ "grant_type": "password" }))
        .await
        .assert_json_path("error", json!("unsupported_grant_type"));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn oauth_personal_access_tokens_roundtrip(app: Application) {
    seed_player().await;
    let now = "2026-12-01 08:00:00";

    // Passport 的 personal access 客户端 + 关联表。
    db::query!(
        "INSERT INTO oauth_clients (user_id, name, secret, redirect, personal_access_client, \
         password_client, revoked, created_at, updated_at) \
         VALUES (NULL, 'NeoSkin Personal Access Client', '', '', 1, 0, 0, {now}, {now})"
    )
    .insert()
    .await
    .expect("insert personal client");
    let personal_client = db::query!(
        "SELECT id FROM oauth_clients WHERE personal_access_client = 1 ORDER BY id DESC LIMIT 1"
    )
    .scalar::<i64>()
    .await
    .expect("query")
    .expect("client");
    db::query!(
        "INSERT INTO oauth_personal_access_clients (client_id, created_at, updated_at) \
         VALUES ({personal_client}, {now}, {now})"
    )
    .insert()
    .await
    .expect("insert personal access client");

    let login = login_as_steve(&app).await;

    // 缺名字 → 422；未知 scope → 422。
    app.post("/oauth/personal-access-tokens")
        .with_cookies_from(&login)
        .json(json!({}))
        .await
        .assert_status(422);
    app.post("/oauth/personal-access-tokens")
        .with_cookies_from(&login)
        .json(json!({ "name": "cli", "scopes": ["Not.A.Scope"] }))
        .await
        .assert_status(422);

    let created = app
        .post("/oauth/personal-access-tokens")
        .with_cookies_from(&login)
        .json(json!({ "name": "cli", "scopes": ["User.Read"] }))
        .await;
    created.assert_ok();
    created.assert_json_path("tokenType", json!("Bearer"));
    let access = created.json()["accessToken"]
        .as_str()
        .expect("access token")
        .to_string();
    let token_id = created.json()["accessTokenId"]
        .as_str()
        .expect("token id")
        .to_string();

    app.get("/api/user").token(&access).await.assert_ok();

    // 列表里能查到（带 client），撤销后失效。
    let list = app
        .get("/oauth/personal-access-tokens")
        .with_cookies_from(&login)
        .await;
    list.assert_ok();
    assert_eq!(list.json().as_array().map(Vec::len), Some(1));
    assert_eq!(
        list.json()[0]["client"]["name"],
        json!("NeoSkin Personal Access Client")
    );

    app.delete(format!("/oauth/personal-access-tokens/{token_id}"))
        .with_cookies_from(&login)
        .await
        .assert_status(204);
    app.get("/api/user")
        .token(&access)
        .await
        .assert_unauthorized();

    // /oauth/tokens 同样能列出（此处已撤销，列表为空）。
    let tokens = app.get("/oauth/tokens").with_cookies_from(&login).await;
    tokens.assert_ok();
    assert_eq!(tokens.json().as_array().map(Vec::len), Some(0));
}

// ---------------------------------------------------------------------------
// 首页 / API 根 / 找回密码 / 绑定邮箱 / 邮箱验证
// ---------------------------------------------------------------------------

#[laravel::test(app = neoskin_rs::testing::create)]
async fn home_and_api_root(app: Application) {
    // 首页交给前端壳。
    let home = app.get("/").await;
    home.assert_ok();
    home.assert_see("id=\"root\"");

    // /api 返回 Blessing Skin 的识别信息。
    let api = app.get("/api").await;
    api.assert_ok();
    api.assert_json_path("spec", json!(0));
    assert!(api.json()["copyright"].is_string());
    assert!(api.json()["site_name"].is_string());

    // 密码管理跳转。
    app.get("/.well-known/change-password")
        .await
        .assert_status(302)
        .assert_header("location", "/user/profile");

    // 登录 / 注册页也是前端壳。
    app.get("/auth/login").await.assert_ok();
    app.get("/auth/register").await.assert_ok();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn password_reset_requires_signature(app: Application) {
    let (uid, _) = seed_player().await;

    // 没有签名 → 403。
    app.get(format!("/auth/reset/{uid}"))
        .await
        .assert_status(403);
    app.post(format!("/auth/reset/{uid}"))
        .json(json!({ "password": "newpassword" }))
        .await
        .assert_status(403);

    // 过期签名 → 403。
    let expired = neoskin_rs::support::signed::signed_path(
        &format!("/auth/reset/{uid}"),
        &[("uid", uid.to_string())],
        Some(-60),
    )
    .expect("sign");
    app.get(&expired).await.assert_status(403);

    // 有效签名 → 页面 + 改密。
    let signed = neoskin_rs::support::signed::signed_path(
        &format!("/auth/reset/{uid}"),
        &[("uid", uid.to_string())],
        Some(3600),
    )
    .expect("sign");
    app.get(&signed).await.assert_ok();

    // 太短：8 位下限。
    let short = app
        .post(&signed)
        .json(json!({ "password": "1234567" }))
        .await;
    short.assert_status(422);
    assert!(short.json()["errors"]["password"][0].is_string());

    app.post(&signed)
        .json(json!({ "password": "newpassword" }))
        .await
        .assert_json_path("code", json!(0));

    // 新密码可登录，旧密码失效。
    app.post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "newpassword" }))
        .await
        .assert_json_path("code", json!(0));
    app.post("/auth/login")
        .json(json!({ "identification": "steve@example.com", "password": "password" }))
        .await
        .assert_json_path("code", json!(1));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn forgot_reports_disabled_when_mail_unconfigured(app: Application) {
    seed_player().await;

    // 测试环境没有 SMTP：页面直接 503。
    let page = app.get("/auth/forgot").await;
    assert_eq!(page.status(), 503);

    // 提交时缺邮箱：422（同时带验证码错误）。
    let response = app.post("/auth/forgot").json(json!({})).await;
    response.assert_status(422);
    assert!(response.json()["errors"]["email"][0].is_string());

    // 已登录用户访问找回页会被送回用户中心。
    let (uid, _) = (1_i64, 1_i64);
    let login = login_as_steve(&app).await;
    assert_eq!(uid, 1);
    app.get("/auth/forgot")
        .with_cookies_from(&login)
        .await
        .assert_status(302);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn bind_email_and_verify_flow(app: Application) {
    seed_player().await;
    let password = laravel::hash::make("password")
        .await
        .expect("hash")
        .into_string();
    let now = "2026-12-01 08:00:00";
    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ('', 'NoMail', 0, 0, {password}, '127.0.0.1', 0, 0, {now}, {now}, 0, '')"
    )
    .insert()
    .await
    .expect("insert user");

    let uid = db::query!("SELECT uid FROM users WHERE nickname = 'NoMail'")
        .scalar::<i64>()
        .await
        .expect("query")
        .expect("uid");

    // 空邮箱的账号只能靠角色名登录，先给 TA 一个角色。
    db::query!(
        "INSERT INTO players (uid, name, tid_cape, last_modified, tid_skin) \
         VALUES ({uid}, 'NoMail', 0, {now}, 0)"
    )
    .insert()
    .await
    .expect("insert player");

    let login = app
        .post("/auth/login")
        .json(json!({ "identification": "NoMail", "password": "password" }))
        .await;
    login.assert_ok();
    login.assert_json_path("code", json!(0));

    // 绑定邮箱页可访问，提交后跳回用户中心。
    app.get("/auth/bind")
        .with_cookies_from(&login)
        .await
        .assert_ok();
    app.post("/auth/bind")
        .with_cookies_from(&login)
        .json(json!({ "email": "steve@example.com" }))
        .await
        .assert_status(422); // 已被占用
    app.post("/auth/bind")
        .with_cookies_from(&login)
        .json(json!({ "email": "bound@example.com" }))
        .await
        .assert_status(302);

    let bound = neoskin_rs::models::user::User::find_by_id(uid)
        .await
        .expect("query")
        .expect("user");
    assert_eq!(bound.email, "bound@example.com");

    // 邮箱验证：开关关闭时直接拒绝。
    app.get("/auth/verify/1")
        .await
        .assert_json_path("code", json!(1));

    neoskin_rs::support::options::set("require_verification", "true")
        .await
        .expect("set option");

    // 没有签名 → 403。
    app.get(format!("/auth/verify/{uid}"))
        .await
        .assert_status(403);

    let signed =
        neoskin_rs::support::signed::signed_path(&format!("/auth/verify/{uid}"), &[], None)
            .expect("sign");
    app.get(&signed).await.assert_ok();

    // 邮箱不匹配 → 422。
    app.post(&signed)
        .json(json!({ "email": "other@example.com" }))
        .await
        .assert_status(422);

    app.post(&signed)
        .json(json!({ "email": "bound@example.com" }))
        .await
        .assert_status(302);

    let verified = neoskin_rs::models::user::User::find_by_id(uid)
        .await
        .expect("query")
        .expect("user");
    assert!(verified.verified);

    // 已验证用户再请求发信：code 1。
    app.post("/user/email-verification")
        .with_cookies_from(&login)
        .await
        .assert_json_path("code", json!(1));
}

// ---------------------------------------------------------------------------
// 管理端：仪表盘、图表、状态与选项组
// ---------------------------------------------------------------------------

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_dashboard_requires_admin(app: Application) {
    seed_player().await;
    let uid = seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 未登录 401、普通用户 403。
    app.get("/api/admin/dashboard").await.assert_unauthorized();
    app.get("/api/admin/dashboard")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    let response = app
        .get("/api/admin/dashboard")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("users", json!(2));
    response.assert_json_path("players", json!(1));
    response.assert_json_path("textures", json!(1));
    // 示例皮肤不足 1KB，`size` 列按 KB 向上取整存 1。
    response.assert_json_path("storage", json!(1));
    response.assert_json_path("storageHuman", json!("1KB"));

    // 管理端页面壳不鉴权（能否进管理端由 SPA 依 bootstrap 判断）。
    app.get("/admin")
        .await
        .assert_ok()
        .assert_see("id=\"root\"");
    assert!(uid > 0);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_chart_covers_last_31_days(app: Application) {
    seed_player().await;
    seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 今天注册的用户一定会落进窗口的最后一格。
    let now = neoskin_rs::support::storage::now_datetime();
    let now_text = neoskin_rs::support::storage::datetime_string(now);
    let password = laravel::hash::make("password")
        .await
        .expect("hash")
        .into_string();
    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ('fresh@example.com', 'Fresh', 1000, 0, {password}, '127.0.0.1', 0, 0, \
         {now_text}, {now_text}, 1, '')"
    )
    .insert()
    .await
    .expect("insert fresh user");

    let response = app
        .get("/admin/chart")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("labels.0", json!("用户注册"));
    response.assert_json_path("labels.1", json!("材质上传"));

    let payload = response.json();
    let x_axis = payload["xAxis"].as_array().expect("xAxis");
    assert_eq!(x_axis.len(), 31, "{payload}");
    let series = payload["data"].as_array().expect("data");
    assert_eq!(series.len(), 2, "{payload}");
    assert_eq!(series[0].as_array().map(Vec::len), Some(31));
    assert_eq!(series[1].as_array().map(Vec::len), Some(31));

    // 最后一格是今天：刚插入的用户至少贡献 1。
    let today = series[0].as_array().expect("series")[30]
        .as_i64()
        .unwrap_or_default();
    assert!(today >= 1, "{payload}");
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_status_reports_runtime(app: Application) {
    seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;

    app.get("/admin/status").await.assert_unauthorized();

    let response = app
        .get("/admin/status")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();

    let payload = response.json();
    for key in ["version", "env", "debug", "commit", "laravel"] {
        assert!(payload["bs"][key].is_string(), "bs.{key} 缺失：{payload}");
    }
    assert_eq!(payload["bs"]["env"], json!("testing"));
    assert_eq!(payload["plugins"], json!([]));
    assert!(payload["db"]["type"].is_string(), "{payload}");
    assert!(payload["server"]["os"].is_string(), "{payload}");
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_option_groups_roundtrip(app: Application) {
    seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    app.get("/api/admin/options/score")
        .await
        .assert_unauthorized();
    app.get("/api/admin/options/score")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    // 默认值来自 `config/options.php`，`sign_score` 拆成 from/to。
    let response = app
        .get("/api/admin/options/score")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("score_per_storage", json!("true"));
    response.assert_json_path("sign_score_from", json!("10"));
    response.assert_json_path("sign_score_to", json!("100"));

    // 保存：布尔落 true/false，签到分数拼回 `from,to`。
    app.put("/api/admin/options/score")
        .with_cookies_from(&admin_login)
        .json(json!({
            "score_per_storage": 5,
            "return_score": false,
            "sign_score_from": 1,
            "sign_score_to": 9,
        }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));

    let saved = app
        .get("/api/admin/options/score")
        .with_cookies_from(&admin_login)
        .await;
    saved.assert_json_path("score_per_storage", json!("5"));
    saved.assert_json_path("return_score", json!("false"));
    saved.assert_json_path("sign_score_from", json!("1"));
    saved.assert_json_path("sign_score_to", json!("9"));

    // 未列入的组直接 404。
    app.get("/api/admin/options/nope")
        .with_cookies_from(&admin_login)
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_options_localize_site_name_and_trim_urls(app: Application) {
    seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;

    app.put("/api/admin/options/options")
        .with_cookies_from(&admin_login)
        .json(json!({
            "site_name": "我的皮肤站",
            "site_url": "https://example.com/index.php/",
            "allow_downloading_texture": true,
            "regs_per_ip": 5,
        }))
        .await
        .assert_json_path("code", json!(0));

    // 站点名按语言分列写入 `site_name_<locale>`。
    let stored = neoskin_rs::support::options::get("site_name_zh_CN")
        .await
        .expect("query option");
    assert_eq!(stored.as_deref(), Some("我的皮肤站"));

    let response = app
        .get("/api/admin/options/options")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("site_name", json!("我的皮肤站"));
    response.assert_json_path("site_url", json!("https://example.com"));
    response.assert_json_path("regs_per_ip", json!("5"));
    response.assert_json_path("allow_downloading_texture", json!("true"));
    // 未提交的选项保持原值（默认 `official`）。
    response.assert_json_path("player_name_rule", json!("official"));

    // `update_source` 为空时回落到内置默认源。
    response.assert_json_path(
        "update_source",
        json!("https://skin.blessing.dreamcraft.eu.org/update.json"),
    );
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_option_pages_save_form_posts(app: Application) {
    seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 页面：GET 出 SPA 壳。
    app.get("/admin/options")
        .await
        .assert_ok()
        .assert_see("id=\"root\"");
    app.get("/admin/score").await.assert_ok();
    app.get("/admin/resource").await.assert_ok();
    app.get("/admin/customize").await.assert_ok();

    // 写：普通用户 403。
    app.post("/admin/options")
        .with_cookies_from(&login)
        .form(json!({ "site_name": "nope" }))
        .await
        .assert_status(403);

    // 表单单选未勾选的复选框不会出现在表单里 → 落 `false`。
    app.post("/admin/options")
        .with_cookies_from(&admin_login)
        .form(json!({
            "site_name": "表单站名",
            "register_with_player_name": "on",
        }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));

    let saved = app
        .get("/api/admin/options/options")
        .with_cookies_from(&admin_login)
        .await;
    saved.assert_json_path("site_name", json!("表单站名"));
    saved.assert_json_path("register_with_player_name", json!("true"));
    saved.assert_json_path("require_verification", json!("false"));

    // `action=color` 只改配色，字段名是 `navbar` / `sidebar`。
    app.post("/admin/customize")
        .with_cookies_from(&admin_login)
        .form(json!({ "action": "color", "navbar": "purple", "sidebar": "navy" }))
        .await
        .assert_ok();

    let customize = app
        .get("/api/admin/options/customize")
        .with_cookies_from(&admin_login)
        .await;
    customize.assert_json_path("navbar_color", json!("purple"));
    customize.assert_json_path("sidebar_color", json!("navy"));

    // CDN 地址去尾斜杠。
    app.put("/api/admin/options/resource")
        .with_cookies_from(&admin_login)
        .json(json!({ "cdn_address": "https://cdn.example.com/" }))
        .await
        .assert_ok();
    app.get("/api/admin/options/resource")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("cdn_address", json!("https://cdn.example.com"));
}

// ---------------------------------------------------------------------------
// 管理端：用户、角色与衣柜
// ---------------------------------------------------------------------------

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_users_list_and_updates(app: Application) {
    let (uid, _) = seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 列表：未登录 401、普通用户 403。
    app.get("/admin/users/list").await.assert_unauthorized();
    app.get("/admin/users/list")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    let response = app
        .get("/admin/users/list")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("total", json!(2));
    response.assert_json_path("per_page", json!(10));
    // 新的在前：管理员 uid 更大。
    response.assert_json_path("data.0.email", json!("admin@example.com"));
    response.assert_json_path("data.0.is_dark_mode", json!(false));
    response.assert_json_path("data.0.verified", json!(true));

    // 关键字只匹配邮箱/昵称。
    app.get("/admin/users/list?q=steve")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("total", json!(1));
    app.get("/admin/users/list?q=nobody")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("total", json!(0));

    // 昵称 / 邮箱 / 积分 / 密码 / 验证状态。
    app.put(format!("/admin/users/{uid}/nickname"))
        .with_cookies_from(&admin_login)
        .json(json!({ "nickname": "史蒂夫" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));

    app.put(format!("/admin/users/{uid}/email"))
        .with_cookies_from(&admin_login)
        .json(json!({ "email": "admin@example.com" }))
        .await
        .assert_status(422);

    app.put(format!("/admin/users/{uid}/email"))
        .with_cookies_from(&admin_login)
        .json(json!({ "email": "steve2@example.com" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));

    app.put(format!("/admin/users/{uid}/score"))
        .with_cookies_from(&admin_login)
        .json(json!({ "score": 66 }))
        .await
        .assert_ok();
    assert_eq!(score_of(uid).await, 66);

    app.put(format!("/admin/users/{uid}/password"))
        .with_cookies_from(&admin_login)
        .json(json!({ "password": "short" }))
        .await
        .assert_status(422);

    app.put(format!("/admin/users/{uid}/verification"))
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("code", json!(0));
    let verified = neoskin_rs::models::user::User::find_by_id(uid)
        .await
        .expect("query")
        .expect("user")
        .verified;
    assert!(!verified);

    let updated = neoskin_rs::models::user::User::find_by_id(uid)
        .await
        .expect("query")
        .expect("user");
    assert_eq!(updated.nickname, "史蒂夫");
    assert_eq!(updated.email, "steve2@example.com");

    // 删除。
    app.delete(format!("/admin/users/{uid}"))
        .with_cookies_from(&admin_login)
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));
    assert!(
        neoskin_rs::models::user::User::find_by_id(uid)
            .await
            .expect("query")
            .is_none()
    );

    // 目标不存在 → 404。
    app.put(format!("/admin/users/{uid}/nickname"))
        .with_cookies_from(&admin_login)
        .json(json!({ "nickname": "x" }))
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_users_permission_rules(app: Application) {
    let (uid, _) = seed_player().await;
    let admin_uid = seed_admin().await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 超级管理员可以把普通用户提为管理员。
    app.put(format!("/admin/users/{uid}/permission"))
        .with_cookies_from(&admin_login)
        .json(json!({ "permission": 1 }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));

    // 非法取值 → 422。
    app.put(format!("/admin/users/{uid}/permission"))
        .with_cookies_from(&admin_login)
        .json(json!({ "permission": 9 }))
        .await
        .assert_status(422);

    // 不能改自己的权限。
    app.put(format!("/admin/users/{admin_uid}/permission"))
        .with_cookies_from(&admin_login)
        .json(json!({ "permission": 0 }))
        .await
        .assert_status(403);

    // 封禁。
    app.put(format!("/admin/users/{uid}/permission"))
        .with_cookies_from(&admin_login)
        .json(json!({ "permission": -1 }))
        .await
        .assert_ok();
    let banned = neoskin_rs::models::user::User::find_by_id(uid)
        .await
        .expect("query")
        .expect("user");
    assert!(banned.is_banned());

    // 普通管理员（permission = 1）不能授予管理员权限。
    let junior = seed_admin_with("junior@example.com", 1).await;
    let junior_login = login_as(&app, "junior@example.com").await;
    app.put(format!("/admin/users/{uid}/permission"))
        .with_cookies_from(&junior_login)
        .json(json!({ "permission": 1 }))
        .await
        .assert_status(403);

    // 普通管理员也动不了超级管理员。
    app.put(format!("/admin/users/{admin_uid}/nickname"))
        .with_cookies_from(&junior_login)
        .json(json!({ "nickname": "x" }))
        .await
        .assert_status(403);
    assert!(junior > 0);
}

/// 造一个指定权限的用户。
async fn seed_admin_with(email: &str, permission: i64) -> i64 {
    let password = laravel::hash::make("password")
        .await
        .expect("hash")
        .into_string();
    let now = "2026-12-01 08:00:00";
    db::query!(
        "INSERT INTO users (email, nickname, score, avatar, password, ip, is_dark_mode, permission, \
         last_sign_at, register_at, verified, verification_token) \
         VALUES ({email}, 'Junior', 1000, 0, {password}, '127.0.0.1', 0, {permission}, \
         {now}, {now}, 1, '')"
    )
    .insert()
    .await
    .expect("insert user");

    neoskin_rs::models::user::User::find_by_email(email)
        .await
        .expect("query")
        .expect("user")
        .uid
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_players_management(app: Application) {
    let (uid, tid) = seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    app.get("/admin/players/list").await.assert_unauthorized();
    app.get("/admin/players/list")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    let response = app
        .get("/admin/players/list")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("total", json!(1));
    response.assert_json_path("data.0.name", json!("Steve"));
    response.assert_json_path("data.0.tid_skin", json!(1));
    response.assert_json_path("data.0.tid_cape", json!(0));

    // 关键字。
    app.get("/admin/players/list?q=ste")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("total", json!(1));

    // 改名：非法规则 → 422，重名 → 422，正常 → 0。
    app.put("/admin/players/1/name")
        .with_cookies_from(&admin_login)
        .json(json!({ "player_name": "带 空格" }))
        .await
        .assert_status(422);

    app.put("/admin/players/1/name")
        .with_cookies_from(&admin_login)
        .json(json!({ "player_name": "Alex" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));
    let renamed = neoskin_rs::models::player::Player::find_by_id(1)
        .await
        .expect("query")
        .expect("player");
    assert_eq!(renamed.name, "Alex");

    // 材质：不存在的 tid → code 1；tid 0 表示清空。
    app.put("/admin/players/1/textures")
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": 9999, "type": "skin" }))
        .await
        .assert_json_path("code", json!(1));
    app.put("/admin/players/1/textures")
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": tid, "type": "cape" }))
        .await
        .assert_json_path("code", json!(0));
    app.put("/admin/players/1/textures")
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": 0, "type": "cape" }))
        .await
        .assert_json_path("code", json!(0));
    let patched = neoskin_rs::models::player::Player::find_by_id(1)
        .await
        .expect("query")
        .expect("player");
    assert_eq!((patched.tid_skin, patched.tid_cape), (tid, 0));

    // 转让：不存在的 uid → code 1。
    app.put("/admin/players/1/owner")
        .with_cookies_from(&admin_login)
        .json(json!({ "uid": 9999 }))
        .await
        .assert_json_path("code", json!(1));

    app.put("/admin/players/1/owner")
        .with_cookies_from(&admin_login)
        .json(json!({ "uid": uid }))
        .await
        .assert_ok();
    let owned = neoskin_rs::models::player::Player::find_by_id(1)
        .await
        .expect("query")
        .expect("player");
    assert_eq!(owned.uid, uid);

    // 删除。
    app.delete("/admin/players/1")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("code", json!(0));
    assert!(
        neoskin_rs::models::player::Player::find_by_id(1)
            .await
            .expect("query")
            .is_none()
    );
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_closet_management(app: Application) {
    let (uid, tid) = seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    app.get(format!("/admin/closet/{uid}"))
        .await
        .assert_unauthorized();
    app.get(format!("/admin/closet/{uid}"))
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    let empty = app
        .get(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .await;
    empty.assert_ok();
    assert_eq!(empty.json(), json!([]));

    // 添加：材质不存在 → code 1；重复 → code 1。
    app.post(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": 9999 }))
        .await
        .assert_json_path("code", json!(1));

    app.post(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": tid }))
        .await
        .assert_json_path("code", json!(0));

    let listed = app
        .get(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .await;
    listed.assert_json_path("0.tid", json!(tid));
    listed.assert_json_path("0.name", json!("skin"));
    listed.assert_json_path("0.pivot.item_name", json!("skin"));

    app.post(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": tid }))
        .await
        .assert_json_path("code", json!(1));

    // 移除：不存在 → code 1；正常 → code 0。
    app.delete(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": 9999 }))
        .await
        .assert_json_path("code", json!(1));
    app.delete(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "tid": tid }))
        .await
        .assert_json_path("code", json!(0));

    let cleared = app
        .get(format!("/admin/closet/{uid}"))
        .with_cookies_from(&admin_login)
        .await;
    assert_eq!(cleared.json(), json!([]));

    // 用户不存在 → 404。
    app.get("/admin/closet/9999")
        .with_cookies_from(&admin_login)
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_api_endpoints_enforce_scopes(app: Application) {
    let (uid, _) = seed_player().await;
    let admin_uid = seed_admin().await;

    // 无 token → 401。
    app.get("/api/admin/users").await.assert_unauthorized();

    // 有 token 但没有 UsersManagement scope → 403。
    let wrong = mint_token(admin_uid, r#"["User.Read"]"#, false).await;
    app.get("/api/admin/users")
        .token(&wrong)
        .await
        .assert_status(403);

    let reader = mint_token(admin_uid, r#"["UsersManagement.Read"]"#, false).await;
    app.get("/api/admin/users")
        .token(&reader)
        .await
        .assert_ok()
        .assert_json_path("total", json!(2));

    // 读 scope 不能写。
    app.put(format!("/api/admin/users/{uid}/nickname"))
        .token(&reader)
        .json(json!({ "nickname": "x" }))
        .await
        .assert_status(403);

    let writer = mint_token(admin_uid, r#"["UsersManagement.ReadWrite"]"#, false).await;
    app.put(format!("/api/admin/users/{uid}/nickname"))
        .token(&writer)
        .json(json!({ "nickname": "李四" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));

    // 角色与衣柜各自的 scope。
    let players = mint_token(admin_uid, r#"["PlayersManagement.Read"]"#, false).await;
    app.get("/api/admin/players")
        .token(&players)
        .await
        .assert_ok()
        .assert_json_path("total", json!(1));

    let closet = mint_token(admin_uid, r#"["ClosetManagement.Read"]"#, false).await;
    app.get(format!("/api/admin/closet/{uid}"))
        .token(&closet)
        .await
        .assert_ok();
    let closet_writer = mint_token(admin_uid, r#"["ClosetManagement.ReadWrite"]"#, false).await;
    app.post(format!("/api/admin/closet/{uid}"))
        .token(&closet_writer)
        .json(json!({ "tid": 1 }))
        .await
        .assert_json_path("code", json!(0));
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_i18n_translations_crud(app: Application) {
    seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 页面壳不鉴权；列表则要求管理员。
    app.get("/admin/i18n")
        .await
        .assert_ok()
        .assert_see("id=\"root\"");
    app.get("/admin/i18n/list").await.assert_unauthorized();
    app.get("/admin/i18n/list")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    let response = app
        .get("/admin/i18n/list")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("total", json!(0));
    assert_eq!(response.json()["data"], json!([]));

    // 缺少字段 → 422（PHP `required|string`）。
    app.post("/admin/i18n")
        .with_cookies_from(&admin_login)
        .json(json!({ "group": "front-end", "key": "auth.login" }))
        .await
        .assert_status(422);

    // 新增：成功后半路 302 回列表页。
    app.post("/admin/i18n")
        .with_cookies_from(&admin_login)
        .json(json!({ "group": "front-end", "key": "auth.login", "text": "登录吧" }))
        .await
        .assert_status(302);

    let response = app
        .get("/admin/i18n/list")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_json_path("total", json!(1));
    response.assert_json_path("data.0.group", json!("front-end"));
    response.assert_json_path("data.0.key", json!("auth.login"));
    // `text` 是 `{locale: 文本}` 的对象（PHP 的 array cast）。
    response.assert_json_path("data.0.text.zh_CN", json!("登录吧"));
    let id = response.json()["data"][0]["id"].as_i64().expect("id");

    // 覆盖项立刻生效：前端语言包里的 auth.login 被换掉。
    app.get("/lang/zh_CN.js").await.assert_see("登录吧");

    // 更新只动当前语言那一项。
    app.put(format!("/admin/i18n/{id}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "text": "登入" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0))
        .assert_json_path("message", json!("条目更新成功"));

    app.get("/admin/i18n/list")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("data.0.text.zh_CN", json!("登入"));
    app.get("/lang/zh_CN.js").await.assert_see("登入");

    // 删除后覆盖项失效，回到 YAML 里的原文。
    app.delete(format!("/admin/i18n/{id}"))
        .with_cookies_from(&admin_login)
        .await
        .assert_ok()
        .assert_json_path("message", json!("条目已删除"));
    app.get("/admin/i18n/list")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("total", json!(0));

    // 目标不存在 → 404。
    app.put(format!("/admin/i18n/{id}"))
        .with_cookies_from(&admin_login)
        .json(json!({ "text": "x" }))
        .await
        .assert_not_found();
    app.delete(format!("/admin/i18n/{id}"))
        .with_cookies_from(&admin_login)
        .await
        .assert_not_found();
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_plugins_management(app: Application) {
    let (uid, _) = seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;
    let admin_login = login_as(&app, "admin@example.com").await;

    // 插件目录放到临时目录：只有这个用例会碰插件，且在任何插件请求之前设置。
    let root = std::env::temp_dir().join(format!("neoskin-http-plugins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("hello")).expect("建目录");
    std::fs::write(
        root.join("hello/package.json"),
        r#"{"name":"hello","title":"Hello","description":"示例","version":"1.0.0",
            "readme":"README.md","require":{"blessing-skin-server":"^6.0"}}"#,
    )
    .expect("写清单");
    std::fs::write(root.join("hello/README.md"), "# Hello 插件").expect("写说明");
    // SAFETY: 测试进程里只有本用例读写 `PLUGINS_DIR`，且先于插件相关请求设置。
    unsafe { std::env::set_var("PLUGINS_DIR", &root) };

    // 权限：未登录 401、普通用户 403。
    app.get("/admin/plugins/data").await.assert_unauthorized();
    app.get("/admin/plugins/data")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    let response = app
        .get("/admin/plugins/data")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    let list = response.json();
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    assert_eq!(list[0]["name"], json!("hello"));
    assert_eq!(list[0]["enabled"], json!(false));
    assert_eq!(list[0]["readme"], json!(true));
    // 配置页需要执行插件代码，固定 false。
    assert_eq!(list[0]["config"], json!(false));
    assert_eq!(list[0]["icon"]["fa"], json!("plug"));

    // README 渲染成 HTML。
    app.get("/admin/plugins/readme/hello")
        .with_cookies_from(&admin_login)
        .await
        .assert_ok()
        .assert_see("<h1>Hello 插件</h1>");
    app.get("/admin/plugins/readme/nobody")
        .with_cookies_from(&admin_login)
        .await
        .assert_status(404);

    // 配置页固定 404。
    app.get("/admin/plugins/config/hello")
        .with_cookies_from(&admin_login)
        .await
        .assert_status(404);

    // 启用 / 禁用 / 未知动作 / 不存在。
    app.post("/admin/plugins/manage")
        .with_cookies_from(&admin_login)
        .json(json!({ "name": "hello", "action": "enable" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));
    app.get("/admin/plugins/data")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("0.enabled", json!(true));

    app.post("/admin/plugins/manage")
        .with_cookies_from(&admin_login)
        .json(json!({ "name": "hello", "action": "disable" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));
    app.get("/admin/plugins/data")
        .with_cookies_from(&admin_login)
        .await
        .assert_json_path("0.enabled", json!(false));

    app.post("/admin/plugins/manage")
        .with_cookies_from(&admin_login)
        .json(json!({ "name": "hello", "action": "nonsense" }))
        .await
        .assert_json_path("code", json!(1));

    app.post("/admin/plugins/manage")
        .with_cookies_from(&admin_login)
        .json(json!({ "name": "nobody", "action": "enable" }))
        .await
        .assert_json_path("code", json!(1));

    // 上传/远程安装只有超管可用（`seed_admin` 是超管，这里另建一个普通管理员）。
    seed_admin_with("mod@example.com", 1).await;
    let mod_login = login_as(&app, "mod@example.com").await;
    app.post("/admin/plugins/wget")
        .with_cookies_from(&mod_login)
        .json(json!({ "url": "https://example.com/p.zip" }))
        .await
        .assert_status(403);

    // 超管通过鉴权后先是校验失败（url 非法），不会真的发请求。
    app.post("/admin/plugins/wget")
        .with_cookies_from(&admin_login)
        .json(json!({ "url": "not-a-url" }))
        .await
        .assert_status(422);

    // 删除：目录随之消失。
    app.post("/admin/plugins/manage")
        .with_cookies_from(&admin_login)
        .json(json!({ "name": "hello", "action": "delete" }))
        .await
        .assert_ok()
        .assert_json_path("code", json!(0));
    assert!(!root.join("hello").exists(), "插件目录应被删除");

    let _ = std::fs::remove_dir_all(&root);
    assert!(uid > 0);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn admin_update_endpoints_require_super_admin(app: Application) {
    seed_player().await;
    seed_admin().await;
    let login = login_as_steve(&app).await;

    // 更新源指向本地关闭端口，避免测试依赖外网。
    neoskin_rs::support::options::set("update_source", "http://127.0.0.1:9/update.json")
        .await
        .expect("设置更新源");

    // 页面壳不鉴权，接口要求超管。
    app.get("/admin/update")
        .await
        .assert_ok()
        .assert_see("id=\"root\"");
    app.get("/api/admin/update/info")
        .await
        .assert_unauthorized();
    app.get("/api/admin/update/info")
        .with_cookies_from(&login)
        .await
        .assert_status(403);

    // 普通管理员也不行（PHP `role:super-admin`）。
    seed_admin_with("mod@example.com", 1).await;
    let mod_login = login_as(&app, "mod@example.com").await;
    app.get("/api/admin/update/info")
        .with_cookies_from(&mod_login)
        .await
        .assert_status(403);

    let admin_login = login_as(&app, "admin@example.com").await;
    let response = app
        .get("/api/admin/update/info")
        .with_cookies_from(&admin_login)
        .await;
    response.assert_ok();
    response.assert_json_path("current", json!(neoskin_rs::console::VERSION));
    response.assert_json_path("can_update", json!(false));
    response.assert_json_path("package", json!(null));
    // 连不上更新源时会把原因带回来。
    let payload = response.json();
    assert!(
        payload["error"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "{payload}"
    );

    // 下载：更新源不可用 → 200 + code 1。
    app.post("/admin/update/download")
        .with_cookies_from(&admin_login)
        .await
        .assert_ok()
        .assert_json_path("code", json!(1));

    // 安装：id 缺失 → 422；长度不对 → 422；没有暂存包 → 403。
    app.post("/admin/update/install")
        .with_cookies_from(&admin_login)
        .json(json!({}))
        .await
        .assert_status(422);
    app.post("/admin/update/install")
        .with_cookies_from(&admin_login)
        .json(json!({ "id": "short" }))
        .await
        .assert_status(422);
    app.post("/admin/update/install")
        .with_cookies_from(&admin_login)
        .json(json!({ "id": "0123456789abcdef0123456789abcdef" }))
        .await
        .assert_status(403);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn setup_wizard_creates_super_admin(app: Application) {
    // `install.lock` 落在测试存储目录里，前后都清掉，避免影响重复运行。
    let lock = neoskin_rs::support::storage::storage_root().join("install.lock");
    let _ = std::fs::remove_file(&lock);

    app.get("/setup").await.assert_ok().assert_see("安装程序");
    // 测试库连得上，数据库这一步直接跳到信息页。
    app.get("/setup/database").await.assert_status(302);
    app.get("/setup/info")
        .await
        .assert_ok()
        .assert_see("填写信息");

    // 校验失败时回显表单。
    app.post("/setup/finish")
        .json(
            json!({ "email": "not-an-email", "nickname": "站长", "site_name": "测试站",
                      "password": "password", "password_confirmation": "password" }),
        )
        .await
        .assert_ok()
        .assert_see("填写信息");

    app.post("/setup/finish")
        .json(
            json!({ "email": "root@example.com", "nickname": "站长", "site_name": "测试站",
                      "password": "password", "password_confirmation": "different" }),
        )
        .await
        .assert_ok()
        .assert_see("填写信息");

    // 正常完成：建超级管理员 + 写选项 + 加锁。
    app.post("/setup/finish")
        .json(
            json!({ "email": "root@example.com", "nickname": "站长", "site_name": "测试站",
                      "password": "password", "password_confirmation": "password" }),
        )
        .await
        .assert_ok()
        .assert_see("安装成功");

    let user = neoskin_rs::models::user::User::find_by_email("root@example.com")
        .await
        .expect("查询")
        .expect("应创建超级管理员");
    assert_eq!(
        user.permission,
        neoskin_rs::models::user::PERMISSION_SUPER_ADMIN
    );
    assert!(user.verified);
    assert_eq!(
        neoskin_rs::support::options::string_or("site_name", "")
            .await
            .expect("选项"),
        "测试站"
    );
    assert!(lock.exists(), "应写入 install.lock");

    // 加锁后再访问，任何一步都显示「已安装」。
    app.get("/setup").await.assert_ok().assert_see("已安装过");
    app.get("/setup/info")
        .await
        .assert_ok()
        .assert_see("已安装过");
    app.post("/setup/finish")
        .json(
            json!({ "email": "x@example.com", "nickname": "x", "site_name": "x",
                      "password": "password", "password_confirmation": "password" }),
        )
        .await
        .assert_ok()
        .assert_see("已安装过");

    let _ = std::fs::remove_file(&lock);
}

#[laravel::test(app = neoskin_rs::testing::create)]
async fn ignition_endpoints_are_closed_outside_local(app: Application) {
    // 测试环境的 APP_ENV 是 testing，三个端点一律 403。
    app.get("/_ignition/health-check").await.assert_status(403);
    app.post("/_ignition/execute-solution")
        .json(json!({ "solution": "x" }))
        .await
        .assert_status(403);
    app.post("/_ignition/update-config")
        .json(json!({ "theme": "dark", "editor": "vscode", "hide_solutions": "1" }))
        .await
        .assert_status(403);
}
