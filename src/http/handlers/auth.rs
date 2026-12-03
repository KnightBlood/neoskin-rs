//! 认证端点：登录 / 登出 / 注册 / 当前用户 / 验证码。
//!
//! 响应结构与 PHP `AuthController` 一致：`{"code": 0|1|2|3, "message": ..., "data": ...}`。

use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, json};

use crate::models::player::Player;
use crate::models::user::User;
use crate::support::{auth, captcha, hash, locale, login_fails, oauth, options, player_name, remember, validation};

fn current_locale(request: &Request) -> String {
    locale::resolve(request, request.session().ok())
}

/// `POST /auth/login`
pub async fn login(request: Request) -> laravel::Result<Response> {
    let locale_code = current_locale(&request);
    let session = request.session()?;
    let body: LoginInput = request.parse()?;

    let identification = body.identification.as_deref().unwrap_or_default().trim().to_string();
    let password = body.password.as_deref().unwrap_or_default();

    // PHP 端用 `Validator::make` 一次收齐两个字段的错误，这里保持一致。
    let mut errors = Map::new();
    if identification.is_empty() {
        errors.insert(
            "identification".to_string(),
            json!([validation::required(&locale_code, "identification")]),
        );
    }
    if let Some(message) = validation::password_message(&locale_code, "password", password, 6, 32) {
        errors.insert("password".to_string(), json!([message]));
    }
    if !errors.is_empty() {
        return Ok(validation::failed(errors));
    }

    let ip = request.ip().to_string();

    // PHP：同一 IP 失败超过 3 次后要求验证码。
    if login_fails::count(&ip) > 3 {
        let secret = options::get("recaptcha_secretkey").await?;
        let recaptcha = captcha::is_recaptcha_enabled(secret.as_deref());
        if !captcha::verify(session, body.captcha.as_deref().unwrap_or_default()).await {
            return Ok(validation::one("captcha", validation::captcha(&locale_code, recaptcha)));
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
        })).into_response());
    };

    if user.is_banned() {
        return Ok(Json(json!({
            "code": 3,
            "message": "该账户已被封禁。",
        })).into_response());
    }

    if !hash::verify_password(&user.password, password) {
        login_fails::record(&ip);
        return Ok(Json(json!({
            "code": 1,
            "message": "密码错误。",
            "data": { "reason": "password" },
        })).into_response());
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
        let token = match user.remember_token.as_deref().filter(|value| !value.is_empty()) {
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

    Ok(Json(json!({ "code": 0, "message": "已登出。" })).into_response()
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
    let body: RegisterInput = request.parse()?;

    let register_with_player = options::bool_or("register_with_player_name", true).await?;
    let min = options::int_or("player_name_length_min", 3).await?;
    let max = options::int_or("player_name_length_max", 16).await?;

    let email = body.email.as_deref().unwrap_or_default().trim().to_string();
    let password = body.password.as_deref().unwrap_or_default();
    if email.is_empty() {
        return Ok(validation::one("email", validation::required(&locale_code, "email")));
    }
    if !is_email(&email) {
        return Ok(validation::one("email", validation::email(&locale_code, "email")));
    }
    if User::find_by_email(&email).await?.is_some() {
        return Ok(validation::one("email", validation::unique(&locale_code, "email")));
    }

    if let Some(message) = validation::password_message(&locale_code, "password", password, 8, 32) {
        return Ok(validation::one("password", message));
    }

    if body.captcha.trim().is_empty() {
        return Ok(validation::one(
            "captcha",
            validation::required(&locale_code, "captcha"),
        ));
    }
    let secret = options::get("recaptcha_secretkey").await?;
    let recaptcha = captcha::is_recaptcha_enabled(secret.as_deref());
    if !captcha::verify(session, &body.captcha).await {
        return Ok(validation::one(
            "captcha",
            validation::captcha(&locale_code, recaptcha),
        ));
    }

    let display_name = if register_with_player {
        body.player_name.as_deref().unwrap_or_default().trim().to_string()
    } else {
        body.nickname.as_deref().unwrap_or_default().trim().to_string()
    };

    if register_with_player {
        if let Some(message) = player_name::validate_name(&display_name).await? {
            return Ok(validation::one("player_name", message));
        }
        let length = display_name.chars().count() as i64;
        if length < min {
            return Ok(validation::one(
                "player_name",
                format!("角色名 至少为 {min} 个字符。"),
            ));
        }
        if length > max {
            return Ok(validation::one(
                "player_name",
                format!("角色名 不能大于 {max} 个字符。"),
            ));
        }
        if Player::find_by_name(&display_name).await?.is_some() {
            return Ok(Json(json!({ "code": 1, "message": "该角色名已被占用" })).into_response());
        }
    } else {
        if display_name.is_empty() {
            return Ok(validation::one(
                "nickname",
                validation::required(&locale_code, "nickname"),
            ));
        }
        if display_name.chars().count() > 255 {
            return Ok(validation::one(
                "nickname",
                validation::max_string(&locale_code, "nickname", 255),
            ));
        }
    }

    let ip = request.ip().to_string();
    let regs_per_ip = options::int_or("regs_per_ip", 3).await?;
    let registered = User::count_by_ip(&ip).await?;
    if regs_per_ip > 0 && registered >= regs_per_ip {
        return Ok(Json(json!({
            "code": 1,
            "message": format!("你在本站注册的账号已达到上限 {regs_per_ip} 个，无法继续注册"),
        })).into_response());
    }

    let initial_score = options::int_or("user_initial_score", 1000).await?;
    let password_hash = hash::hash_password(password, None)
        .map_err(|error| laravel::Error::msg(format!("密码哈希失败: {error}")))?;

    // 时间列统一用 `YYYY-MM-DD HH:MM:SS`（与 PHP / Go 的写法一致）。
    let now = laravel::now().strftime("%Y-%m-%d %H:%M:%S").to_string();
    let last_sign_at = (laravel::now() - laravel::time::SignedDuration::from_hours(24))
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string();

    db::query!(
        "INSERT INTO users (email, nickname, locale, score, avatar, password, ip, is_dark_mode, \
         permission, last_sign_at, register_at, verified, verification_token, remember_token) \
         VALUES ({email}, {display_name}, NULL, {initial_score}, 0, {password_hash}, {ip}, 0, 0, \
         {last_sign_at}, {now}, 0, '', NULL)"
    )
    .insert()
    .await?;

    let Some(user) = User::find_by_email(&email).await? else {
        return Err(laravel::Error::msg("注册后无法读取新用户"));
    };

    if register_with_player {
        db::query!(
            "INSERT INTO players (uid, name, tid_cape, last_modified, tid_skin) \
             VALUES ({user.uid}, {display_name}, 0, {now}, 0)"
        )
        .insert()
        .await?;
    }

    auth::login(session, user.uid)?;

    Ok(Json(json!({ "code": 0, "message": "注册成功，正在跳转..." })).into_response())
}

fn is_email(value: &str) -> bool {
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    PATTERN
        .get_or_init(|| regex::Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").expect("email regex"))
        .is_match(value)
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
