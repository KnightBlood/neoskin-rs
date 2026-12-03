//! SPA 契约端点与壳（对应 PHP/Go 的 `SPAController`）。
//!
//! - `GET /api/bootstrap`：前端启动要的语言、站点名、CSRF token 与当前用户。
//! - `GET /app-next/{mode}` / `GET /app-next/{mode}/{*path}`：静态产物 + 壳注入。

use std::path::Path;

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::support::{auth, locale, options, paths};

const CONTRACT_VERSION: i64 = 1;

/// `GET /api/bootstrap?mode=site|admin`
pub async fn bootstrap(request: Request) -> laravel::Result<Response> {
    let mode = match query_value(&request, "mode").as_deref() {
        Some("admin") => "admin",
        _ => "site",
    };
    let payload = bootstrap_payload(&request, mode).await?;

    Ok(Json(json!({ "code": 0, "message": "ok", "data": payload })).into_response())
}

/// 契约 v1 的 `data` 载荷；`/api/bootstrap` 与壳注入共用。
pub async fn bootstrap_payload(request: &Request, mode: &str) -> laravel::Result<Value> {
    let session = request.session()?;
    let locale_code = locale::resolve(request, Some(session));

    let mut payload = Map::new();
    payload.insert("contractVersion".into(), json!(CONTRACT_VERSION));
    payload.insert("apiBase".into(), json!(""));
    payload.insert("locale".into(), json!(locale_code));
    payload.insert("localeFallback".into(), json!("en"));
    payload.insert(
        "siteName".into(),
        json!(
            options::localized(&locale_code, "site_name")
                .await
                .unwrap_or_else(|_| "NeoSkin".to_string())
        ),
    );
    payload.insert("version".into(), json!(options::value("version").await?));
    payload.insert("basePath".into(), json!(format!("/app-next/{mode}/")));
    payload.insert("mode".into(), json!(mode));
    payload.insert("csrfToken".into(), json!(session.token()));
    payload.insert("locales".into(), json!(locale::SITE_LOCALES));

    let user = auth::current_user(request).await?;
    payload.insert(
        "user".into(),
        match user {
            Some(user) => json!({
                "uid": user.uid,
                "email": user.email,
                "nickname": user.nickname,
                "avatar": format!("/avatar/{}", user.avatar),
                "score": user.score,
                "permission": user.permission,
                "verified": user.verified,
                "isAdmin": user.is_admin(),
                "isBanned": user.is_banned(),
                "darkMode": user.is_dark_mode,
            }),
            None => Value::Null,
        },
    );

    payload.insert("options".into(), options_payload(&locale_code).await?);
    payload.insert("features".into(), features_payload().await?);
    payload.insert(
        "plugins".into(),
        json!({ "menus": [], "badges": [], "styles": [], "scripts": [] }),
    );

    Ok(Value::Object(payload))
}

/// `GET /app-next/{mode}`：入口页。
pub async fn shell(Params(mode): Params<String>, request: Request) -> laravel::Result<Response> {
    serve_shell(&request, &mode, "index.html").await
}

/// 站内页面（`/skinlib`、`/user/profile`…）：交给前端 history 路由。
pub async fn page(request: Request) -> laravel::Result<Response> {
    serve_shell(&request, "site", "index.html").await
}

/// 管理端页面（`/admin`、`/admin/options`…）：交给管理端 SPA 的 history 路由。
pub async fn admin_page(request: Request) -> laravel::Result<Response> {
    serve_shell(&request, "admin", "index.html").await
}

/// `GET /app-next/{mode}/{*path}`：产物文件，找不到具体文件时回落到入口页。
pub async fn shell_path(
    Params((mode, relative)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    serve_shell(&request, &mode, &relative).await
}

async fn serve_shell(request: &Request, mode: &str, relative: &str) -> laravel::Result<Response> {
    if mode != "site" && mode != "admin" {
        return Err(laravel::abort(404));
    }

    let base = paths::app_next_dir(mode);
    let relative = if relative.is_empty() {
        "index.html"
    } else {
        relative.trim_start_matches('/')
    };

    // 目录穿越：先规范化再确认仍在 base 之内。
    if let (Ok(canonical_base), Ok(canonical)) =
        (base.canonicalize(), base.join(relative).canonicalize())
        && canonical.starts_with(&canonical_base)
        && canonical.is_file()
    {
        let name = relative.rsplit('/').next().unwrap_or_default();
        if name.to_ascii_lowercase().ends_with(".html") {
            return render_shell(request, mode, &canonical).await;
        }

        let data = std::fs::read(&canonical).map_err(|_| laravel::abort(404))?;

        return Ok(data
            .with_header("content-type", super::assets::mime_for(name))
            .with_header("cache-control", "public, max-age=31536000, immutable"));
    }

    // 想要的是具体文件（带扩展名且不是 .html）却没找到：就是 404。
    if Path::new(relative)
        .extension()
        .is_some_and(|extension| !extension.eq_ignore_ascii_case("html"))
    {
        return Err(laravel::abort(404));
    }

    // 其余路径交给前端的 history 路由：回落到 index.html。
    let index = base.join("index.html");
    if !index.is_file() {
        return Ok(
            "app-next 前端产物缺失：请先构建前端并同步到 public/app-next"
                .to_string()
                .with_status(404),
        );
    }

    render_shell(request, mode, &index).await
}

/// 往 `index.html` 的 `</head>` 前注入 CSRF meta 与 bootstrap JSON。
async fn render_shell(request: &Request, mode: &str, index: &Path) -> laravel::Result<Response> {
    let raw = std::fs::read_to_string(index).map_err(|_| laravel::abort(404))?;
    let payload = bootstrap_payload(request, mode).await?;
    let encoded = serde_json::to_string(&payload).unwrap_or_else(|_| "null".to_string());
    let csrf = request.session()?.token().to_string();

    // 构建产物里已经有 `neoskin-mode`，只在缺失时补，避免重复的 meta。
    let mode_meta = if raw.contains("name=\"neoskin-mode\"") {
        String::new()
    } else {
        format!(
            "<meta name=\"neoskin-mode\" content=\"{}\">\n",
            escape_html(mode)
        )
    };

    let injection = format!(
        "<meta name=\"csrf-token\" content=\"{}\">\n\
         {mode_meta}\
         <script id=\"neoskin-bootstrap\" type=\"application/json\">{}</script>\n",
        escape_html(&csrf),
        escape_script_json(&encoded)
    );
    let html = raw.replacen("</head>", &format!("{injection}</head>"), 1);

    Ok(html
        .with_header("content-type", "text/html; charset=utf-8")
        .with_header("cache-control", "no-cache"))
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 内联 JSON 不能出现 `</script>` 能截断的字符。
fn escape_script_json(value: &str) -> String {
    value
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

async fn options_payload(locale_code: &str) -> laravel::Result<Value> {
    let localized = |key: &'static str, fallback: &'static str| {
        let locale_code = locale_code.to_string();
        async move {
            options::localized(&locale_code, key)
                .await
                .unwrap_or_else(|_| fallback.to_string())
        }
    };

    Ok(json!({
        "site_name": localized("site_name", "NeoSkin").await,
        "site_description": localized("site_description", "").await,
        "user_can_register": true,
        "register_with_player_name": options::bool_or("register_with_player_name", true).await?,
        "captcha": false,
        "recaptcha": !options::value("recaptcha_sitekey").await?.is_empty(),
        "recaptcha_site_key": options::value("recaptcha_sitekey").await?,
        "max_upload_file_size": options::int_or("max_upload_file_size", 1024).await?,
        "max_texture_width": options::int_or("max_texture_width", 8192).await?,
        "score_per_storage": options::int_or("score_per_storage", 1).await?,
        "private_score_per_storage": options::int_or("private_score_per_storage", 10).await?,
        "score_award_per_texture": options::int_or("score_award_per_texture", 0).await?,
        "score_per_player": options::int_or("score_per_player", 100).await?,
        "score_per_closet_item": options::int_or("score_per_closet_item", 0).await?,
        "sign_score": options::value("sign_score").await?,
        "player_name_length_min": options::int_or("player_name_length_min", 3).await?,
        "player_name_length_max": options::int_or("player_name_length_max", 16).await?,
        "user_initial_score": options::int_or("user_initial_score", 1000).await?,
        "allow_downloading_texture": options::bool_or("allow_downloading_texture", true).await?,
        "require_verification": options::bool_or("require_verification", false).await?,
        "reporter_score_modification": options::int_or("reporter_score_modification", 0).await?,
        "reporter_reward_score": options::int_or("reporter_reward_score", 0).await?,
        "return_score": options::bool_or("return_score", true).await?,
        "sign_after_zero": options::bool_or("sign_after_zero", false).await?,
        "sign_gap_time": options::int_or("sign_gap_time", 24).await?,
        "take_back_scores_after_deletion": options::bool_or("take_back_scores_after_deletion", true).await?,
        "player_name_rule": default_string("player_name_rule", "official").await?,
        "custom_player_name_regexp": options::value("custom_player_name_regexp").await?,
        "navbar_color": default_string("navbar_color", "cyan").await?,
        "sidebar_color": default_string("sidebar_color", "dark-maroon").await?,
        "copyright_prefer": default_string("copyright_prefer", "0").await?,
        "copyright_text": options::value("copyright_text").await?,
        "update_source": options::value("update_source").await?,
        "plugin_market_source": options::value("plugin_market_source").await.unwrap_or_default(),
    }))
}

async fn features_payload() -> laravel::Result<Value> {
    Ok(json!({
        "registration": true,
        "emailVerification": options::bool_or("require_verification", false).await?,
        "passwordReset": !options::value("mail_host").await?.is_empty()
            || !options::value("mail_driver").await?.is_empty(),
        "oauth": true,
        "reports": true,
        "plugins": true,
    }))
}

async fn default_string(key: &str, fallback: &str) -> laravel::Result<String> {
    let value = options::value(key).await?;
    Ok(if value.trim().is_empty() {
        fallback.to_string()
    } else {
        value
    })
}

fn query_value(request: &Request, key: &str) -> Option<String> {
    let query = request.uri().query()?;
    for pair in query.split('&') {
        let (name, value) = match pair.split_once('=') {
            Some((name, value)) => (name, value),
            None => (pair, ""),
        };
        if name == key {
            return Some(value.to_string());
        }
    }

    None
}
