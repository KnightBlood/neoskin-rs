//! 认证端点：登录 / 登出 / 注册 / 当前用户 / 验证码。
//!
//! 响应结构与 PHP `AuthController` 一致：`{"code": 0|1|2|3, "message": ..., "data": ...}`。

use laravel::db;
use laravel::prelude::*;
use laravel::validation::{Rules, ValidatesRequest};
use serde_json::{Map, Value, json};

use crate::models::player::Player;
use crate::models::user::User;
use crate::support::{
    api, auth, captcha, locale, login_fails, oauth, options, player_name, remember, signed,
    validation,
};

fn current_locale(request: &Request) -> String {
    locale::resolve(request, request.session().ok())
}

/// 按当前请求构建 `Vr` 规则工厂。
fn vr(request: &Request) -> validation::Vr {
    validation::Vr::for_request(request)
}

/// `POST /auth/login`
pub async fn login(request: Request) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    let session = request.session()?;
    // PHP：'identification' => required，'password' => required|min:6|max:32。
    let body: LoginInput = request.validate().await?;

    let identification = body
        .identification
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();
    let password = body.password.as_deref().unwrap_or_default().to_string();

    let ip = request.ip().to_string();

    // PHP：同一 IP 失败超过 3 次后要求验证码。
    if login_fails::count(&ip) > 3 {
        let secret = options::get("recaptcha_secretkey").await?;
        let recaptcha = captcha::is_recaptcha_enabled(secret.as_deref());
        if !captcha::verify(session, body.captcha.as_deref().unwrap_or_default()).await {
            return Ok(validation::one(
                "captcha",
                validation::captcha(&locale_code, recaptcha),
            ));
        }
    }

    let user = if identification.contains('@') {
        User::find_by_email(&identification).await?
    } else {
        match Player::find_by_name(&identification).await? {
            Some(player) => User::find_by_id(player.uid).await?,
            None => None,
        }
    };

    let Some(user) = user else {
        return Ok(Json(json!({
            "code": 2,
            "message": "用户不存在。",
            "data": { "reason": "user" },
        }))
        .into_response());
    };

    if user.is_banned() {
        return Ok(Json(json!({
            "code": 3,
            "message": "该账户已被封禁。",
        }))
        .into_response());
    }

    if !laravel::hash::check(&password, &user.password).await {
        login_fails::record(&ip);
        return Ok(Json(json!({
            "code": 1,
            "message": "密码错误。",
            "data": { "reason": "password" },
        }))
        .into_response());
    }
    login_fails::clear(&ip);

    auth::login(session, user.uid)?;

    let redirect_to = session
        .pull::<String>("last_requested_path")
        .filter(|path| path.starts_with('/'))
        .unwrap_or_else(|| "/user".to_string());

    let response = Json(json!({
        "code": 0,
        "message": "登录成功，欢迎回来",
        "data": { "redirectTo": redirect_to, "uid": user.uid },
    }))
    .into_response();

    if body.keep {
        let token = match user
            .remember_token
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            Some(token) => token.to_string(),
            None => {
                let token = remember::random_token();
                remember::store_token(user.uid, &token).await?;
                token
            }
        };
        let value = remember::cookie_value(&user, &token)?;
        let secure = std::env::var("APP_URL")
            .map(|url| url.starts_with("https://"))
            .unwrap_or(false);

        return Ok(response.with_cookie(remember::cookie(value, secure)));
    }

    Ok(response)
}

/// `POST /auth/logout`
pub async fn logout(request: Request) -> laravel::Result<Response> {
    // 有 remember cookie 时轮换 token，使所有已记住设备失效。
    if let Some(raw) = request.cookie(remember::REMEMBER_COOKIE)
        && let Some((uid, token, mac)) = remember::parse_cookie(&raw)
        && let Some(user) = User::find_by_id(uid).await?
        && remember::verify(&user, token, mac)
    {
        let _ = remember::store_token(uid, &remember::random_token()).await;
    }

    if let Ok(session) = request.session() {
        auth::logout(session)?;
    }

    Ok(Json(json!({ "code": 0, "message": "已登出。" }))
        .into_response()
        .with_cookie(remember::forget_cookie()))
}

/// `GET /api/user`
/// `GET /api/user`：当前用户（PHP `scope:User.Read`）。
///
/// session / remember cookie / Bearer token 均可访问。
pub async fn me(request: Request) -> laravel::Result<Response> {
    let actor = match oauth::authorize(&request, &["User.Read"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    match actor.user().await? {
        Some(user) => Ok(Json(json!({
            "code": 0,
            "message": "",
            "data": {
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
            },
        }))
        .into_response()),
        None => Ok(Json(json!({
            "code": 1,
            "message": "Unauthenticated.",
        }))
        .into_response()
        .with_status(401)),
    }
}

/// `GET /auth/captcha`：本地 SVG 验证码。
pub async fn captcha_image(request: Request) -> laravel::Result<Response> {
    let session = request.session()?;
    let phrase = captcha::issue(session);

    Ok(captcha::svg(&phrase)
        .with_header("content-type", "image/svg+xml")
        .with_header("cache-control", "no-store, no-cache, must-revalidate")
        .with_header("pragma", "no-cache"))
}

/// `POST /auth/register`
pub async fn register(request: Request) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    let session = request.session()?;
    // PHP：'email' => required|email|unique:users，'password' => required|min:8|max:32，
    //      'captcha' => required|Rules\Captcha，player_name/nickname 视配置二选一。
    let body: RegisterInput = request.validate().await?;

    let register_with_player = options::bool_or("register_with_player_name", true).await?;

    let email = body.email.as_deref().unwrap_or_default().trim().to_string();
    let password = body.password.as_deref().unwrap_or_default().to_string();

    let secret = options::get("recaptcha_secretkey").await?;
    let recaptcha = captcha::is_recaptcha_enabled(secret.as_deref());
    if !captcha::verify(session, body.captcha.trim()).await {
        return Ok(validation::one(
            "captcha",
            validation::captcha(&locale_code, recaptcha),
        ));
    }

    let display_name = if register_with_player {
        body.player_name
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_string()
    } else {
        body.nickname
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_string()
    };

    if register_with_player {
        if let Some(message) = player_name::validate_name(&locale_code, &display_name).await? {
            return Ok(validation::one("player_name", message));
        }
        if Player::find_by_name(&display_name).await?.is_some() {
            return Ok(Json(json!({ "code": 1, "message": "该角色名已被占用" })).into_response());
        }
    }

    let ip = request.ip().to_string();
    let regs_per_ip = options::int_or("regs_per_ip", 3).await?;
    let registered = User::count_by_ip(&ip).await?;
    if regs_per_ip > 0 && registered >= regs_per_ip {
        return Ok(Json(json!({
            "code": 1,
            "message": format!("你在本站注册的账号已达到上限 {regs_per_ip} 个，无法继续注册"),
        }))
        .into_response());
    }

    let initial_score = options::int_or("user_initial_score", 1000).await?;
    let password_hash = laravel::hash::make(&password).await?.into_string();

    // 时间列统一用 `YYYY-MM-DD HH:MM:SS`（与 PHP / Go 的写法一致）。
    let now = laravel::now().strftime("%Y-%m-%d %H:%M:%S").to_string();
    let last_sign_at = (laravel::now() - laravel::time::SignedDuration::from_hours(24))
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string();

    // 布尔列必须绑定 bool：PostgreSQL 的 `boolean` 不接受整数表达式。
    let dark_mode = false;
    let verified = false;
    db::table("users")
        .insert(db::values! {
            email: email.as_str(),
            nickname: display_name.as_str(),
            locale: Option::<String>::None,
            score: initial_score,
            avatar: 0,
            password: password_hash.as_str(),
            ip: ip.as_str(),
            is_dark_mode: dark_mode,
            permission: 0,
            last_sign_at: last_sign_at.as_str(),
            register_at: now.as_str(),
            verified: verified,
            verification_token: "",
            remember_token: Option::<String>::None,
        })
        .await?;

    let Some(user) = User::find_by_email(&email).await? else {
        return Err(laravel::Error::msg("注册后无法读取新用户"));
    };

    if register_with_player {
        db::table("players")
            .insert(db::values! {
                uid: user.uid,
                name: display_name.as_str(),
                tid_cape: 0,
                last_modified: now.as_str(),
                tid_skin: 0,
            })
            .await?;
    }

    auth::login(session, user.uid)?;

    Ok(Json(json!({ "code": 0, "message": "注册成功，正在跳转..." })).into_response())
}

/// 登录请求体。
#[laravel::input]
pub struct LoginInput {
    #[serde(default)]
    pub identification: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub captcha: Option<String>,
    #[serde(default, alias = "remember")]
    pub keep: bool,
}

impl ValidatesRequest for LoginInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = vr(request);
        Ok(validation::rules()
            .field("identification", [vr.required("identification")])
            .field(
                "password",
                [
                    vr.required("password"),
                    vr.min_string("password", 6),
                    vr.max_string("password", 32),
                ],
            ))
    }
}

/// 注册请求体。
#[laravel::input]
pub struct RegisterInput {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub captcha: String,
    #[serde(default)]
    pub player_name: Option<String>,
    #[serde(default)]
    pub nickname: Option<String>,
}

impl ValidatesRequest for RegisterInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = vr(request);
        let mut rules = validation::rules()
            .field(
                "email",
                [
                    vr.required("email"),
                    vr.email("email"),
                    vr.unique("email", "users", "email"),
                ],
            )
            .field(
                "password",
                [
                    vr.required("password"),
                    vr.min_string("password", 8),
                    vr.max_string("password", 32),
                ],
            )
            .field("captcha", [vr.required("captcha")]);

        // PHP：'player_name' => required|Rules\PlayerName|min:..|max:.. 或
        //       'nickname' => required|max:255，按 register_with_player_name 二选一。
        let locale = current_locale(request);
        if options::bool_or("register_with_player_name", true).await? {
            let min = options::int_or("player_name_length_min", 3).await? as usize;
            let max = options::int_or("player_name_length_max", 16).await? as usize;
            rules = rules.field(
                "player_name",
                [
                    vr.required("player_name"),
                    vr.func(move |name| {
                        let locale = locale.clone();
                        Box::pin(async move { player_name::validate_name(&locale, &name).await })
                    }),
                    vr.min_string("player_name", min),
                    vr.max_string("player_name", max),
                ],
            );
        } else {
            rules = rules.field(
                "nickname",
                [vr.required("nickname"), vr.max_string("nickname", 255)],
            );
        }

        Ok(rules)
    }
}

/// 找回密码请求体（`POST /auth/forgot`）。
#[laravel::input]
pub struct ForgotInput {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub captcha: Option<String>,
}

impl ValidatesRequest for ForgotInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = vr(request);
        Ok(validation::rules().field("email", [vr.required("email"), vr.email("email")]))
    }
}

/// 重置密码请求体（`POST /auth/reset/{uid}`）。
#[laravel::input]
pub struct ResetInput {
    #[serde(default)]
    pub password: Option<String>,
}

impl ValidatesRequest for ResetInput {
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
                vr.max_string("password", 32),
            ],
        ))
    }
}

/// 补填邮箱请求体（`POST /auth/bind`）。
#[laravel::input]
pub struct BindInput {
    #[serde(default)]
    pub email: Option<String>,
}

impl ValidatesRequest for BindInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = vr(request);
        Ok(validation::rules().field(
            "email",
            [
                vr.required("email"),
                vr.email("email"),
                vr.unique("email", "users", "email"),
            ],
        ))
    }
}

/// 邮箱验证请求体（`POST /auth/verify/{user}`）：只要求 required|email，
/// 不查 unique——邮箱本来就属于当前账号。
#[laravel::input]
pub struct VerifyEmailInput {
    #[serde(default)]
    pub email: Option<String>,
}

impl ValidatesRequest for VerifyEmailInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = vr(request);
        Ok(validation::rules().field("email", [vr.required("email"), vr.email("email")]))
    }
}

// ---------------------------------------------------------------------------
// 找回密码 / 重置密码 / 绑定邮箱 / 邮箱验证（PHP `AuthController`）
// ---------------------------------------------------------------------------

/// 未配置 SMTP 时的开关（PHP `config('mail.default')`）。
async fn mail_available() -> laravel::Result<bool> {
    if crate::support::mail::configured() {
        return Ok(true);
    }

    Ok(!options::value("mail_driver").await?.trim().is_empty())
}

fn redirect_to(target: &str) -> Response {
    let mut response = Response::default();
    *response.status_mut() = laravel::http::StatusCode::FOUND;
    if let Ok(value) = laravel::http::HeaderValue::from_str(target) {
        response
            .headers_mut()
            .insert(laravel::http::header::LOCATION, value);
    }

    response
}

/// 找回密码的频率限制（PHP：`180 + last_mail_time - time()`，按 IP 计）。
///
/// 用进程内计数（与 `login_fails` 一致的取舍）：单实例下语义与 PHP 的
/// Cache 实现相同，多实例部署时应换成共享缓存。
fn forgot_too_frequent(ip: &str) -> bool {
    static LAST: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default();

    let mut guard = LAST.lock().unwrap_or_else(|error| error.into_inner());
    match guard.get(ip) {
        Some(last) if now - last < 180 => true,
        _ => {
            guard.insert(ip.to_string(), now);
            false
        }
    }
}

/// `GET /auth/forgot`：邮件未配置时 503，已登录跳回用户中心。
pub async fn forgot_page(request: Request) -> laravel::Result<Response> {
    if crate::support::auth::current_user(&request)
        .await?
        .is_some()
    {
        return Ok(redirect_to("/user"));
    }
    if !mail_available().await? {
        let locale_code = current_locale(&request);
        return Ok(Json(json!({
            "message": crate::support::i18n::translate(&locale_code, "auth.forgot.disabled", None),
        }))
        .into_response()
        .with_status(503));
    }

    crate::http::handlers::spa::page(request).await
}

/// `POST /auth/forgot`：发重置邮件。
pub async fn handle_forgot(request: Request) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    let session = request.session()?;
    // PHP：'email' => required|email，'captcha' => required|Rules\Captcha。
    let body: ForgotInput = request.validate().await?;
    let email = body.email.as_deref().unwrap_or_default().trim().to_string();
    let captcha_input = body.captcha.as_deref().unwrap_or_default();

    if !captcha::verify(session, captcha_input).await {
        let secret = options::get("recaptcha_secretkey").await?;
        return Ok(validation::one(
            "captcha",
            validation::captcha(
                &locale_code,
                captcha::is_recaptcha_enabled(secret.as_deref()),
            ),
        ));
    }

    if !mail_available().await? {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "auth.forgot.disabled", None),
            1,
        ));
    }
    if forgot_too_frequent(&request.ip().to_string()) {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "auth.forgot.frequent-mail", None),
            2,
        ));
    }

    let Some(user) = User::find_by_email(&email).await? else {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "auth.forgot.unregistered", None),
            1,
        ));
    };

    let uid = user.uid;
    let path = format!("/auth/reset/{uid}");
    let signed = signed::signed_path(&path, &[("uid", uid.to_string())], Some(3600))?;
    let url = format!("{}{}", request.origin(), signed);
    let site_name = options::localized(&locale_code, "site_name").await?;
    let html = format!(
        "<p>您收到这封邮件，是因为有人在 {site_name} 的密码重置功能中使用了您的地址。</p>\
         <p>点击此链接重置您的密码：<a href=\"{url}\">{url}</a></p>\
         <p>如果您并没有访问过我们的网站，或没有进行上述操作，请忽略这封邮件。</p>"
    );
    let subject = format!("重置您在 {site_name} 上的账户密码");

    if let Err(error) = laravel::mail::to(email.clone())
        .send(
            laravel::mail::Message::new()
                .subject(subject.clone())
                .html(html.clone()),
        )
        .await
    {
        let mut params = Map::new();
        params.insert("msg".into(), json!(error.to_string()));
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "auth.forgot.failed", Some(&params)),
            2,
        ));
    }

    Ok(api::success(
        crate::support::i18n::translate(&locale_code, "auth.forgot.success", None),
        None,
    ))
}

fn forbidden(locale_code: &str, key: &str) -> Response {
    Json(json!({
        "message": crate::support::i18n::translate(locale_code, key, None),
    }))
    .into_response()
    .with_status(403)
}

/// `GET /auth/reset/{uid}`：签名有效才渲染重置页。
pub async fn reset_page(
    Params(uid): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    if !signed::has_valid_signature(&request) {
        return Ok(forbidden(&locale_code, "auth.reset.invalid"));
    }

    let Ok(uid) = uid.parse::<i64>() else {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    };
    if User::find_by_id(uid).await?.is_none() {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    }

    crate::http::handlers::spa::page(request).await
}

/// `POST /auth/reset/{uid}`：改密（8~32 位，PHP 的规则比登录更严）。
pub async fn handle_reset(
    Params(uid): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    if !signed::has_valid_signature(&request) {
        return Ok(forbidden(&locale_code, "auth.reset.invalid"));
    }

    let Ok(uid) = uid.parse::<i64>() else {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    };
    if User::find_by_id(uid).await?.is_none() {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    }

    // PHP：'password' => required|min:8|max:32。
    let body: ResetInput = request.validate().await?;
    let password = body.password.as_deref().unwrap_or_default().to_string();

    let hashed = laravel::hash::make(&password).await?.into_string();
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { password: hashed.as_str() })
        .await?;

    Ok(api::success(
        crate::support::i18n::translate(&locale_code, "auth.reset.success", None),
        None,
    ))
}

/// `GET /auth/bind`：`EnsureEmailFilled` 中间件等价物（已有邮箱直接跳走）。
pub async fn bind_page(request: Request) -> laravel::Result<Response> {
    let Some(user) = crate::support::auth::current_user(&request).await? else {
        return Ok(api::unauthenticated());
    };
    if !user.email.is_empty() {
        return Ok(redirect_to("/user"));
    }

    crate::http::handlers::spa::page(request).await
}

/// `POST /auth/bind`：补填邮箱（PHP `fillEmail`）。
pub async fn bind(request: Request) -> laravel::Result<Response> {
    let Some(user) = crate::support::auth::current_user(&request).await? else {
        return Ok(api::unauthenticated());
    };
    if !user.email.is_empty() {
        return Ok(redirect_to("/user"));
    }

    // PHP：'email' => required|email|unique:users。
    let body: BindInput = request.validate().await?;
    let email = body.email.as_deref().unwrap_or_default().trim().to_string();

    let uid = user.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { email: email.as_str() })
        .await?;

    Ok(redirect_to("/user"))
}

/// `GET /auth/verify/{user}`：邮箱验证页（需要 `require_verification`）。
pub async fn verify_page(
    Params(_uid): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    if !options::bool_or("require_verification", false).await? {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "user.verification.disabled", None),
            1,
        ));
    }
    if !signed::has_valid_signature(&request) {
        return Ok(forbidden(&locale_code, "auth.verify.invalid"));
    }

    crate::http::handlers::spa::page(request).await
}

/// `POST /auth/verify/{user}`：校验邮箱并标记为已验证。
pub async fn handle_verify(
    Params(uid): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    if !signed::has_valid_signature(&request) {
        return Ok(forbidden(&locale_code, "auth.verify.invalid"));
    }

    let Ok(uid) = uid.parse::<i64>() else {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    };
    let Some(user) = User::find_by_id(uid).await? else {
        return Ok(Json(json!({ "message": "Not Found" }))
            .into_response()
            .with_status(404));
    };

    // PHP：'email' => required|email（此处邮箱必须与账号一致，unique 不适用）。
    let body: VerifyEmailInput = request.validate().await?;
    let email = body.email.as_deref().unwrap_or_default().trim().to_string();
    if !user.email.eq_ignore_ascii_case(&email) {
        let mut errors = Map::new();
        errors.insert(
            "email".to_string(),
            json!([crate::support::i18n::translate(
                &locale_code,
                "auth.verify.not-matched",
                None
            )]),
        );

        return Ok(validation::failed(errors));
    }

    let verified = true;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { verified: verified })
        .await?;

    Ok(redirect_to("/user"))
}

/// `POST /user/email-verification`：重发验证邮件（60 秒一次）。
pub async fn send_verification_email(request: Request) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    let Some(user) = crate::support::auth::current_user(&request).await? else {
        return Ok(api::unauthenticated());
    };
    if !options::bool_or("require_verification", false).await? {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "user.verification.disabled", None),
            1,
        ));
    }

    let session = request.session()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default();
    let last: i64 = session
        .get::<Value>("last_mail_time")
        .and_then(|value| value.as_i64())
        .unwrap_or_default();
    if now - last < 60 {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "user.verification.frequent-mail", None),
            1,
        ));
    }
    if user.verified {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "user.verification.verified", None),
            1,
        ));
    }
    if user.email.is_empty() {
        return Ok(api::failure(
            crate::support::i18n::translate(&locale_code, "user.verification.missing-email", None),
            1,
        ));
    }

    let uid = user.uid;
    let signed_url = signed::signed_path(&format!("/auth/verify/{uid}"), &[], None)?;
    let url = format!("{}{}", request.origin(), signed_url);
    let site_name = options::localized(&locale_code, "site_name").await?;
    let html = format!(
        "<p>您收到这封邮件，是因为有人在 {site_name} 注册时使用了您的地址。</p>\
         <p>点击此链接验证您的邮箱：<a href=\"{url}\">{url}</a></p>\
         <p>如果您并没有访问过我们的网站，请忽略这封邮件。</p>"
    );
    let subject = format!("验证您在 {site_name} 的邮箱");

    if let Err(error) = laravel::mail::to(user.email.clone())
        .send(
            laravel::mail::Message::new()
                .subject(subject.clone())
                .html(html.clone()),
        )
        .await
    {
        let mut params = Map::new();
        params.insert("msg".into(), json!(error.to_string()));
        return Ok(api::failure(
            crate::support::i18n::translate(
                &locale_code,
                "user.verification.failed",
                Some(&params),
            ),
            2,
        ));
    }

    session.put("last_mail_time", now);

    Ok(api::success(
        crate::support::i18n::translate(&locale_code, "user.verification.success", None),
        None,
    ))
}
