//! 管理端：仪表盘、图表、运行状态与选项组。
//!
//! 语义取自 PHP `AdminController` 与 `OptionsController`，契约（JSON 结构）取自
//! Go 端 `admin_controller.go` / `admin_options_controller.go`，两者冲突时以 PHP 为准：
//!
//! - `/admin`、`/admin/{options,customize,score,resource}` 是页面，这里交给管理端 SPA 壳；
//!   页面上的数据由 `/api/admin/*` 与 `/admin/chart` 提供。
//! - `/api/admin/options/{group}` 的 `GET` 返回整组键值，`PUT`（以及 PHP 的 `POST /admin/*`）
//!   按组保存。保存规则：布尔字段一律落 `true`/`false`（复选框未勾选时表单里根本不会出现），
//!   其余字段只在请求里出现时才写，避免局部提交把没提交的选项清空。
//! - `site_name` / `site_description` / `content_policy` 是**按语言分列**的选项，
//!   读写都带 `<locale>` 后缀（PHP `config('app.locale')`）。

use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::support::api::require_admin;
use crate::support::{api, app, i18n, locale, options, storage};

/// `options` 组（PHP `OptionsController::options` 的三张表单）。
const OPTIONS_KEYS: &[&str] = &[
    "site_name",
    "site_description",
    "site_url",
    "register_with_player_name",
    "require_verification",
    "regs_per_ip",
    "max_upload_file_size",
    "max_texture_width",
    "player_name_rule",
    "custom_player_name_regexp",
    "player_name_length_min",
    "player_name_length_max",
    "auto_del_invalid_texture",
    "allow_downloading_texture",
    "status_code_for_private",
    "texture_name_regexp",
    "content_policy",
    "meta_keywords",
    "meta_description",
    "meta_extras",
    "recaptcha_sitekey",
    "recaptcha_secretkey",
    "recaptcha_invisible",
    "update_source",
    "plugin_market_source",
];

/// `customize` 组（PHP `OptionsController::customize`）。
const CUSTOMIZE_KEYS: &[&str] = &[
    "home_pic_url",
    "favicon_url",
    "transparent_navbar",
    "hide_intro",
    "fixed_bg",
    "copyright_prefer",
    "copyright_text",
    "custom_css",
    "custom_js",
    "navbar_color",
    "sidebar_color",
];

/// `score` 组（PHP `OptionsController::score`）。
const SCORE_KEYS: &[&str] = &[
    "score_per_storage",
    "private_score_per_storage",
    "score_per_closet_item",
    "return_score",
    "score_per_player",
    "user_initial_score",
    "reporter_score_modification",
    "reporter_reward_score",
    "sign_gap_time",
    "sign_after_zero",
    "score_award_per_texture",
    "take_back_scores_after_deletion",
    "score_award_per_like",
];

/// `resource` 组（PHP `OptionsController::resource`）。
const RESOURCE_KEYS: &[&str] = &[
    "force_ssl",
    "auto_detect_asset_url",
    "cdn_address",
    "cache_expire_time",
    "enable_avatar_cache",
    "enable_preview_cache",
    "allow_downloading_texture",
];

/// 复选框字段：值写进库时是 `true`/`false`。
const BOOL_KEYS: &[&str] = &[
    "transparent_navbar",
    "hide_intro",
    "fixed_bg",
    "register_with_player_name",
    "require_verification",
    "auto_del_invalid_texture",
    "allow_downloading_texture",
    "recaptcha_invisible",
    "return_score",
    "sign_after_zero",
    "take_back_scores_after_deletion",
    "enable_avatar_cache",
    "enable_preview_cache",
    "force_ssl",
    "auto_detect_asset_url",
];

/// 按语言分列的选项（PHP 里保存时统一加 `_<locale>` 后缀）。
const LOCALIZED_KEYS: &[&str] = &["site_name", "site_description", "content_policy"];

/// `config/updates.php` 的两个预设更新源。
const PRESET_OFFICIAL: &str = "https://dev.azure.com/blessing-skin/51010f6d-9f99-40f1-a262-0a67f788df32/_apis/git/\
repositories/a9ff8df7-6dc3-4ff8-bb22-4871d3a43936/Items?path=%2Fupdate.json";
const PRESET_OFFICIAL_REGISTRY: &str = "https://bs-plugins.littleservice.cn/registry_{lang}.json";
const PRESET_PATCH: &str = "https://skin.blessing.dreamcraft.eu.org/update.json";
const PRESET_PATCH_REGISTRY: &str =
    "https://plugin.blessing.dreamcraft.eu.org/registry_{lang}.json";

fn group_keys(group: &str) -> Option<&'static [&'static str]> {
    match group {
        "options" => Some(OPTIONS_KEYS),
        "customize" => Some(CUSTOMIZE_KEYS),
        "score" => Some(SCORE_KEYS),
        "resource" => Some(RESOURCE_KEYS),
        _ => None,
    }
}

/// 表单/JSON 里的任意标量转成字符串（`null` 视作空串）。
fn text_of(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        other => other.to_string(),
    }
}

/// `on` / `1` / `true` 都算勾选（表单与 JSON 两种提交方式）。
fn truthy(value: &Value) -> bool {
    matches!(
        text_of(value).trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

fn not_found() -> Response {
    "Not Found".to_string().with_status(404)
}

/// 管理端页面（`/admin`、`/admin/{options,customize,score,resource}`）：
/// 交给管理端 SPA 的 history 路由，数据走 `/api/admin/*`。
///
/// 页面壳本身不鉴权，与 `/user/*`、`/skinlib/*` 一致：能否进管理端由
/// `/api/bootstrap?mode=admin` 的 `user.isAdmin` 与各数据端点的 401/403 决定。
/// （PHP 侧页面由 `authorize` 中间件重定向到登录页，SPA 里改为客户端跳转。）
pub async fn page_shell(request: Request) -> laravel::Result<Response> {
    crate::http::handlers::spa::admin_page(request).await
}

/// `(users, players, textures, storage)`；`storage` 单位是 KB（与 `textures.size` 一致）。
async fn totals() -> laravel::Result<(i64, i64, i64, i64)> {
    let users = db::query!("SELECT COUNT(*) FROM users")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
    let players = db::query!("SELECT COUNT(*) FROM players")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
    let textures = db::query!("SELECT COUNT(*) FROM textures")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
    let storage = db::query!("SELECT COALESCE(SUM(size), 0) FROM textures")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);

    Ok((users, players, textures, storage))
}

/// 存储量的展示文案（Go 端 `Dashboard` 的 `%.1fMB` / `%dKB`）。
fn human_size(size: i64) -> String {
    if size > 1024 {
        format!("{:.1}MB", size as f64 / 1024.0)
    } else {
        format!("{size}KB")
    }
}

/// `GET /api/admin/dashboard`：共享前端的统计卡片。
pub async fn dashboard(request: Request) -> laravel::Result<Response> {
    if let Err(response) = require_admin(&request).await? {
        return Ok(response);
    }

    let (users, players, textures, storage) = totals().await?;

    Ok(Json(json!({
        "users": users,
        "players": players,
        "textures": textures,
        "storage": storage,
        "storageHuman": human_size(storage),
    }))
    .into_response())
}

/// 统计一列时间戳按天分组的条数（键是 `YYYY-MM-DD`）。
async fn count_by_day(rows: Vec<laravel::time::civil::DateTime>) -> Map<String, Value> {
    let mut counts: Map<String, Value> = Map::new();
    for row in rows {
        let key = storage::datetime_string(row)[..10].to_string();
        let next = counts.get(&key).and_then(Value::as_i64).unwrap_or(0) + 1;
        counts.insert(key, json!(next));
    }

    counts
}

/// `GET /admin/chart`：最近 31 天的注册与上传曲线（PHP `chartData`）。
pub async fn chart(request: Request) -> laravel::Result<Response> {
    if let Err(response) = require_admin(&request).await? {
        return Ok(response);
    }

    let today = laravel::now().date();
    let today_days = storage::days_from_civil(
        i64::from(today.year()),
        i64::from(today.month()),
        i64::from(today.day()),
    );
    let start_days = today_days - 30;
    let (year, month, day) = storage::civil_from_days(start_days);
    let start = format!("{year:04}-{month:02}-{day:02} 00:00:00");

    let registrations = db::query!("SELECT register_at FROM users WHERE register_at >= {start}")
        .select_as::<laravel::time::civil::DateTime>()
        .await?;
    let uploads = db::query!("SELECT upload_at FROM textures WHERE upload_at >= {start}")
        .select_as::<laravel::time::civil::DateTime>()
        .await?;
    let registrations = count_by_day(registrations).await;
    let uploads = count_by_day(uploads).await;

    let mut labels = Vec::with_capacity(31);
    let mut user_series = Vec::with_capacity(31);
    let mut texture_series = Vec::with_capacity(31);
    for offset in 0..31 {
        let days = start_days + offset;
        let (year, month, day) = storage::civil_from_days(days);
        let key = format!("{year:04}-{month:02}-{day:02}");
        labels.push(json!(storage::weekday_name(days)));
        user_series.push(json!(
            registrations.get(&key).and_then(Value::as_i64).unwrap_or(0)
        ));
        texture_series.push(json!(
            uploads.get(&key).and_then(Value::as_i64).unwrap_or(0)
        ));
    }

    let locale_code = locale::resolve(&request, request.session().ok());

    Ok(Json(json!({
        "labels": [
            i18n::translate(&locale_code, "admin.index.user-registration", None),
            i18n::translate(&locale_code, "admin.index.texture-uploads", None),
        ],
        "xAxis": labels,
        "data": [user_series, texture_series],
    }))
    .into_response())
}

/// `GET /admin/status`：运行状态（PHP `AdminController::status`）。
pub async fn status(request: Request) -> laravel::Result<Response> {
    if let Err(response) = require_admin(&request).await? {
        return Ok(response);
    }

    let locale_code = locale::resolve(&request, request.session().ok());
    let version = options::string_or("version", "6.0.11_patch").await?;
    let debug = if app::debug() {
        i18n::translate(&locale_code, "general.yes", None)
    } else {
        i18n::translate(&locale_code, "general.no", None)
    };
    let database = app::database();
    let unknown = i18n::translate(&locale_code, "general.unknown", None);
    let web = request
        .header("server")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&unknown)
        .to_string();

    Ok(Json(json!({
        "bs": {
            "version": version,
            "env": app::env_name(),
            "debug": debug,
            // PHP 跑 `git log -1` 取提交号；Rust 端不启动子进程，留空。
            "commit": "",
            "laravel": format!("laravel-rust {}", laravel::VERSION),
        },
        "server": {
            "php": format!("Rust {} {}", std::env::consts::OS, std::env::consts::ARCH),
            "web": web,
            "os": format!(
                "{} {} {}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                std::env::consts::FAMILY,
            ),
        },
        "db": {
            "type": database.kind,
            "host": database.host,
            "port": database.port,
            "username": database.username,
            "database": database.database,
            "prefix": database.prefix,
        },
        // PHP 插件不可执行（既有取舍），因此这里恒为空列表。
        "plugins": [],
    }))
    .into_response())
}

/// 读取一组选项；`options` 组的三项按语言分列。
async fn read_group(
    group: &str,
    keys: &[&str],
    locale_code: &str,
) -> laravel::Result<Map<String, Value>> {
    let mut values = Map::new();
    for key in keys {
        let value = if group == "options" && LOCALIZED_KEYS.contains(key) {
            options::localized(locale_code, key).await?
        } else {
            options::value(key).await?
        };
        values.insert((*key).to_string(), json!(value));
    }

    if group == "options" && values.get("update_source").and_then(Value::as_str) == Some("") {
        values.insert("update_source".into(), json!(DEFAULT_UPDATE_SOURCE));
    }
    if group == "score" {
        let raw = options::value("sign_score").await?;
        let parts: Vec<&str> = raw.split(',').collect();
        if parts.len() == 2 {
            values.insert("sign_score_from".into(), json!(parts[0].trim()));
            values.insert("sign_score_to".into(), json!(parts[1].trim()));
        }
    }

    Ok(values)
}

/// `config/app.php` 里 `UPDATE_SOURCE` 的默认值。
const DEFAULT_UPDATE_SOURCE: &str = "https://skin.blessing.dreamcraft.eu.org/update.json";

/// 保存一组选项（PHP 各表单的 `handle()` + `after()`）。
async fn save_group(
    group: &str,
    keys: &[&str],
    body: &Value,
    locale_code: &str,
) -> laravel::Result<()> {
    let empty = Map::new();
    let fields = body.as_object().unwrap_or(&empty);

    for key in keys {
        if BOOL_KEYS.contains(key) {
            let value = if fields.get(*key).is_some_and(truthy) {
                "true"
            } else {
                "false"
            };
            options::set(key, value).await?;
            continue;
        }

        let Some(raw) = fields.get(*key) else {
            continue;
        };
        let mut value = text_of(raw).trim().to_string();
        if *key == "site_url" {
            // PHP：先去尾斜杠，再去 `/index.php`。
            while value.ends_with('/') {
                value.pop();
            }
            if let Some(stripped) = value.strip_suffix("/index.php") {
                value = stripped.to_string();
            }
        }
        if *key == "cdn_address" {
            while value.ends_with('/') {
                value.pop();
            }
        }

        let name = if group == "options" && LOCALIZED_KEYS.contains(key) {
            format!("{key}_{locale_code}")
        } else {
            (*key).to_string()
        };
        options::set(&name, &value).await?;
    }

    if group == "score"
        && (fields.contains_key("sign_score_from") || fields.contains_key("sign_score_to"))
    {
        let from = fields
            .get("sign_score_from")
            .map(text_of)
            .unwrap_or_default();
        let to = fields.get("sign_score_to").map(text_of).unwrap_or_default();
        options::set("sign_score", &format!("{from},{to}")).await?;
    }

    Ok(())
}

/// PHP `request('update_source_preset')` 的两个预设。
async fn apply_update_preset(preset: &str) -> laravel::Result<()> {
    let (source, registry) = match preset {
        "official" => (PRESET_OFFICIAL, PRESET_OFFICIAL_REGISTRY),
        "patch" => (PRESET_PATCH, PRESET_PATCH_REGISTRY),
        _ => return Ok(()),
    };
    options::set("update_source", source).await?;
    // 前端字段名是 `plugin_market_source`（PHP 侧叫 `plugins_registry`）。
    options::set("plugin_market_source", registry).await?;

    Ok(())
}

/// 保存后的响应（PHP 表单跳转回来提示「设置已保存」，SPA 里是一个包裹式 JSON）。
fn saved(locale_code: &str, message: Option<String>) -> Response {
    let message =
        message.unwrap_or_else(|| i18n::translate(locale_code, "options.option-saved", None));

    api::success(message, None)
}

fn query_flag(request: &Request, key: &str) -> bool {
    request
        .uri()
        .query()
        .is_some_and(|query| query.split('&').any(|pair| pair == key))
}

/// `/{group}` 页面的保存分支（`POST /admin/{group}` 等）。
async fn save_page(group: &str, keys: &[&str], request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let fields = body.as_object().cloned().unwrap_or_default();
    let option = fields.get("option").map(text_of).unwrap_or_default();

    // PHP: `?option=updates` 的预设按钮（`update_source_preset`）。
    if group == "options"
        && option == "updates"
        && let Some(preset) = fields.get("update_source_preset").map(text_of)
    {
        apply_update_preset(&preset).await?;
    }

    // PHP `customize` 的 `action=color` 分支：颜色来自 `navbar` / `sidebar` 两个字段。
    if group == "customize" && fields.get("action").map(text_of).as_deref() == Some("color") {
        for (field, key) in [("navbar", "navbar_color"), ("sidebar", "sidebar_color")] {
            if let Some(value) = fields
                .get(field)
                .map(text_of)
                .filter(|text| !text.trim().is_empty())
            {
                options::set(key, value.trim()).await?;
            }
        }
    }

    save_group(group, keys, &body, &locale_code).await?;

    if group == "resource" && query_flag(request, "clear-cache") {
        laravel::cache::flush().await?;

        return Ok(saved(
            &locale_code,
            Some(i18n::translate(&locale_code, "options.cache.cleared", None)),
        ));
    }

    Ok(saved(&locale_code, None))
}

/// `/admin/{group}` 的保存分支（PHP `Route::any` 的写方法）。
async fn save(group: &str, request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => save_page(group, group_keys(group).unwrap_or_default(), &request).await,
        Err(response) => Ok(response),
    }
}

/// `GET /admin/options`。
pub async fn options_web(request: Request) -> laravel::Result<Response> {
    page_shell(request).await
}

/// `POST|PUT /admin/options`。
pub async fn options_save(request: Request) -> laravel::Result<Response> {
    save("options", request).await
}

/// `GET /admin/customize`。
pub async fn customize_web(request: Request) -> laravel::Result<Response> {
    page_shell(request).await
}

/// `POST|PUT /admin/customize`。
pub async fn customize_save(request: Request) -> laravel::Result<Response> {
    save("customize", request).await
}

/// `GET /admin/score`。
pub async fn score_web(request: Request) -> laravel::Result<Response> {
    page_shell(request).await
}

/// `POST|PUT /admin/score`。
pub async fn score_save(request: Request) -> laravel::Result<Response> {
    save("score", request).await
}

/// `GET /admin/resource`。
pub async fn resource_web(request: Request) -> laravel::Result<Response> {
    page_shell(request).await
}

/// `POST|PUT /admin/resource`。
pub async fn resource_save(request: Request) -> laravel::Result<Response> {
    save("resource", request).await
}

/// `GET /api/admin/options/{group}`：共享前端读取一组选项。
pub async fn options_api_show(
    Params(group): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(keys) = group_keys(&group) else {
        return Ok(not_found());
    };
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let locale_code = locale::resolve(&request, request.session().ok());

    Ok(Json(Value::Object(read_group(&group, keys, &locale_code).await?)).into_response())
}

/// `PUT /api/admin/options/{group}`：共享前端保存一组选项。
pub async fn options_api_save(
    Params(group): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(keys) = group_keys(&group) else {
        return Ok(not_found());
    };
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let locale_code = locale::resolve(&request, request.session().ok());
    let body: Value = request.parse()?;
    save_group(&group, keys, &body, &locale_code).await?;

    Ok(saved(&locale_code, None))
}
