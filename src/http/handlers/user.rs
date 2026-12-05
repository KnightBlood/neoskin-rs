//! 用户中心：`/user/*`（PHP `UserController`、`NotificationsController`）。
//!
//! 页面路由返回 SPA 壳，数据路由返回 JSON。响应形状与 Go 侧一致：
//! 失败用 `{"code":1,"message":...}`（HTTP 200），校验失败用 Laravel 风格 422。

use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::models::texture::Texture;
use crate::models::user::User;
use crate::support::{api, hash, i18n, locale, options, storage, validation};

/// 当前用户资料（`toUserJSON`）。
fn user_json(user: &User) -> Value {
    json!({
        "uid": user.uid,
        "email": user.email,
        "nickname": user.nickname,
        "locale": user.locale,
        "score": user.score,
        "avatar": user.avatar,
        "ip": user.ip,
        "darkMode": user.is_dark_mode,
        "permission": user.permission,
        "lastSignAt": storage::datetime_string(user.last_sign_at),
        "registerAt": storage::datetime_string(user.register_at),
        "verified": user.verified,
        "verification": user.verification_token,
    })
}

/// 登录用户；未登录返回 401。
async fn current(request: &Request) -> laravel::Result<Result<User, Response>> {
    match api::require_user(request).await? {
        Ok(user) => Ok(Ok(user)),
        Err(response) => Ok(Err(response)),
    }
}

/// `GET /user/profile`：当前用户资料。
pub async fn profile(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    Ok(Json(user_json(&user)).into_response())
}

/// `POST /user/profile`：`action` 为 nickname / password / email / delete。
pub async fn handle_profile(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let body: ProfileInput = request.parse()?;
    let action = body.action.as_str();

    match action {
        "nickname" => {
            let nickname = body.new_nickname.trim().to_string();
            if nickname.is_empty() {
                return Ok(validation::one(
                    "new_nickname",
                    validation::required(&locale_code, "new_nickname"),
                ));
            }

            let uid = user.uid;
            db::table("users")
                .filter(db::col("uid").eq(uid))
                .update(db::values! { nickname: nickname.as_str() })
                .await?;

            let mut params = Map::new();
            params.insert("nickname".into(), json!(nickname));
            Ok(api::success(
                i18n::translate(&locale_code, "user.profile.nickname.success", Some(&params)),
                None,
            ))
        }
        "password" => {
            let mut errors = Map::new();
            if let Some(message) = validation::password_message(
                &locale_code,
                "current_password",
                &body.current_password,
                6,
                32,
            ) {
                errors.insert("current_password".into(), json!([message]));
            }
            if let Some(message) = validation::password_message(
                &locale_code,
                "new_password",
                &body.new_password,
                8,
                32,
            ) {
                errors.insert("new_password".into(), json!([message]));
            }
            if !errors.is_empty() {
                return Ok(validation::failed(errors));
            }

            if !hash::verify_password(&user.password, &body.current_password) {
                return Ok(api::failure(
                    i18n::translate(&locale_code, "user.profile.password.wrong-password", None),
                    1,
                ));
            }

            let hashed = hash::hash_password(&body.new_password, None)
                .map_err(|error| laravel::Error::msg(error.to_string()))?;
            let uid = user.uid;
            db::table("users")
                .filter(db::col("uid").eq(uid))
                .update(db::values! { password: hashed.as_str() })
                .await?;

            // 与 PHP 一致：改密后强制重新登录。
            if let Ok(session) = request.session() {
                let _ = crate::support::auth::logout(session);
            }

            Ok(api::success(
                i18n::translate(&locale_code, "user.profile.password.success", None),
                None,
            ))
        }
        "email" => {
            let email = body.email.trim().to_string();
            if email.is_empty() {
                return Ok(validation::one(
                    "email",
                    validation::required(&locale_code, "email"),
                ));
            }
            if !email.contains('@') {
                return Ok(validation::one(
                    "email",
                    i18n::translate(&locale_code, "validation.email", None),
                ));
            }

            let taken = db::table("users")
                .filter(db::col("email").eq(email.as_str()))
                .count()
                .await?;
            if taken > 0 {
                return Ok(api::failure(
                    i18n::translate(&locale_code, "user.profile.email.existed", None),
                    1,
                ));
            }

            if !hash::verify_password(&user.password, &body.password) {
                return Ok(api::failure(
                    i18n::translate(&locale_code, "user.profile.email.wrong-password", None),
                    1,
                ));
            }

            let uid = user.uid;
            db::table("users")
                .filter(db::col("uid").eq(uid))
                .update(db::values! { email: email.as_str() })
                .await?;
            if let Ok(session) = request.session() {
                let _ = crate::support::auth::logout(session);
            }

            Ok(api::success(
                i18n::translate(&locale_code, "user.profile.email.success", None),
                None,
            ))
        }
        "delete" => {
            if user.is_admin() {
                return Ok(api::failure(
                    i18n::translate(&locale_code, "user.profile.delete.admin", None),
                    1,
                ));
            }
            if !hash::verify_password(&user.password, &body.password) {
                return Ok(api::failure(
                    i18n::translate(&locale_code, "user.profile.delete.wrong-password", None),
                    1,
                ));
            }

            let uid = user.uid;
            db::table("users")
                .filter(db::col("uid").eq(uid))
                .delete()
                .await?;
            if let Ok(session) = request.session() {
                let _ = crate::support::auth::logout(session);
            }

            Ok(api::success(
                i18n::translate(&locale_code, "user.profile.delete.success", None),
                None,
            ))
        }
        _ => Ok(api::failure(
            i18n::translate(&locale_code, "general.illegal-parameters", None),
            1,
        )),
    }
}

/// `POST /user/profile/avatar`：`tid = 0` 表示清空头像。
pub async fn set_avatar(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let body: AvatarInput = request.parse()?;
    let tid = body.tid.unwrap_or(0);
    if tid < 0 {
        return Ok(validation::one(
            "tid",
            validation::message(&locale_code, "integer", "tid", &[]),
        ));
    }

    if tid > 0 {
        let Some(texture) = Texture::find_by_id(tid).await? else {
            return Ok(api::failure(
                i18n::translate(&locale_code, "skinlib.non-existent", None),
                1,
            ));
        };
        if texture.is_cape() {
            return Ok(api::failure(
                i18n::translate(&locale_code, "user.profile.avatar.wrong-type", None),
                1,
            ));
        }
        if texture.public == 0 && texture.uploader != user.uid && !user.is_admin() {
            return Ok(api::failure(
                i18n::translate(&locale_code, "skinlib.show.private", None),
                1,
            ));
        }
    }

    let uid = user.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { avatar: tid })
        .await?;

    Ok(api::success(
        i18n::translate(&locale_code, "user.profile.avatar.success", None),
        None,
    ))
}

/// `GET /user/score-info`：积分明细（当前值、费率、占用）。
pub async fn score_info(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let players = db::table("players")
        .filter(db::col("uid").eq(user.uid))
        .count()
        .await? as i64;
    let storage_used = db::table("textures")
        .filter(db::col("uploader").eq(user.uid))
        .sum::<i64>("size")
        .await?
        .unwrap_or(0);

    Ok(Json(json!({
        "user": {
            "score": user.score,
            "lastSignAt": storage::datetime_string(user.last_sign_at),
        },
        "rate": {
            "storage": options::int_or("score_per_storage", 0).await?,
            "players": options::int_or("score_per_player", 0).await?,
        },
        "usage": {
            "players": players,
            "storage": storage_used,
        },
        "signAfterZero": options::bool_or("sign_after_zero", false).await?,
        "signGapTime": options::int_or("sign_gap_time", 24).await?,
    }))
    .into_response())
}

/// `POST /user/sign`：签到领积分。
pub async fn sign(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    // 时间按「库里的本地时间」比较，避免引入时区依赖。
    let now = storage::datetime_string(storage::now_datetime());
    let last_at = storage::datetime_string(user.last_sign_at);

    let can_sign = if options::bool_or("sign_after_zero", false).await? {
        // 零点后即可再签：比较日期部分。
        now[..10] > last_at[..10]
    } else {
        let gap = options::int_or("sign_gap_time", 24).await? * 3600;
        let now_seconds = datetime_seconds(storage::now_datetime());
        let last_seconds = datetime_seconds(user.last_sign_at);
        now_seconds - last_seconds >= gap
    };

    if !can_sign {
        return Ok(api::failure("", 1));
    }

    let (min, max) = parse_sign_score(&options::value("sign_score").await.unwrap_or_default());
    let acquired = rand::random_range(min..=max.max(min));

    let score = user.score + acquired;
    let uid = user.uid;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { score: score, last_sign_at: now })
        .await?;

    let mut params = Map::new();
    params.insert("score".into(), json!(acquired.to_string()));
    Ok(api::success(
        i18n::translate(&locale_code, "user.sign-success", Some(&params)),
        Some(json!({ "score": score })),
    ))
}

/// `DateTime` → Unix 秒（与 `texture.rs` 同一算法）。
fn datetime_seconds(value: laravel::time::civil::DateTime) -> i64 {
    let date = value.date();
    let time = value.time();

    storage::days_from_civil(date.year() as i64, date.month() as i64, date.day() as i64) * 86_400
        + time.hour() as i64 * 3_600
        + time.minute() as i64 * 60
        + time.second() as i64
}

/// `sign_score` 形如 `"10,100"`，解析失败按 PHP 默认 10～100。
fn parse_sign_score(raw: &str) -> (i64, i64) {
    let parts: Vec<i64> = raw
        .split(',')
        .filter_map(|part| part.trim().parse::<i64>().ok())
        .collect();
    match parts.as_slice() {
        [min, max] => (*min, *max),
        _ => (10, 100),
    }
}

/// `PUT /user/dark-mode`：切换暗色模式，返回 204。
pub async fn dark_mode(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let uid = user.uid;
    let next = !user.is_dark_mode;
    db::table("users")
        .filter(db::col("uid").eq(uid))
        .update(db::values! { is_dark_mode: next })
        .await?;

    Ok("".to_string().with_status(204))
}

#[laravel::input]
pub struct ProfileInput {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub new_nickname: String,
    #[serde(default)]
    pub current_password: String,
    #[serde(default)]
    pub new_password: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub password: String,
}

#[laravel::input]
pub struct AvatarInput {
    #[serde(default)]
    pub tid: Option<i64>,
}
