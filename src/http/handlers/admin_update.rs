//! 管理端在线更新：`/admin/update`、`/api/admin/update/info` 与三个动作
//! （PHP `UpdateController`）。
//!
//! 全部限超管（`role:super-admin`）。流程与 PHP 一致：
//! `download`/`upload` 先把运行包校验并暂存到 session，
//! 用户在页面上确认版本与校验值后 `install` 覆盖站点目录。

use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde_json::{Value, json};

use crate::http::handlers::admin;
use crate::support::api::require_admin;
use crate::support::{api, i18n, locale, semver, update, validation};

/// 暂存运行包的 session 键（PHP `system_update_package`）。
const PACKAGE_KEY: &str = "system_update_package";
const NOTICE_KEY: &str = "update_notice";
const ERROR_KEY: &str = "update_error";

fn text_of(body: &Value, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

async fn require_super_admin(request: &Request) -> laravel::Result<Result<(), Response>> {
    match require_admin(request).await? {
        Ok(user) if user.is_super_admin() => Ok(Ok(())),
        Ok(_) => Ok(Err(api::forbidden())),
        Err(response) => Ok(Err(response)),
    }
}

/// `GET /admin/update`：管理端 SPA 壳。
pub async fn page(request: Request) -> laravel::Result<Response> {
    admin::page_shell(request).await
}

/// `/api/admin/update/info` 与页面共用的检查结果。
struct Check {
    latest: String,
    can_update: bool,
    error: String,
}

async fn check(locale_code: &str) -> Check {
    match update::remote_info(locale_code).await {
        Ok(remote) => {
            let latest = remote.latest().to_string();
            let can_update = semver::satisfies(&latest, &format!(">{}", crate::console::VERSION));

            Check {
                latest,
                can_update,
                // 有新版本时不需要提示错误。
                error: String::new(),
            }
        }
        Err(error) => Check {
            latest: String::new(),
            can_update: false,
            error,
        },
    }
}

/// 取 session 里暂存的运行包。
fn pending_of(request: &Request) -> Option<update::Pending> {
    let session = request.session().ok()?;
    let raw = session.get::<String>(PACKAGE_KEY)?;

    update::Pending::from_json(&raw)
}

/// `GET /api/admin/update/info`：页面与 SPA 共用的更新信息。
pub async fn info(request: Request) -> laravel::Result<Response> {
    if let Err(response) = require_super_admin(&request).await? {
        return Ok(response);
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let check = check(&locale_code).await;

    // 一次性提示（PHP 侧是 flash，读一次就清）。
    let (notice, error) = match request.session() {
        Ok(session) => {
            let notice = session.get::<String>(NOTICE_KEY).unwrap_or_default();
            let error = session.get::<String>(ERROR_KEY).unwrap_or_default();
            session.forget(NOTICE_KEY);
            session.forget(ERROR_KEY);
            (notice, error)
        }
        Err(_) => (String::new(), String::new()),
    };

    let package = pending_of(&request).map(|pending| pending.public_json());
    let error = if error.is_empty() { check.error } else { error };

    Ok(Json(json!({
        "latest": check.latest,
        "current": crate::console::VERSION,
        "error": error,
        "can_update": check.can_update,
        "package": package,
        "notice": notice,
        "patch_releases": [],
        "upload_limits": {
            "effective": MAX_UPLOAD_LABEL,
            "php_upload": MAX_UPLOAD_LABEL,
            "php_post": MAX_UPLOAD_LABEL,
            "application": MAX_UPLOAD_LABEL,
            "enabled": true,
        },
    }))
    .into_response())
}

/// 上传上限的展示值（PHP `UploadLimits::current()` 的 `application`）。
const MAX_UPLOAD_LABEL: &str = "256 MiB";

/// `POST /admin/update/download`：按更新源下载（或整包校验后暂存）。
pub async fn download(request: Request) -> laravel::Result<Response> {
    if let Err(response) = require_super_admin(&request).await? {
        return Ok(response);
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let remote = match update::remote_info(&locale_code).await {
        Ok(remote) => remote,
        Err(error) => {
            return Ok(api::failure(
                i18n::translate_params(
                    &locale_code,
                    "admin.update.errors.connection",
                    &[("error", error)],
                ),
                1,
            ));
        }
    };

    let can_update = semver::satisfies(remote.latest(), &format!(">{}", crate::console::VERSION));
    if !can_update {
        return Ok(api::failure(
            i18n::translate(&locale_code, "admin.update.info.up-to-date", None),
            1,
        ));
    }

    let Some(url) = remote.url.clone().filter(|value| !value.is_empty()) else {
        return Ok(api::failure(
            i18n::translate(&locale_code, "admin.update.info.up-to-date", None),
            1,
        ));
    };

    let archive = match download_to_temp(&url).await {
        Ok(path) => path,
        Err(status) => {
            return Ok(api::failure(
                i18n::translate_params(
                    &locale_code,
                    "admin.download.errors.download",
                    &[("error", status)],
                ),
                1,
            ));
        }
    };
    let result = install_download(&request, &locale_code, &remote, &archive).await;
    let _ = std::fs::remove_file(&archive);

    Ok(result)
}

/// 下载之后的处理：整包先校验暂存，补丁直接覆盖。
async fn install_download(
    request: &Request,
    locale_code: &str,
    remote: &update::Remote,
    archive: &std::path::Path,
) -> Response {
    let manager = update::Manager::new();

    if !remote.is_full() {
        return match manager.extract(archive) {
            Ok(()) => api::success(
                i18n::translate(locale_code, "admin.update.complete", None),
                None,
            ),
            Err(error) => api::failure(error.to_string(), 1),
        };
    }

    // 整包：校验值必须是 64 位小写十六进制，且与下载内容一致。
    let expected = remote.sha256.clone().unwrap_or_default();
    let actual = std::fs::read(archive)
        .map(|bytes| crate::support::hash::sha256_hex(&bytes))
        .unwrap_or_default();
    if expected.len() != 64
        || !expected.chars().all(|c| c.is_ascii_hexdigit())
        || !expected.eq_ignore_ascii_case(&actual)
    {
        return api::failure("运行包校验值与更新信息不一致，请重新检查更新。", 1);
    }

    let pending = match manager.prepare(archive) {
        Ok(pending) => pending,
        Err(error) => return api::failure(error.to_string(), 1),
    };
    if !pending.version.is_empty() && pending.version != remote.latest() {
        return api::failure("运行包版本与更新信息不一致。", 1);
    }

    if let Ok(session) = request.session() {
        session.put(PACKAGE_KEY, pending.to_json());
    }

    Json(json!({
        "code": 0,
        "message": "运行包已下载并校验，请确认后安装。",
        "data": { "review": true },
    }))
    .into_response()
}

async fn download_to_temp(url: &str) -> Result<std::path::PathBuf, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(status.as_u16().to_string());
    }

    let bytes = response.bytes().await.map_err(|error| error.to_string())?;
    let path = std::env::temp_dir().join(format!(
        "neoskin-update-{}.zip",
        crate::support::hash::random_hex(8)
    ));
    std::fs::write(&path, &bytes).map_err(|error| error.to_string())?;

    Ok(path)
}

#[laravel::input]
#[validate(anyone)]
pub struct UploadInput {
    #[serde(default)]
    pub package: Option<UploadedFile>,
}

/// `POST /admin/update/upload`：上传 zip 运行包，校验后暂存。
pub async fn upload(form: ValidRequest<UploadInput>) -> laravel::Result<Response> {
    let (body, request) = form.into_parts();
    if let Err(response) = require_super_admin(&request).await? {
        return Ok(response);
    }
    let Some(file) = body.package else {
        return Ok(redirect_with(&request, ERROR_KEY, "请选择 ZIP 运行包。"));
    };
    let is_zip = file
        .client_extension()
        .is_some_and(|value| value.eq_ignore_ascii_case("zip"))
        || file
            .client_content_type()
            .is_some_and(|value| value.contains("zip"));
    if !is_zip {
        return Ok(redirect_with(&request, ERROR_KEY, "请选择 ZIP 运行包。"));
    }

    let manager = update::Manager::new();
    match manager.prepare(file.path()) {
        Ok(pending) => {
            if let Ok(session) = request.session() {
                session.put(PACKAGE_KEY, pending.to_json());
            }
            Ok(redirect_with(
                &request,
                NOTICE_KEY,
                "运行包校验完成，请确认版本与校验值后安装。",
            ))
        }
        Err(error) => Ok(redirect_with(&request, ERROR_KEY, &error.to_string())),
    }
}

/// `POST /admin/update/install`：安装已暂存的运行包。
pub async fn install(request: Request) -> laravel::Result<Response> {
    if let Err(response) = require_super_admin(&request).await? {
        return Ok(response);
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let body: Value = request.parse()?;
    let wants_json = request
        .header("accept")
        .is_some_and(|value| value.contains("application/json"))
        || request.header("x-neoskin-spa").is_some();

    let pending = pending_of(&request);
    let mut id = text_of(&body, "id").trim().to_lowercase();
    // SPA 只拿得到 `package.id`；缺省时用会话里的待安装包。
    if id.is_empty()
        && wants_json
        && let Some(pending) = &pending
    {
        id = pending.id.clone();
    }

    if id.is_empty() {
        return Ok(validation::one(
            "id",
            validation::required(&locale_code, "id"),
        ));
    }
    if id.len() != 32 {
        return Ok(validation::one(
            "id",
            validation::message(&locale_code, "size.string", "id", &[("size", "32")]),
        ));
    }

    let Some(pending) = pending.filter(|pending| pending.id == id) else {
        return Ok(api::forbidden());
    };

    match update::Manager::new().install(&pending) {
        Ok(()) => {
            if let Ok(session) = request.session() {
                session.forget(PACKAGE_KEY);
            }
            let message = "系统程序已更新，版本检查与数据库升级将在后续请求中完成。";
            if wants_json {
                Ok(api::success(message, None))
            } else {
                Ok(redirect_with(&request, NOTICE_KEY, message))
            }
        }
        Err(error) => {
            if wants_json {
                Ok(api::failure(error.to_string(), 1))
            } else {
                Ok(redirect_with(&request, ERROR_KEY, &error.to_string()))
            }
        }
    }
}

/// 把提示写进 session 再 302 回更新页（PHP `redirect()->with()`）。
fn redirect_with(request: &Request, key: &str, message: &str) -> Response {
    if let Ok(session) = request.session() {
        session.put(key, message);
    }

    Redirect::to("/admin/update").into_response()
}
