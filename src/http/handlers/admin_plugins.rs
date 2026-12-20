//! 管理端插件管理：`/admin/plugins/*`（PHP `PluginController` + `MarketController`）。
//!
//! Rust 端不执行 PHP 插件本体，只做「目录 + 清单」层面的管理（同 Go 端）：
//! 列表、启用/禁用、删除、读 README、上传/下载安装，以及插件市场。
//! 配置页（`config/{name}`）需要插件自己的 PHP 代码，固定 404。

use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::validation::{
    Field, Rule, RuleError, Rules, ValidRequest, ValidatesRequest, ValidationRule,
};
use serde_json::{Value, json};

use crate::http::handlers::admin;
use crate::support::api::require_admin;
use crate::support::plugin::{DEFAULT_REGISTRY, Manager, MarketPackage, REGISTRY_LOCALES};
use crate::support::{api, i18n, locale, markdown, options, plugin, semver, validation};

fn text_of(body: &Value, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn not_found(message: String) -> Response {
    message.into_response().with_status(404)
}

/// 标题/描述在 PHP 里会先过 `trans()`（插件自带的语言包）；Rust 读不到插件语言包，
/// 未命中时 `translate` 原样返回键名，正好等价。
fn translated(locale_code: &str, text: Option<&str>) -> Value {
    json!(i18n::translate(locale_code, text.unwrap_or_default(), None))
}

async fn manager() -> Manager {
    Manager::new()
}

/// 超管才允许安装/上传（PHP `role:super-admin`）。
async fn require_super_admin(request: &Request) -> laravel::Result<Result<(), Response>> {
    match require_admin(request).await? {
        Ok(user) if user.is_super_admin() => Ok(Ok(())),
        Ok(_) => Ok(Err(api::forbidden())),
        Err(response) => Ok(Err(response)),
    }
}

/// `GET /admin/plugins/data`：后台插件卡片的数据。
pub async fn data(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let manager = manager().await;
    let mut payload = Vec::new();

    for item in manager.all().await? {
        let has_readme = manager.readme(&item).is_some();
        payload.push(json!({
            "name": item.manifest.name,
            "title": translated(&locale_code, Some(&item.manifest.title)),
            "description": translated(&locale_code, item.manifest.description.as_deref()),
            "version": item.manifest.version,
            "enabled": item.enabled,
            // 插件配置页要执行插件自己的代码，Rust 端不支持。
            "readme": has_readme,
            "config": false,
            "icon": item.manifest.icon(),
        }));
    }

    Ok(Json(Value::Array(payload)).into_response())
}

/// `GET /admin/plugins/manage`：管理端 SPA 壳。
pub async fn manage_page(request: Request) -> laravel::Result<Response> {
    admin::page_shell(request).await
}

/// `POST /admin/plugins/manage`：`action` = enable / disable / delete。
pub async fn manage(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let body: Value = request.parse()?;
    let name = text_of(&body, "name");
    let action = text_of(&body, "action");

    let manager = manager().await;
    let Some(item) = manager.find(&name).await? else {
        return Ok(api::failure(
            i18n::translate(&locale_code, "admin.plugins.operations.not-found", None),
            1,
        ));
    };
    let title = i18n::translate(&locale_code, &item.manifest.title, None);

    match action.as_str() {
        "enable" => {
            let reasons = manager.unresolved(&locale_code, &item).await?;
            if !reasons.is_empty() {
                return Ok(Json(json!({
                    "code": 1,
                    "message": i18n::translate(
                        &locale_code,
                        "admin.plugins.operations.unsatisfied.notice",
                        None,
                    ),
                    "data": { "reason": reasons },
                }))
                .into_response());
            }

            manager.set_enabled(&name, true).await?;
            Ok(api::success(
                i18n::translate_params(
                    &locale_code,
                    "admin.plugins.operations.enabled",
                    &[("plugin", title)],
                ),
                None,
            ))
        }
        "disable" => {
            manager.set_enabled(&name, false).await?;
            Ok(api::success(
                i18n::translate_params(
                    &locale_code,
                    "admin.plugins.operations.disabled",
                    &[("plugin", title)],
                ),
                None,
            ))
        }
        "delete" => {
            manager.delete(&name).await?;
            Ok(api::success(
                i18n::translate(&locale_code, "admin.plugins.operations.deleted", None),
                None,
            ))
        }
        _ => Ok(api::failure(
            i18n::translate(&locale_code, "admin.invalid-action", None),
            1,
        )),
    }
}

/// `GET /admin/plugins/readme/{name}`：把 README 渲染成一张独立页面。
pub async fn readme(Params(name): Params<String>, request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let manager = manager().await;

    let content = match manager.find(&name).await? {
        Some(item) => manager.readme(&item),
        None => None,
    };
    let Some(content) = content else {
        return Ok(not_found(i18n::translate(
            &locale_code,
            "admin.plugins.operations.no-readme-notice",
            None,
        )));
    };

    let title = i18n::translate(&locale_code, "admin.plugins.readme", None);
    let back = i18n::translate(&locale_code, "general.back", None);
    let page = format!(
        "<!DOCTYPE html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{} · {}</title>\
         <style>\
         body{{font-family:system-ui,-apple-system,'Segoe UI',sans-serif;margin:0;padding:2rem;\
         background:#f4f6f9;color:#212529;line-height:1.6}}\
         .card{{max-width:56rem;margin:0 auto;background:#fff;border-radius:.5rem;\
         box-shadow:0 0 1px rgba(0,0,0,.125),0 1px 3px rgba(0,0,0,.2)}}\
         .card-header{{padding:.75rem 1.25rem;border-bottom:1px solid rgba(0,0,0,.125);font-weight:600}}\
         .card-body{{padding:1.25rem}}\
         .card-footer{{padding:.75rem 1.25rem;border-top:1px solid rgba(0,0,0,.125)}}\
         pre{{background:#282c34;color:#abb2bf;padding:1rem;border-radius:.375rem;overflow:auto}}\
         code{{font-family:ui-monospace,SFMono-Regular,Menlo,monospace}}\
         table{{border-collapse:collapse}}td,th{{border:1px solid #dee2e6;padding:.4rem .6rem}}\
         img{{max-width:100%}}\
         button{{font:inherit;padding:.4rem 1rem;border:0;border-radius:.25rem;\
         background:#007bff;color:#fff;cursor:pointer}}\
         </style></head><body><div class=\"card\">\
         <div class=\"card-header\">{}</div>\
         <div class=\"card-body\">{}</div>\
         <div class=\"card-footer\"><button onclick=\"history.back()\">{}</button></div>\
         </div></body></html>",
        name,
        title,
        title,
        markdown::render(&content),
        back
    );

    Ok(page.with_header("content-type", "text/html; charset=utf-8"))
}

/// `ANY /admin/plugins/config/{name}`：配置页需要执行插件代码，固定 404。
pub async fn config(Params(_name): Params<String>, request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let locale_code = locale::resolve(&request, request.session().ok());

    Ok(not_found(i18n::translate(
        &locale_code,
        "admin.plugins.operations.no-config-notice",
        None,
    )))
}

/// 上传安装的输入（PHP `required|file|mimetypes:application/zip`）。
#[laravel::input]
pub struct UploadInput {
    #[serde(default)]
    pub file: Option<UploadedFile>,
}

/// zip 文件规则：客户端类型或扩展名须是 zip。
struct ZipRule {
    locale: String,
}

impl ValidationRule for ZipRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(file) = field
            .value
            .and_then(laravel::validation::InputValue::as_file)
        else {
            return Ok(()); // 缺失交给 required
        };
        let is_zip = file
            .client_content_type()
            .is_some_and(|value| value.contains("zip"))
            || file
                .extension()
                .is_some_and(|value| value.eq_ignore_ascii_case("zip"));
        if is_zip {
            Ok(())
        } else {
            Err(RuleError::invalid(validation::message(
                &self.locale,
                "mimes",
                "file",
                &[("values", "zip")],
            )))
        }
    }
}

impl ValidatesRequest for UploadInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules().field(
            "file",
            [
                validation::Vr::for_request(request).required("file"),
                Rule::custom(ZipRule {
                    locale: locale::resolve(request, request.session().ok()),
                }),
            ],
        ))
    }
}

/// `POST /admin/plugins/upload`：上传 zip 安装（超管）。
pub async fn upload(form: ValidRequest<UploadInput>) -> laravel::Result<Response> {
    let (body, request) = form.into_parts();
    if let Err(response) = require_super_admin(&request).await? {
        return Ok(response);
    }
    let locale_code = locale::resolve(&request, request.session().ok());

    let Some(file) = body.file else {
        return Ok(validation::one(
            "file",
            validation::required(&locale_code, "file"),
        ));
    };

    let manager = manager().await;
    if let Err(error) = manager.extract_zip(file.path()) {
        return Ok(api::failure(error.to_string(), 1));
    }

    Ok(api::success(
        i18n::translate(&locale_code, "admin.plugins.market.install-success", None),
        None,
    ))
}

/// 远程安装的输入（PHP `required|url`）。
#[laravel::input]
pub struct WgetInput {
    #[serde(default)]
    pub url: Option<String>,
}

impl ValidatesRequest for WgetInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());

        Ok(validation::rules().field(
            "url",
            [
                validation::Vr::for_request(request).required("url"),
                validation::Vr::for_request(request).func(move |value| {
                    let locale_code = locale_code.clone();
                    Box::pin(async move {
                        let url = value.trim();
                        if url.is_empty() {
                            Ok::<Option<String>, String>(Some(validation::required(
                                &locale_code,
                                "url",
                            )))
                        } else if !url.starts_with("http://") && !url.starts_with("https://") {
                            Ok(Some(validation::message(&locale_code, "url", "url", &[])))
                        } else {
                            Ok(None)
                        }
                    })
                }),
            ],
        ))
    }
}

/// `POST /admin/plugins/wget`：远程 zip 安装（超管）。
pub async fn wget(request: Request) -> laravel::Result<Response> {
    if let Err(response) = require_super_admin(&request).await? {
        return Ok(response);
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let body: WgetInput = request.validate().await?;
    let url = body.url.as_deref().unwrap_or_default().trim().to_string();

    let manager = manager().await;
    if let Err(error) = manager.download_and_install(&url).await {
        return Ok(api::failure(
            i18n::translate_params(
                &locale_code,
                "admin.download.errors.download",
                &[("error", error.to_string())],
            ),
            1,
        ));
    }

    Ok(api::success(
        i18n::translate(&locale_code, "admin.plugins.market.install-success", None),
        None,
    ))
}

/// `GET /admin/plugins/market`：市场 SPA 壳。
pub async fn market_page(request: Request) -> laravel::Result<Response> {
    admin::page_shell(request).await
}

/// 市场源地址：`plugins_registry` 选项优先，否则用默认源。
async fn registry() -> laravel::Result<String> {
    let value = options::string_or("plugins_registry", "").await?;

    Ok(if value.trim().is_empty() {
        DEFAULT_REGISTRY.to_string()
    } else {
        value
    })
}

/// 市场注册表里的语言：不在支持列表里就用 fallback（`en`）。
fn registry_lang(locale_code: &str) -> &'static str {
    REGISTRY_LOCALES
        .iter()
        .copied()
        .find(|code| *code == locale_code)
        .unwrap_or("en")
}

/// `GET /admin/plugins/market/list`。
pub async fn market_list(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let manager = manager().await;
    let registry = registry().await?;

    let packages = match plugin::fetch_registry_cached(&registry, registry_lang(&locale_code)).await
    {
        Ok(packages) => packages,
        Err(error) => {
            return Ok(api::failure(
                i18n::translate_params(
                    &locale_code,
                    "admin.plugins.market.connection-error",
                    &[("error", error.to_string())],
                ),
                1,
            ));
        }
    };

    let installed_plugins = manager.all().await?;
    let mut payload = Vec::new();
    for package in &packages {
        let current = installed_plugins
            .iter()
            .find(|item| item.manifest.name == package.name);
        let (installed, can_update) = match current {
            Some(item) => (
                json!(item.manifest.version),
                semver::satisfies(&package.version, &format!(">{}", item.manifest.version)),
            ),
            None => (json!(false), false),
        };

        // 市场条目还没落盘，依赖检查用清单里的 require 直接算。
        let unsatisfied = manager.unsatisfied(&fake_plugin(package)).await?;

        payload.push(json!({
            "name": package.name,
            "title": translated(&locale_code, Some(&package.title)),
            "description": translated(&locale_code, package.description.as_deref()),
            "version": package.version,
            "readme": package.readme,
            "dist": { "url": package.download_url() },
            "require": package.require,
            "dependencies": {
                "all": package.require,
                "unsatisfied": unsatisfied,
            },
            "installed": installed,
            "can_update": can_update,
        }));
    }

    Ok(Json(Value::Array(payload)).into_response())
}

/// `POST /admin/plugins/market/download`：从市场安装。
pub async fn market_download(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let locale_code = locale::resolve(&request, request.session().ok());
    let body: Value = request.parse()?;
    let name = text_of(&body, "name");

    let manager = manager().await;
    let registry = registry().await?;
    let packages = match plugin::fetch_registry_cached(&registry, registry_lang(&locale_code)).await
    {
        Ok(packages) => packages,
        Err(error) => {
            return Ok(api::failure(
                i18n::translate_params(
                    &locale_code,
                    "admin.plugins.market.connection-error",
                    &[("error", error.to_string())],
                ),
                1,
            ));
        }
    };

    let Some(package) = packages.iter().find(|item| item.name == name) else {
        return Ok(api::failure(
            i18n::translate_params(
                &locale_code,
                "admin.plugins.market.non-existent",
                &[("plugin", name)],
            ),
            1,
        ));
    };

    // 依赖与冲突先算一遍（PHP 在这里拦下不满足的插件）。
    let fake = fake_plugin(package);
    let unsatisfied = manager.unsatisfied(&fake).await?;
    let conflicts = manager.conflicts_of(&fake).await?;
    if !unsatisfied.is_empty() || !conflicts.is_empty() {
        let installed = manager.all().await?;
        let reasons = plugin::format_unresolved(&locale_code, &installed, &unsatisfied, &conflicts);

        return Ok(Json(json!({
            "code": 1,
            "message": i18n::translate(&locale_code, "admin.plugins.market.unresolved", None),
            "data": { "reason": reasons },
        }))
        .into_response());
    }

    let Some(url) = package.download_url() else {
        return Ok(api::failure(
            i18n::translate_params(
                &locale_code,
                "admin.download.errors.download",
                &[("error", "缺少下载地址".to_string())],
            ),
            1,
        ));
    };

    if let Err(error) = manager.download_and_install(url).await {
        return Ok(api::failure(
            i18n::translate_params(
                &locale_code,
                "admin.download.errors.download",
                &[("error", error.to_string())],
            ),
            1,
        ));
    }

    Ok(api::success(
        i18n::translate(&locale_code, "admin.plugins.market.install-success", None),
        None,
    ))
}

/// 市场条目 → 假的 [`plugin::Plugin`]，只用于依赖检查。
fn fake_plugin(package: &MarketPackage) -> plugin::Plugin {
    plugin::Plugin {
        dir: std::path::PathBuf::new(),
        manifest: plugin::Manifest {
            name: package.name.clone(),
            title: package.title.clone(),
            description: package.description.clone(),
            version: package.version.clone(),
            readme: package.readme.clone(),
            // 透传市场清单的 conflicts，否则下载前的冲突检查形同虚设。
            enchants: package.enchants.clone(),
            require: package.require.clone(),
        },
        enabled: false,
    }
}
