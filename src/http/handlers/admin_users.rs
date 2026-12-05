//! 管理端用户管理：`/admin/users/*` 与 `/api/admin/users/*`（PHP `UsersManagementController`）。
//!
//! 两条入口共用同一套动作，只在鉴权上分叉：
//!
//! - `/admin/users/*`：session + 管理员（PHP `authorize` + `role:admin`）
//! - `/api/admin/users/*`：Bearer token + `scope:UsersManagement.*` + 管理员
//!
//! PHP 的构造函数中间件在这里是 `guard()`：目标用户与操作者不是同一个人、
//! 且目标权限**不低于**操作者时，一律 403 `{code:1}`。

use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::models::user::{
    PERMISSION_ADMIN, PERMISSION_BANNED, PERMISSION_NORMAL, PERMISSION_SUPER_ADMIN, User,
};
use crate::support::api::{api_admin, require_admin};
use crate::support::{api, i18n, locale, query, storage, validation};

/// 管理端每页条数（PHP `paginate(10)`）。
const PER_PAGE: i64 = 10;
/// 读接口接受的 scope（PHP `scope:UsersManagement.Read,UsersManagement.ReadWrite`）。
const SCOPES_READ: [&str; 2] = ["UsersManagement.Read", "UsersManagement.ReadWrite"];
/// 写接口要求的 scope。
const SCOPES_WRITE: [&str; 1] = ["UsersManagement.ReadWrite"];

/// 与前端 `AdminUser` 契约一致：沿用 Laravel 模型的蛇形字段名。
fn user_json(user: &User) -> Value {
    json!({
        "uid": user.uid,
        "email": user.email,
        "nickname": user.nickname,
        "locale": user.locale,
        "score": user.score,
        "avatar": user.avatar,
        "ip": user.ip,
        "is_dark_mode": user.is_dark_mode,
        "permission": user.permission,
        "last_sign_at": storage::datetime_string(user.last_sign_at),
        "register_at": storage::datetime_string(user.register_at),
        "verified": user.verified,
        "verification_token": user.verification_token,
    })
}

fn not_found() -> Response {
    Json(json!({ "message": "Not Found" }))
        .into_response()
        .with_status(404)
}

/// PHP `json(trans('admin.users.operations.no-permission'), 1)->setStatusCode(403)`。
fn no_permission(locale_code: &str) -> Response {
    api::failure(
        i18n::translate(locale_code, "admin.users.operations.no-permission", None),
        1,
    )
    .with_status(403)
}

fn parse_id(value: &str) -> Option<i64> {
    value.parse::<i64>().ok().filter(|id| *id > 0)
}

/// `GET /admin/users/list` 与 `/api/admin/users` 共用的分页主体。
async fn list_payload(request: &Request) -> laravel::Result<Response> {
    let page = query::page(request, 1);
    let (keyword, pattern) = query::keyword(request);
    let total = User::count_search(&keyword, &pattern).await?;
    let rows = User::page_search(&keyword, &pattern, PER_PAGE, (page - 1) * PER_PAGE).await?;
    let data: Vec<Value> = rows.iter().map(user_json).collect();

    Ok(Json(api::paginate(request, data, total, page, PER_PAGE)).into_response())
}

/// `GET /admin/users/list`：后台页面按 session 取数。
pub async fn list_web(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => list_payload(&request).await,
        Err(response) => Ok(response),
    }
}

/// `GET /api/admin/users`：`scope:UsersManagement.Read/ReadWrite`。
pub async fn list_api(request: Request) -> laravel::Result<Response> {
    match api_admin(&request, &SCOPES_READ).await? {
        Ok(_) => list_payload(&request).await,
        Err(response) => Ok(response),
    }
}

/// 取操作者与目标用户，并做 PHP 构造函数里那道权限比较。
async fn target(
    request: &Request,
    id: Option<i64>,
    scopes: Option<&[&str]>,
) -> laravel::Result<Result<(User, User), Response>> {
    let admin = match scopes {
        Some(scopes) => api_admin(request, scopes).await?,
        None => require_admin(request).await?,
    };
    let admin = match admin {
        Ok(admin) => admin,
        Err(response) => return Ok(Err(response)),
    };
    let locale_code = locale::resolve(request, request.session().ok());

    let Some(id) = id else {
        return Ok(Err(not_found()));
    };
    let Some(target) = User::find_by_id(id).await? else {
        return Ok(Err(not_found()));
    };

    if target.uid != admin.uid && target.permission >= admin.permission {
        return Ok(Err(no_permission(&locale_code)));
    }

    Ok(Ok((admin, target)))
}

/// 请求体里的字符串字段（表单与 JSON 都支持）。
fn text_of(body: &Value, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// 请求体里的整数字段（`"12"` 与 `12` 都算）。
fn int_of(body: &Value, key: &str) -> Option<i64> {
    match body.get(key) {
        Some(Value::Number(number)) => number.as_i64(),
        Some(Value::String(text)) => text.trim().parse::<i64>().ok(),
        Some(Value::Bool(flag)) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn success(locale_code: &str, key: &str, params: Option<&Map<String, Value>>) -> Response {
    api::success(i18n::translate(locale_code, key, params), None)
}

async fn set_email(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let email = text_of(&body, "email").trim().to_string();

    if email.is_empty() {
        return Ok(validation::one(
            "email",
            validation::required(&locale_code, "email"),
        ));
    }
    if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Ok(validation::one(
            "email",
            validation::email(&locale_code, "email"),
        ));
    }
    if email != target.email && User::find_by_email(&email).await?.is_some() {
        return Ok(validation::one(
            "email",
            validation::unique(&locale_code, "email"),
        ));
    }

    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { email: email.as_str() })
        .await?;

    Ok(success(
        &locale_code,
        "admin.users.operations.email.success",
        None,
    ))
}

async fn toggle_verification(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let verified = !target.verified;
    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { verified: verified })
        .await?;

    Ok(success(
        &locale_code,
        "admin.users.operations.verification.success",
        None,
    ))
}

async fn set_nickname(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let nickname = text_of(&body, "nickname").trim().to_string();

    if nickname.is_empty() {
        return Ok(validation::one(
            "nickname",
            validation::required(&locale_code, "nickname"),
        ));
    }

    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { nickname: nickname.as_str() })
        .await?;

    let mut params = Map::new();
    params.insert("new".into(), json!(nickname));

    Ok(success(
        &locale_code,
        "admin.users.operations.nickname.success",
        Some(&params),
    ))
}

async fn set_password(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let password = text_of(&body, "password");

    // PHP: required|string|min:8|max:16。
    if let Some(message) = validation::password_message(&locale_code, "password", &password, 8, 16)
    {
        return Ok(validation::one("password", message));
    }

    let hashed = laravel::hash::make(&password).await?.into_string();
    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { password: hashed.as_str() })
        .await?;

    Ok(success(
        &locale_code,
        "admin.users.operations.password.success",
        None,
    ))
}

async fn set_score(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let Some(score) = int_of(&body, "score") else {
        return Ok(validation::one(
            "score",
            validation::message(&locale_code, "integer", "score", &[]),
        ));
    };

    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { score: score })
        .await?;

    Ok(success(
        &locale_code,
        "admin.users.operations.score.success",
        None,
    ))
}

async fn set_permission(
    admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let body: Value = request.parse()?;
    let Some(permission) = int_of(&body, "permission") else {
        return Ok(validation::one(
            "permission",
            validation::required(&locale_code, "permission"),
        ));
    };
    if ![
        PERMISSION_BANNED,
        PERMISSION_NORMAL,
        PERMISSION_ADMIN,
        PERMISSION_SUPER_ADMIN,
    ]
    .contains(&permission)
    {
        return Ok(validation::one(
            "permission",
            validation::message(&locale_code, "in", "permission", &[]),
        ));
    }
    // 只有超级管理员能授予管理员权限，且不能改自己的权限。
    if permission == PERMISSION_ADMIN && admin.permission < PERMISSION_SUPER_ADMIN {
        return Ok(no_permission(&locale_code));
    }
    if target.uid == admin.uid {
        return Ok(no_permission(&locale_code));
    }

    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { permission: permission })
        .await?;

    Ok(success(
        &locale_code,
        "admin.users.operations.permission",
        None,
    ))
}

async fn destroy(target: &User, request: &Request) -> laravel::Result<Response> {
    let locale_code = locale::resolve(request, request.session().ok());
    let uid = target.uid;
    // 与 PHP 一致：只删 `users` 行（角色/衣柜留作孤儿，由管理员自行清理）。
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .delete()
        .await?;

    Ok(success(
        &locale_code,
        "admin.users.operations.delete.success",
        None,
    ))
}

/// 写动作签名统一成 `(admin, target, request)`；忽略操作者的直接用 `_admin`。
async fn email_action(
    _admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    set_email(target, request).await
}

async fn verification_action(
    _admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    toggle_verification(target, request).await
}

async fn nickname_action(
    _admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    set_nickname(target, request).await
}

async fn password_action(
    _admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    set_password(target, request).await
}

async fn score_action(
    _admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    set_score(target, request).await
}

async fn permission_action(
    admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    set_permission(admin, target, request).await
}

async fn delete_action(
    _admin: &User,
    target: &User,
    request: &Request,
) -> laravel::Result<Response> {
    destroy(target, request).await
}

/// `PUT /admin/users/{user}/email`。
pub async fn email_web(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), None).await? {
        Ok((admin, target)) => email_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /admin/users/{user}/verification`（切换验证状态）。
pub async fn verification_web(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), None).await? {
        Ok((admin, target)) => verification_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /admin/users/{user}/nickname`。
pub async fn nickname_web(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), None).await? {
        Ok((admin, target)) => nickname_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /admin/users/{user}/password`。
pub async fn password_web(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), None).await? {
        Ok((admin, target)) => password_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /admin/users/{user}/score`。
pub async fn score_web(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), None).await? {
        Ok((admin, target)) => score_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /admin/users/{user}/permission`。
pub async fn permission_web(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), None).await? {
        Ok((admin, target)) => permission_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `DELETE /admin/users/{user}`。
pub async fn delete_web(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), None).await? {
        Ok((admin, target)) => delete_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /api/admin/users/{user}/email`。
pub async fn email_api(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), Some(&SCOPES_WRITE)).await? {
        Ok((admin, target)) => email_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /api/admin/users/{user}/verification`。
pub async fn verification_api(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), Some(&SCOPES_WRITE)).await? {
        Ok((admin, target)) => verification_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /api/admin/users/{user}/nickname`。
pub async fn nickname_api(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), Some(&SCOPES_WRITE)).await? {
        Ok((admin, target)) => nickname_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /api/admin/users/{user}/password`。
pub async fn password_api(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), Some(&SCOPES_WRITE)).await? {
        Ok((admin, target)) => password_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /api/admin/users/{user}/score`。
pub async fn score_api(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), Some(&SCOPES_WRITE)).await? {
        Ok((admin, target)) => score_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `PUT /api/admin/users/{user}/permission`。
pub async fn permission_api(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), Some(&SCOPES_WRITE)).await? {
        Ok((admin, target)) => permission_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}

/// `DELETE /api/admin/users/{user}`。
pub async fn delete_api(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match target(&request, parse_id(&id), Some(&SCOPES_WRITE)).await? {
        Ok((admin, target)) => delete_action(&admin, &target, &request).await,
        Err(response) => Ok(response),
    }
}
