//! 管理端翻译管理：`/admin/i18n/*`（PHP `TranslationsController`）。
//!
//! 这一页维护 `language_lines` 表，也就是 `Spatie\TranslationLoader` 的覆盖项：
//! 行里的 `text` 是 `{locale: 文本}` 的 JSON，写入时只覆盖当前语言那一项
//! （PHP `setTranslation($app->getLocale(), $text)`）。
//!
//! PHP 在分组为 `front-end` 时会调 `JavaScript::resetTime()` 让 `/lang/xx.js`
//! 重新生成；Rust 的 [`crate::http::handlers::lang`] 每次请求都现读文件、
//! 没有编译缓存，所以这里不需要额外动作。

use laravel::prelude::*;
use laravel::validation::{Rules, ValidatesRequest};
use serde_json::{Value, json};

use crate::models::language_line::{LanguageLine, merge_translation, translations};
use crate::support::api::{require_admin, success};
use crate::support::{i18n, locale, query, storage, validation};

/// 管理端每页条数（PHP `paginate(10)`）。
const PER_PAGE: i64 = 10;

fn not_found() -> Response {
    Json(json!({ "message": "Not Found" }))
        .into_response()
        .with_status(404)
}

/// 一行 `LanguageLine` 的 JSON（`text` 是对象，与 PHP 的 `array` cast 一致）。
fn line_json(line: &LanguageLine) -> Value {
    json!({
        "id": line.id,
        "group": line.group,
        "key": line.key,
        "text": Value::Object(translations(&line.text)),
        "created_at": datetime_of(line.created_at),
        "updated_at": datetime_of(line.updated_at),
    })
}

fn datetime_of(value: Option<laravel::time::civil::DateTime>) -> Value {
    match value {
        Some(value) => json!(storage::datetime_string(value)),
        None => Value::Null,
    }
}

fn parse_id(value: &str) -> Option<i64> {
    value.parse::<i64>().ok().filter(|id| *id > 0)
}

/// `GET /admin/i18n`：管理端 SPA 壳。
pub async fn page(request: Request) -> laravel::Result<Response> {
    crate::http::handlers::admin::page_shell(request).await
}

/// `GET /admin/i18n/list`：分页列表（新的在前）。
pub async fn list(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let page = query::page(&request, 1);
    let total = LanguageLine::count().await?;
    let rows = LanguageLine::page(PER_PAGE as u64, ((page - 1) * PER_PAGE).max(0) as u64).await?;
    let data: Vec<Value> = rows.iter().map(line_json).collect();

    Ok(Json(crate::support::api::paginate(
        &request, data, total, page, PER_PAGE,
    ))
    .into_response())
}

/// `POST /admin/i18n`：新增条目，成功后半路 302 回列表页。
pub async fn create(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let locale_code = locale::resolve(&request, request.session().ok());
    let body: CreateInput = request.validate().await?;
    let group = body.group.as_deref().unwrap_or_default().trim().to_string();
    let key = body.key.as_deref().unwrap_or_default().trim().to_string();
    let text = body.text.unwrap_or_default();

    let now = storage::now_datetime();
    LanguageLine::create(
        &group,
        &key,
        &merge_translation("", &locale_code, &text),
        now,
    )
    .await?;

    request.session()?.put("success", true);

    Ok(Redirect::to("/admin/i18n").into_response())
}

/// `PUT /admin/i18n/{line}`：只改当前语言那一项。
pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let Some(id) = parse_id(&id) else {
        return Ok(not_found());
    };
    let Some(line) = LanguageLine::find(id).await? else {
        return Ok(not_found());
    };

    let locale_code = locale::resolve(&request, request.session().ok());
    let body: UpdateInput = request.validate().await?;
    let text = body.text.unwrap_or_default();

    let merged = merge_translation(&line.text, &locale_code, &text);
    LanguageLine::set_text(line.id, &merged, storage::now_datetime()).await?;

    Ok(success(
        i18n::translate(&locale_code, "admin.i18n.updated", None),
        None,
    ))
}

/// `DELETE /admin/i18n/{line}`。
pub async fn delete(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let Some(id) = parse_id(&id) else {
        return Ok(not_found());
    };
    let Some(line) = LanguageLine::find(id).await? else {
        return Ok(not_found());
    };

    LanguageLine::delete(line.id).await?;

    let locale_code = locale::resolve(&request, request.session().ok());

    Ok(success(
        i18n::translate(&locale_code, "admin.i18n.deleted", None),
        None,
    ))
}

/// 新增条目的输入（PHP：`group` / `key` / `text` 三条都是 `required|string`）。
#[laravel::input]
pub struct CreateInput {
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

/// [`validation::func`] 闭包的返回类型别名。
type FuncCheck =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<String>, String>> + Send>>;

/// 去空白后必填的判定闭包（PHP `required|string`）。
fn required_after_trim(
    field: &'static str,
    locale_code: String,
) -> impl Fn(String) -> FuncCheck + Send + Sync + 'static {
    move |value| {
        let locale_code = locale_code.clone();
        Box::pin(async move {
            if value.trim().is_empty() {
                Ok::<Option<String>, String>(Some(validation::required(&locale_code, field)))
            } else {
                Ok(None)
            }
        })
    }
}

impl ValidatesRequest for CreateInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());
        let vr = validation::Vr::for_request(request);

        Ok(validation::rules()
            .field(
                "group",
                [
                    vr.required("group"),
                    validation::func(required_after_trim("group", locale_code.clone())),
                ],
            )
            .field(
                "key",
                [
                    vr.required("key"),
                    validation::func(required_after_trim("key", locale_code.clone())),
                ],
            )
            .field(
                "text",
                [
                    vr.required("text"),
                    validation::func(required_after_trim("text", locale_code.clone())),
                ],
            ))
    }
}

/// 更新条目的输入（只改当前语言那一项）。
#[laravel::input]
pub struct UpdateInput {
    #[serde(default)]
    pub text: Option<String>,
}

impl ValidatesRequest for UpdateInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());
        let vr = validation::Vr::for_request(request);

        Ok(validation::rules().field(
            "text",
            [
                vr.required("text"),
                validation::func(required_after_trim("text", locale_code.clone())),
            ],
        ))
    }
}
