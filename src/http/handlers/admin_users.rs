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
use laravel::validation::{
    Field, InputValue, Rule, RuleError, Rules, ValidatesRequest, ValidationRule,
};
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

fn success(locale_code: &str, key: &str, params: Option<&Map<String, Value>>) -> Response {
    api::success(i18n::translate(locale_code, key, params), None)
}

/// 按当前请求构建 `Vr` 规则工厂。
fn vr(request: &Request) -> validation::Vr {
    validation::Vr::for_request(request)
}

/// 输入值里的整数（`12` 与 `"12"` 都算）。
fn int_of(value: Option<&InputValue>) -> Option<i64> {
    let value = value?;
    if let Some(number) = value.as_number() {
        number.as_i64()
    } else if let Some(text) = value.as_str() {
        text.trim().parse::<i64>().ok()
    } else {
        value.as_bool().map(i64::from)
    }
}

/// 修改邮箱的输入。
#[laravel::input]
pub struct SetEmailInput {
    #[serde(default)]
    pub email: Option<String>,
}

/// 邮箱规则：去空白后校验格式与唯一（放行目标用户当前邮箱）。
struct EmailRule {
    locale: String,
    target_uid: i64,
}

impl ValidationRule for EmailRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(email) = field.value.and_then(InputValue::as_str).map(str::trim) else {
            return Ok(()); // 缺失交给 required
        };
        if email.is_empty() {
            return Err(RuleError::invalid(validation::required(
                &self.locale,
                "email",
            )));
        }
        if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
            return Err(RuleError::invalid(validation::email(&self.locale, "email")));
        }
        if let Some(owner) = User::find_by_email(email).await?
            && owner.uid != self.target_uid
        {
            return Err(RuleError::invalid(validation::unique(
                &self.locale,
                "email",
            )));
        }

        Ok(())
    }
}

impl ValidatesRequest for SetEmailInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let target_uid = request
            .route("user")
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or_default();

        Ok(validation::rules().field(
            "email",
            [
                vr(request).required("email"),
                Rule::custom(EmailRule {
                    locale: locale::resolve(request, request.session().ok()),
                    target_uid,
                }),
            ],
        ))
    }
}

/// 修改昵称的输入。
#[laravel::input]
pub struct SetNicknameInput {
    #[serde(default)]
    pub nickname: Option<String>,
}

/// 昵称规则：去空白后 required。
struct NicknameRule {
    locale: String,
}

impl ValidationRule for NicknameRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(nickname) = field.value.and_then(InputValue::as_str).map(str::trim) else {
            return Ok(()); // 缺失交给 required
        };
        if nickname.is_empty() {
            Err(RuleError::invalid(validation::required(
                &self.locale,
                "nickname",
            )))
        } else {
            Ok(())
        }
    }
}

impl ValidatesRequest for SetNicknameInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules().field(
            "nickname",
            [
                vr(request).required("nickname"),
                Rule::custom(NicknameRule {
                    locale: locale::resolve(request, request.session().ok()),
                }),
            ],
        ))
    }
}

/// 修改密码的输入（PHP `required|string|min:8|max:16`）。
#[laravel::input]
pub struct SetPasswordInput {
    #[serde(default)]
    pub password: Option<String>,
}

impl ValidatesRequest for SetPasswordInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = vr(request);

        Ok(validation::rules().field(
            "password",
            [
                vr.required("password"),
                vr.min_string("password", 8),
                vr.max_string("password", 16),
            ],
        ))
    }
}

/// 修改积分的输入（当前实现：不可解析一律报 integer）。
#[laravel::input]
pub struct SetScoreInput {
    #[serde(default)]
    pub score: Option<Value>,
}

/// 积分规则：可解析为整数。
struct ScoreRule {
    locale: String,
}

impl ValidationRule for ScoreRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        if int_of(field.value).is_none() {
            Err(RuleError::invalid(validation::message(
                &self.locale,
                "integer",
                "score",
                &[],
            )))
        } else {
            Ok(())
        }
    }
}

impl ValidatesRequest for SetScoreInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules().field(
            "score",
            [Rule::custom(ScoreRule {
                locale: locale::resolve(request, request.session().ok()),
            })],
        ))
    }
}

/// 修改权限的输入。
#[laravel::input]
pub struct SetPermissionInput {
    #[serde(default)]
    pub permission: Option<Value>,
}

/// 权限规则：缺失或不可解析报 required，越界报 in。
struct PermissionRule {
    locale: String,
}

impl ValidationRule for PermissionRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(permission) = int_of(field.value) else {
            return Err(RuleError::invalid(validation::required(
                &self.locale,
                "permission",
            )));
        };
        if ![
            PERMISSION_BANNED,
            PERMISSION_NORMAL,
            PERMISSION_ADMIN,
            PERMISSION_SUPER_ADMIN,
        ]
        .contains(&permission)
        {
            return Err(RuleError::invalid(validation::message(
                &self.locale,
                "in",
                "permission",
                &[],
            )));
        }

        Ok(())
    }
}

impl ValidatesRequest for SetPermissionInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules().field(
            "permission",
            [Rule::custom(PermissionRule {
                locale: locale::resolve(request, request.session().ok()),
            })],
        ))
    }
}

async fn set_email(target: &User, request: &Request) -> laravel::Result<Response> {
    let input: SetEmailInput = request.validate().await?;
    let email = input
        .email
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();

    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { email: email.as_str() })
        .await?;

    let locale_code = locale::resolve(request, request.session().ok());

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
    let input: SetNicknameInput = request.validate().await?;
    let nickname = input
        .nickname
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();

    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { nickname: nickname.as_str() })
        .await?;

    let locale_code = locale::resolve(request, request.session().ok());
    let mut params = Map::new();
    params.insert("new".into(), json!(nickname));

    Ok(success(
        &locale_code,
        "admin.users.operations.nickname.success",
        Some(&params),
    ))
}

async fn set_password(target: &User, request: &Request) -> laravel::Result<Response> {
    let input: SetPasswordInput = request.validate().await?;
    let password = input.password.unwrap_or_default();

    let hashed = laravel::hash::make(&password).await?.into_string();
    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { password: hashed.as_str() })
        .await?;

    let locale_code = locale::resolve(request, request.session().ok());

    Ok(success(
        &locale_code,
        "admin.users.operations.password.success",
        None,
    ))
}

async fn set_score(target: &User, request: &Request) -> laravel::Result<Response> {
    let input: SetScoreInput = request.validate().await?;
    // ScoreRule 已保证可解析为整数。
    let score = match &input.score {
        Some(Value::Number(number)) => number.as_i64().unwrap_or_default(),
        Some(Value::String(text)) => text.trim().parse::<i64>().unwrap_or_default(),
        Some(Value::Bool(flag)) => i64::from(*flag),
        _ => 0,
    };

    let uid = target.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { score: score })
        .await?;

    let locale_code = locale::resolve(request, request.session().ok());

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
    let input: SetPermissionInput = request.validate().await?;
    // PermissionRule 已保证落在合法取值内。
    let permission = match &input.permission {
        Some(Value::Number(number)) => number.as_i64().unwrap_or_default(),
        Some(Value::String(text)) => text.trim().parse::<i64>().unwrap_or_default(),
        Some(Value::Bool(flag)) => i64::from(*flag),
        _ => 0,
    };

    let locale_code = locale::resolve(request, request.session().ok());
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
