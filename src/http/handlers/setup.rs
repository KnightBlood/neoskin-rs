//! 安装向导：`/setup`（PHP `SetupController` + `CheckInstallation` 中间件）。
//!
//! 四步与 PHP 一致：欢迎页 → 数据库配置 → 站点/管理员信息 → 完成。
//! 已写入 `storage/install.lock` 后，所有步骤都会渲染「已安装」页。
//!
//! 与 PHP 的两点差异（受框架能力限制，README 与迁移文档里已注明）：
//!
//! 1. 数据库连通性用临时连接（`db::using_connection("setup", ..)`）实测，
//!    写入 `.env` 后需重启进程才会生效（配置在装配期读取）。
//! 2. 建表由 `migrate` 命令负责：`/setup/finish` 只在表已存在时创建超级管理员，
//!    否则提示先运行 `migrate`。

use laravel::db;
use laravel::prelude::*;
use serde_json::Value;

use crate::models::user::PERMISSION_SUPER_ADMIN;
use crate::support::{hash, i18n, locale, options, storage, validation};

/// 安装锁文件（PHP `storage_path('install.lock')`）。
fn lock_path() -> std::path::PathBuf {
    storage::storage_root().join("install.lock")
}

fn installed() -> bool {
    lock_path().exists()
}

fn text_of(body: &Value, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// 极简页面外壳：安装向导只有几步，用内联样式，不依赖前端产物。
/// `<title>` 用安装程序的整体名称，卡片头用当前步骤名。
fn page(master: &str, title: &str, body: &str) -> Response {
    let html = format!(
        "<!DOCTYPE html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{master}</title><style>\
         body{{font-family:system-ui,-apple-system,'Segoe UI',sans-serif;background:#f4f6f9;\
         margin:0;padding:3rem 1rem;color:#212529;line-height:1.6}}\
         .card{{max-width:34rem;margin:0 auto;background:#fff;border-radius:.5rem;\
         box-shadow:0 0 1px rgba(0,0,0,.125),0 1px 3px rgba(0,0,0,.2)}}\
         .card-header{{padding:.9rem 1.25rem;border-bottom:1px solid rgba(0,0,0,.125);\
         font-weight:600;font-size:1.05rem}}\
         .card-body{{padding:1.25rem}}\
         label{{display:block;margin:.6rem 0 .25rem;font-size:.9rem}}\
         input{{width:100%;box-sizing:border-box;padding:.45rem .6rem;border:1px solid #ced4da;\
         border-radius:.25rem;font:inherit}}\
         button{{margin-top:1.1rem;font:inherit;padding:.5rem 1.2rem;border:0;\
         border-radius:.25rem;background:#007bff;color:#fff;cursor:pointer}}\
         .muted{{color:#6c757d;font-size:.9rem}}\
         .error{{color:#dc3545}}\
         </style></head><body><div class=\"card\">\
         <div class=\"card-header\">{title}</div>\
         <div class=\"card-body\">{body}</div></div></body></html>"
    );

    html.with_header("content-type", "text/html; charset=utf-8")
}

fn master(locale_code: &str) -> String {
    i18n::translate(locale_code, "setup.wizard.master.title", None)
}

fn locked_page(locale_code: &str) -> Response {
    page(
        &master(locale_code),
        &i18n::translate(locale_code, "setup.locked.title", None),
        &format!(
            "<p>{}</p><p><a href=\"/\">{}</a></p>",
            i18n::translate(locale_code, "setup.locked.text", None),
            i18n::translate(locale_code, "setup.locked.button", None),
        ),
    )
}

/// `GET /setup`：欢迎页。
pub async fn welcome(request: Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    if installed() {
        return Ok(locked_page(&locale_code));
    }

    let title = i18n::translate(&locale_code, "setup.wizard.welcome.title", None);
    Ok(page(
        &master(&locale_code),
        &title,
        &format!(
            "<p>{}</p><p><a href=\"/setup/database\">{}</a></p>",
            i18n::translate_params(
                &locale_code,
                "setup.wizard.welcome.text",
                &[("version", crate::console::VERSION.to_string())],
            ),
            i18n::translate(&locale_code, "setup.wizard.welcome.button", None),
        ),
    ))
}

/// `GET|POST /setup/database`：数据库配置。
pub async fn database(request: Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    if installed() {
        return Ok(locked_page(&locale_code));
    }

    if *request.method() == laravel::http::Method::GET {
        // 现有配置能连上就直接进下一步（PHP 同样逻辑）。
        // 连通性探测没有表可查，用框架的裸查询宏（不是业务 SQL）。
        if db::query!("SELECT 1").scalar::<i64>().await.is_ok() {
            return Ok(Redirect::to("/setup/info").into_response());
        }

        return Ok(database_form(&locale_code, None));
    }

    let body: Value = request.parse()?;
    let kind = text_of(&body, "type");
    let host = text_of(&body, "host");
    let port = text_of(&body, "port");
    let username = text_of(&body, "username");
    let password = text_of(&body, "password");
    let name = text_of(&body, "db");
    let prefix = text_of(&body, "prefix");

    if !matches!(kind.as_str(), "mysql" | "pgsql" | "sqlite") {
        return Ok(database_form(&locale_code, Some("请选择数据库类型。")));
    }
    if kind == "sqlite" && name.trim().is_empty() {
        return Ok(database_form(&locale_code, Some("请填写数据库文件路径。")));
    }

    let url = connection_url(&kind, &host, &port, &username, &password, &name);
    if let Err(error) = probe(&url).await {
        return Ok(database_form(
            &locale_code,
            Some(&i18n::translate_params(
                &locale_code,
                "setup.database.connection-error",
                &[("msg", error), ("type", kind.clone())],
            )),
        ));
    }

    write_env(&[
        ("DB_CONNECTION", kind.as_str()),
        ("DB_HOST", host.as_str()),
        ("DB_PORT", port.as_str()),
        ("DB_DATABASE", name.as_str()),
        ("DB_USERNAME", username.as_str()),
        ("DB_PASSWORD", password.as_str()),
        ("DB_PREFIX", prefix.as_str()),
    ])?;

    Ok(Redirect::to("/setup/info").into_response())
}

/// `GET /setup/info`：站点与管理员信息。
pub async fn info(request: Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    if installed() {
        return Ok(locked_page(&locale_code));
    }

    Ok(info_form(&locale_code, None))
}

/// `POST /setup/finish`：建站收尾（选项 + 超级管理员 + 安装锁）。
pub async fn finish(request: Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());
    if installed() {
        return Ok(locked_page(&locale_code));
    }

    let body: Value = request.parse()?;
    let email = text_of(&body, "email").trim().to_string();
    let nickname = text_of(&body, "nickname").trim().to_string();
    let password = text_of(&body, "password");
    let confirm = text_of(&body, "password_confirmation");
    let site_name = text_of(&body, "site_name").trim().to_string();

    // PHP: email required|email、nickname required、
    //      password required|min:8|max:32|confirmed、site_name required。
    if email.is_empty() || !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Ok(info_form(
            &locale_code,
            Some(&if email.is_empty() {
                validation::required(&locale_code, "email")
            } else {
                validation::email(&locale_code, "email")
            }),
        ));
    }
    if nickname.is_empty() {
        return Ok(info_form(
            &locale_code,
            Some(&validation::required(&locale_code, "nickname")),
        ));
    }
    if site_name.is_empty() {
        return Ok(info_form(
            &locale_code,
            Some(&validation::required(&locale_code, "site_name")),
        ));
    }
    if let Some(message) = validation::password_message(&locale_code, "password", &password, 8, 32)
    {
        return Ok(info_form(&locale_code, Some(&message)));
    }
    if password != confirm {
        return Ok(info_form(
            &locale_code,
            Some(&validation::message(
                &locale_code,
                "confirmed",
                "password",
                &[],
            )),
        ));
    }

    // 建表由 `migrate` 负责，这里只要求表已就绪。
    if db::table("users").count().await.is_err() {
        return Ok(info_form(
            &locale_code,
            Some("数据库尚未初始化，请先运行 `cargo run -- migrate`，然后刷新本页。"),
        ));
    }

    let site_url = request.origin();
    options::set("site_name", &site_name).await?;
    options::set("site_url", site_url.trim_end_matches('/')).await?;

    let ip = request.ip().to_string();
    let now = storage::now_datetime();
    let last_sign_at = storage::datetime_string(now);
    let register_at = last_sign_at.clone();
    let password_hash = hash::hash_password(&password, None)
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    let score = options::int_or("user_initial_score", 1000).await?;
    let permission = PERMISSION_SUPER_ADMIN;

    let dark_mode = false;
    let verified = true;
    db::table("users")
        .insert(db::values! {
            email: email,
            nickname: nickname,
            locale: Option::<String>::None,
            score: score,
            avatar: 0,
            password: password_hash,
            ip: ip,
            is_dark_mode: dark_mode,
            permission: permission,
            last_sign_at: last_sign_at,
            register_at: register_at,
            verified: verified,
            verification_token: "",
            remember_token: Option::<String>::None,
        })
        .await?;

    std::fs::write(lock_path(), "")?;

    Ok(page(
        &master(&locale_code),
        &i18n::translate(&locale_code, "setup.wizard.finish.title", None),
        &format!(
            "<p>{}</p><p><a href=\"/\">{}</a></p>",
            i18n::translate(&locale_code, "setup.wizard.finish.text", None),
            i18n::translate(&locale_code, "setup.locked.button", None),
        ),
    ))
}

/// 数据库表单（`GET` 与校验失败时共用）。
fn database_form(locale_code: &str, error: Option<&str>) -> Response {
    let error = error
        .map(|text| format!("<p class=\"error\">{}</p>", escape(text)))
        .unwrap_or_default();
    let label = |key: &str| i18n::translate(locale_code, key, None);

    page(
        &label("setup.wizard.master.title"),
        &label("setup.wizard.database.title"),
        &format!(
            "{error}\
             <p class=\"muted\">{text}</p>\
             <form method=\"post\" action=\"/setup/database\">\
             <label for=\"type\">{t_type}</label>\
             <select id=\"type\" name=\"type\" style=\"width:100%;padding:.45rem .6rem\">\
             <option value=\"mysql\">MySQL / MariaDB</option>\
             <option value=\"pgsql\">PostgreSQL</option>\
             <option value=\"sqlite\">SQLite</option></select>\
             <label for=\"host\">{t_host}</label><input id=\"host\" name=\"host\" value=\"127.0.0.1\">\
             <label for=\"port\">{t_port}</label><input id=\"port\" name=\"port\" value=\"3306\">\
             <label for=\"db\">{t_db}</label><input id=\"db\" name=\"db\">\
             <p class=\"muted\">{t_db_notice}</p>\
             <label for=\"username\">{t_user}</label><input id=\"username\" name=\"username\">\
             <label for=\"password\">{t_password}</label>\
             <input id=\"password\" name=\"password\" type=\"password\">\
             <label for=\"prefix\">{t_prefix}</label><input id=\"prefix\" name=\"prefix\">\
             <p class=\"muted\">{t_prefix_notice}</p>\
             <button type=\"submit\">{t_next}</button></form>",
            text = label("setup.wizard.database.text"),
            t_type = label("setup.wizard.database.type"),
            t_host = label("setup.wizard.database.host"),
            t_port = label("setup.wizard.database.port"),
            t_db = label("setup.wizard.database.db"),
            t_db_notice = label("setup.wizard.database.db-notice"),
            t_user = label("setup.wizard.database.username"),
            t_password = label("setup.wizard.database.password"),
            t_prefix = label("setup.wizard.database.prefix"),
            t_prefix_notice = label("setup.wizard.database.prefix-notice"),
            t_next = label("setup.wizard.welcome.button"),
        ),
    )
}

/// 站点与管理员表单。
fn info_form(locale_code: &str, error: Option<&str>) -> Response {
    let error = error
        .map(|text| format!("<p class=\"error\">{}</p>", escape(text)))
        .unwrap_or_default();
    let label = |key: &str| i18n::translate(locale_code, key, None);

    page(
        &label("setup.wizard.master.title"),
        &label("setup.wizard.info.title"),
        &format!(
            "{error}\
             <p class=\"muted\">{text}</p>\
             <form method=\"post\" action=\"/setup/finish\">\
             <label for=\"site_name\">{t_site}</label><input id=\"site_name\" name=\"site_name\">\
             <p class=\"muted\">{t_site_notice}</p>\
             <label for=\"email\">{t_email}</label>\
             <input id=\"email\" name=\"email\" type=\"email\">\
             <p class=\"muted\">{t_admin_notice}</p>\
             <label for=\"nickname\">{t_nickname}</label><input id=\"nickname\" name=\"nickname\">\
             <label for=\"password\">{t_password}</label>\
             <input id=\"password\" name=\"password\" type=\"password\">\
             <p class=\"muted\">{t_pwd_notice}</p>\
             <label for=\"password_confirmation\">{t_confirm}</label>\
             <input id=\"password_confirmation\" name=\"password_confirmation\" type=\"password\">\
             <button type=\"submit\">{t_install}</button></form>",
            text = label("setup.wizard.info.text"),
            t_site = label("setup.wizard.info.site-name"),
            t_site_notice = label("setup.wizard.info.site-name-notice"),
            t_email = label("setup.wizard.info.admin-email"),
            t_admin_notice = label("setup.wizard.info.admin-notice"),
            t_nickname = label("setup.wizard.info.nickname"),
            t_password = label("setup.wizard.info.password"),
            t_pwd_notice = label("setup.wizard.info.pwd-notice"),
            t_confirm = label("setup.wizard.info.confirm-pwd"),
            t_install = label("setup.wizard.info.button"),
        ),
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 按驱动拼连接 URL（用户名/密码里的保留字符做百分号转义）。
fn connection_url(
    kind: &str,
    host: &str,
    port: &str,
    user: &str,
    password: &str,
    name: &str,
) -> String {
    match kind {
        "sqlite" => format!("sqlite:{name}"),
        "pgsql" => format!(
            "postgres://{}{}@{host}{}/{}",
            encode(user),
            if password.is_empty() {
                String::new()
            } else {
                format!(":{}", encode(password))
            },
            if port.trim().is_empty() {
                String::new()
            } else {
                format!(":{}", port.trim())
            },
            name
        ),
        _ => format!(
            "mysql://{}{}@{host}{}/{}",
            encode(user),
            if password.is_empty() {
                String::new()
            } else {
                format!(":{}", encode(password))
            },
            if port.trim().is_empty() {
                String::new()
            } else {
                format!(":{}", port.trim())
            },
            name
        ),
    }
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }

    out
}

/// 用临时连接试一下能不能连上（PHP `$manager->connection('temp')->getPdo()`）。
async fn probe(url: &str) -> Result<(), String> {
    let manager = db::manager();
    manager.add_connection(
        "setup",
        laravel::config::database::ConnectionConfig::new(url),
    );

    let result = manager
        .using_connection("setup", async {
            // 同上：只探测连接是否可用。
            db::query!("SELECT 1").scalar::<i64>().await
        })
        .await;
    manager.remove_connection("setup");

    match result {
        Ok(_) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// 改写 `.env` 里的数据库配置（缺的键追加到末尾）。
fn write_env(pairs: &[(&str, &str)]) -> laravel::Result<()> {
    let path = crate::support::paths::base_path().join(".env");
    let mut content = std::fs::read_to_string(&path).unwrap_or_default();

    for (key, value) in pairs {
        let line = format!("{key}={value}");
        let mut replaced = false;
        let mut lines: Vec<String> = content
            .lines()
            .map(|existing| {
                if existing.trim_start().starts_with(&format!("{key}=")) {
                    replaced = true;
                    line.clone()
                } else {
                    existing.to_string()
                }
            })
            .collect();
        if !replaced {
            lines.push(line);
        }
        content = lines.join("\n");
        if !content.ends_with('\n') {
            content.push('\n');
        }
    }

    Ok(std::fs::write(&path, content)?)
}
