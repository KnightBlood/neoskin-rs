//! 用户中心：`/user/*`（PHP `UserController`、`NotificationsController`）。
//!
//! 页面路由返回 SPA 壳，数据路由返回 JSON。响应形状与 Go 侧一致：
//! 失败用 `{"code":1,"message":...}`（HTTP 200），校验失败用 Laravel 风格 422。

use laravel::db;
use laravel::prelude::*;
use laravel::validation::{Field, Rule, RuleError, Rules, ValidatesRequest, ValidationRule};
use serde_json::{Map, Value, json};

use crate::models::texture::Texture;
use crate::models::user::User;
use crate::support::{api, i18n, locale, options, storage, validation};

/// 按当前请求构建 `Vr` 规则工厂。
fn vr(request: &Request) -> validation::Vr {
    validation::Vr::for_request(request)
}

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
            let body: NicknameInput = request.validate().await?;
            let nickname = body
                .new_nickname
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_string();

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
            let body: PasswordInput = request.validate().await?;
            let current_password = body.current_password.unwrap_or_default();
            let new_password = body.new_password.unwrap_or_default();

            if !laravel::hash::check(&current_password, &user.password).await {
                return Ok(api::failure(
                    i18n::translate(&locale_code, "user.profile.password.wrong-password", None),
                    1,
                ));
            }

            let hashed = laravel::hash::make(&new_password).await?.into_string();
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
            let body: EmailInput = request.validate().await?;
            let email = body.email.as_deref().unwrap_or_default().trim().to_string();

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

            if !laravel::hash::check(
                &body.password.as_deref().unwrap_or_default(),
                &user.password,
            )
            .await
            {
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
            if !laravel::hash::check(&body.password, &user.password).await {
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

    let body: AvatarInput = request.validate().await?;
    let tid = body.tid.unwrap_or(0);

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

/// `POST /user/profile` 的动作分发输入（校验由各动作的专用输入承担）。
#[laravel::input]
pub struct ProfileInput {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub password: String,
}

/// 改昵称输入。
#[laravel::input]
pub struct NicknameInput {
    #[serde(default)]
    pub new_nickname: Option<String>,
}

impl ValidatesRequest for NicknameInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());

        Ok(validation::rules().field(
            "new_nickname",
            [
                vr(request).required("new_nickname"),
                vr(request).func(move |value| {
                    let locale_code = locale_code.clone();
                    Box::pin(async move {
                        if value.trim().is_empty() {
                            Ok::<Option<String>, String>(Some(validation::required(
                                &locale_code,
                                "new_nickname",
                            )))
                        } else {
                            Ok(None)
                        }
                    })
                }),
            ],
        ))
    }
}

/// 改密码输入（PHP：当前密码 min:6|max:32，新密码 min:8|max:32）。
#[laravel::input]
pub struct PasswordInput {
    #[serde(default)]
    pub current_password: Option<String>,
    #[serde(default)]
    pub new_password: Option<String>,
}

impl ValidatesRequest for PasswordInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = vr(request);

        Ok(validation::rules()
            .field(
                "current_password",
                [
                    vr.required("current_password"),
                    vr.min_string("current_password", 6),
                    vr.max_string("current_password", 32),
                ],
            )
            .field(
                "new_password",
                [
                    vr.required("new_password"),
                    vr.min_string("new_password", 8),
                    vr.max_string("new_password", 32),
                ],
            ))
    }
}

/// 改邮箱输入。
#[laravel::input]
pub struct EmailInput {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

impl ValidatesRequest for EmailInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let locale_code = locale::resolve(request, request.session().ok());

        Ok(validation::rules().field(
            "email",
            [
                vr(request).required("email"),
                vr(request).func(move |value| {
                    let locale_code = locale_code.clone();
                    Box::pin(async move {
                        let email = value.trim();
                        if email.is_empty() {
                            Ok::<Option<String>, String>(Some(validation::required(
                                &locale_code,
                                "email",
                            )))
                        } else if !email.contains('@') {
                            Ok(Some(validation::message(
                                &locale_code,
                                "email",
                                "email",
                                &[],
                            )))
                        } else {
                            Ok(None)
                        }
                    })
                }),
            ],
        ))
    }
}

/// 头像输入（`tid = 0` 表示清空）。
#[laravel::input]
pub struct AvatarInput {
    #[serde(default)]
    pub tid: Option<i64>,
}

/// 头像规则：tid 不能为负。
struct AvatarRule {
    locale: String,
}

impl ValidationRule for AvatarRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(value) = field.value else {
            return Ok(()); // 缺失按 0 处理
        };
        let tid = value
            .as_number()
            .and_then(|number| number.as_i64())
            .or_else(|| {
                value
                    .as_str()
                    .and_then(|text| text.trim().parse::<i64>().ok())
            });
        if tid.is_some_and(|tid| tid < 0) {
            Err(RuleError::invalid(validation::message(
                &self.locale,
                "integer",
                "tid",
                &[],
            )))
        } else {
            Ok(())
        }
    }
}

impl ValidatesRequest for AvatarInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        Ok(validation::rules().field(
            "tid",
            [Rule::custom(AvatarRule {
                locale: locale::resolve(request, request.session().ok()),
            })],
        ))
    }
}
