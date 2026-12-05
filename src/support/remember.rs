//! 「记住我」cookie（与 Go 端口相同的自定义格式）。
//!
//! PHP/Laravel 的 recaller cookie 会被 `EncryptCookies` 整体加密，这里不复刻该
//! 对称加密层；值格式为 `uid|token|hmac(sha256, password_hash, APP_KEY)`，
//! 语义与 Laravel 的三段校验等价（`token` 对应 `remember_token`，第三段保证
//! 改密后旧 cookie 立即失效）。
//!
//! cookie 名与 Laravel 默认一致：
//! `remember_web_59ba36addc2b2f9401580f014c7f58ea4e30989d`。

use hmac::{Hmac, KeyInit, Mac};
use laravel::cookie::{Cookie, SameSite};
use laravel::db::{self, col, values};
use laravel::time::ToSpan;
use rand::RngExt;
use rand::distr::Alphanumeric;
use sha2::Sha256;

use crate::models::user::User;

pub const REMEMBER_COOKIE: &str = "remember_web_59ba36addc2b2f9401580f014c7f58ea4e30989d";

type HmacSha256 = Hmac<Sha256>;

/// 应用装配时注入的 APP_KEY。
///
/// 框架只把 `.env` 读进自己的 `Env`，不会写进程环境；签名（记住我 cookie、
/// 签名 URL）要拿原始密钥，只能在装配阶段从 `config.app.key` 取一次。
static INJECTED_KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 由 `configure()` 调用，把 `config/app.key` 交给签名模块。
pub fn set_app_key(key: impl Into<String>) {
    let _ = INJECTED_KEY.set(key.into());
}

fn app_key() -> laravel::Result<String> {
    if let Some(key) = INJECTED_KEY.get() {
        return Ok(key.clone());
    }

    std::env::var("NEOSKIN_APP_KEY")
        .or_else(|_| std::env::var("APP_KEY"))
        .map_err(|_| laravel::Error::msg("APP_KEY is not configured"))
}

/// APP_KEY 的原始字节（`base64:` 前缀按 Laravel 约定解码）。
pub fn app_key_bytes() -> laravel::Result<Vec<u8>> {
    use base64::Engine;

    let key = app_key()?;
    match key.strip_prefix("base64:") {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| laravel::Error::msg("invalid APP_KEY")),
        None => Ok(key.into_bytes()),
    }
}

fn password_mac(password_hash: &str) -> laravel::Result<String> {
    let key = app_key()?;
    let mut mac = HmacSha256::new_from_slice(key.as_bytes())
        .map_err(|_| laravel::Error::msg("invalid APP_KEY"))?;
    mac.update(password_hash.as_bytes());

    Ok(hex::encode(mac.finalize().into_bytes()))
}

/// 生成 60 位随机 token（等价 Laravel `Str::random(60)`）。
pub fn random_token() -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(60)
        .map(char::from)
        .collect()
}

/// 写入新的 `remember_token`（token 只含字母数字）。
pub async fn store_token(uid: i64, token: &str) -> laravel::Result<()> {
    db::table("users")
        .filter(col("uid").eq(uid))
        .update(values! { remember_token: token })
        .await?;

    Ok(())
}

/// cookie 值：`uid|token|mac`。
pub fn cookie_value(user: &User, token: &str) -> laravel::Result<String> {
    let mac = password_mac(&user.password)?;

    Ok(format!("{}|{}|{}", user.uid, token, mac))
}

pub fn parse_cookie(value: &str) -> Option<(i64, &str, &str)> {
    let mut parts = value.split('|');
    let uid = parts.next()?.parse::<i64>().ok()?;
    let token = parts.next()?;
    let mac = parts.next()?;
    if parts.next().is_some() || token.is_empty() || mac.is_empty() {
        return None;
    }

    Some((uid, token, mac))
}

/// 校验 token 与 HMAC（常量时间比较）。
pub fn verify(user: &User, token: &str, mac: &str) -> bool {
    if user.remember_token.as_deref() != Some(token) {
        return false;
    }

    let Ok(key) = app_key() else {
        return false;
    };
    let Ok(mut verifier) = HmacSha256::new_from_slice(key.as_bytes()) else {
        return false;
    };
    verifier.update(user.password.as_bytes());
    let Ok(provided) = hex::decode(mac) else {
        return false;
    };

    verifier.verify_slice(&provided).is_ok()
}

/// 构造下发的记住我 cookie（5 年，与 Laravel `remember` cookie 一致）。
pub fn cookie(value: String, secure: bool) -> Cookie {
    Cookie::new(REMEMBER_COOKIE, value)
        .path("/")
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .max_age(5.years())
}

/// 删除记住我 cookie。
pub fn forget_cookie() -> Cookie {
    Cookie::new(REMEMBER_COOKIE, "")
        .path("/")
        .max_age(0.seconds())
}

#[cfg(test)]
mod tests {
    use super::parse_cookie;

    #[test]
    fn parses_three_part_cookie() {
        assert_eq!(parse_cookie("7|token|mac"), Some((7, "token", "mac")));
    }

    #[test]
    fn rejects_malformed_cookie() {
        assert_eq!(parse_cookie("7|token"), None);
        assert_eq!(parse_cookie("7|token|mac|extra"), None);
        assert_eq!(parse_cookie("x|token|mac"), None);
        assert_eq!(parse_cookie("7||mac"), None);
    }
}
