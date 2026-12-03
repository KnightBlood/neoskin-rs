//! `/api/*` 的通用响应与鉴权辅助。
//!
//! 与 PHP 的两种风格严格区分：
//!
//! - `json($message, $code, $data)` 包裹式：`/api/user`、`/auth/*`（`support::api::success/failure`）
//! - Laravel 原生式：`/api/players`、`/api/closet` 直接返回数组或分页器对象，
//!   未登录时是 `{"message":"Unauthenticated."}` 而不是 `{"code":..}`。
//!
//! 这里只放第二种；包裹式的响应仍由各处理器就地拼装。

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::models::user::User;
use crate::support::auth;

/// 未登录响应（Laravel `Authenticate` 中间件的形状）。
pub fn unauthenticated() -> Response {
    Json(json!({ "message": "Unauthenticated." }))
        .into_response()
        .with_status(401)
}

/// 取当前登录用户；未登录返回 401。
///
/// 目前只走 Session / 记住我；Bearer token 与 scope 校验见 [`api_admin`]。
pub async fn require_user(request: &Request) -> laravel::Result<Result<User, Response>> {
    Ok(match auth::current_user(request).await? {
        Some(user) => Ok(user),
        None => Err(unauthenticated()),
    })
}

/// 非管理员（PHP `role:admin` 的 403）。
pub fn forbidden() -> Response {
    Json(json!({ "message": "Forbidden" }))
        .into_response()
        .with_status(403)
}

/// 管理端页面与共享前端端点：登录 + `permission == admin`（PHP `authorize` + `role:admin`）。
pub async fn require_admin(request: &Request) -> laravel::Result<Result<User, Response>> {
    let Some(user) = auth::current_user(request).await? else {
        return Ok(Err(unauthenticated()));
    };

    Ok(if user.is_admin() {
        Ok(user)
    } else {
        Err(forbidden())
    })
}

/// `/api/admin/*` 的前置：scope 校验之后再确认管理员身份
/// （PHP 的 `auth:oauth` + `role:admin` + `scope:*` 三层中间件）。
pub async fn api_admin(
    request: &Request,
    scopes: &[&str],
) -> laravel::Result<Result<User, Response>> {
    let actor = match crate::support::oauth::authorize(request, scopes).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(Err(response)),
    };

    let Some(user) = actor.user().await? else {
        return Ok(Err(unauthenticated()));
    };

    Ok(if user.is_admin() {
        Ok(user)
    } else {
        Err(forbidden())
    })
}

/// `require_verification` 打开且用户未验证时的 403（PHP `verified` 中间件）。
pub async fn require_verified(user: &User, locale_code: &str) -> laravel::Result<Option<Response>> {
    if user.verified || !crate::support::options::bool_or("require_verification", false).await? {
        return Ok(None);
    }

    Ok(Some(
        Json(json!({
            "message": crate::support::i18n::translate(locale_code, "auth.check.verified", None),
        }))
        .into_response()
        .with_status(403),
    ))
}

/// `json($message, 0, $data)`。
pub fn success(message: impl Into<String>, data: Option<Value>) -> Response {
    let mut body = Map::new();
    body.insert("code".into(), json!(0));
    body.insert("message".into(), json!(message.into()));
    if let Some(data) = data {
        body.insert("data".into(), data);
    }

    Json(Value::Object(body)).into_response()
}

/// `json($message, $code)`。
pub fn failure(message: impl Into<String>, code: i64) -> Response {
    Json(json!({ "code": code, "message": message.into() })).into_response()
}

/// Laravel `LengthAwarePaginator` 的 JSON 结构（`toArray()`）。
///
/// `path` 用请求的真实 origin + 路径，而不是 `APP_URL`：四端共库时
/// `APP_URL` 可能与实际访问地址不一致，前端却要用 `links` 直接跳转。
pub fn paginate(
    request: &Request,
    items: Vec<Value>,
    total: i64,
    page: i64,
    per_page: i64,
) -> Value {
    let last_page = if per_page <= 0 {
        1
    } else {
        ((total + per_page - 1) / per_page).max(1)
    };
    let page = page.clamp(1, last_page);
    let base = format!("{}{}", request.origin(), request.path());
    let url = |page: i64| format!("{base}?page={page}");

    let mut links = Vec::with_capacity(last_page as usize + 2);
    links.push(json!({
        "url": (page > 1).then(|| url(page - 1)),
        "label": "&laquo; Previous",
        "active": false,
    }));
    for index in 1..=last_page {
        links.push(json!({
            "url": url(index),
            "label": index.to_string(),
            "active": index == page,
        }));
    }
    links.push(json!({
        "url": (page < last_page).then(|| url(page + 1)),
        "label": "Next &raquo;",
        "active": false,
    }));

    let from = (!items.is_empty()).then(|| (page - 1) * per_page + 1);
    let to = (!items.is_empty()).then(|| (page - 1) * per_page + items.len() as i64);

    json!({
        "current_page": page,
        "data": items,
        "first_page_url": url(1),
        "from": from,
        "last_page": last_page,
        "last_page_url": url(last_page),
        "links": links,
        "next_page_url": (page < last_page).then(|| url(page + 1)),
        "path": base,
        "per_page": per_page,
        "prev_page_url": (page > 1).then(|| url(page - 1)),
        "to": to,
        "total": total,
    })
}
