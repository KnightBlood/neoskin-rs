//! 认证辅助：session 当前用户 + 「记住我」回退。

use laravel::http::Request;
use laravel::session::Session;

use crate::models::user::User;
use crate::support::remember;

pub const SESSION_UID_KEY: &str = "neoskin_uid";

/// 当前登录用户；未登录返回 `None`。
///
/// 先读 session；session 里没有时尝试 remember cookie（校验 token + HMAC），
/// 命中后重建 session 登录态。
pub async fn current_user(request: &Request) -> laravel::Result<Option<User>> {
    if let Ok(session) = request.session()
        && let Some(uid) = session.get::<i64>(SESSION_UID_KEY)
        && let Some(user) = User::find_by_id(uid).await?
    {
        return Ok(Some(user));
    }

    let Some(raw) = request.cookie(remember::REMEMBER_COOKIE) else {
        return Ok(None);
    };
    let Some((uid, token, mac)) = remember::parse_cookie(&raw) else {
        return Ok(None);
    };
    let Some(user) = User::find_by_id(uid).await? else {
        return Ok(None);
    };
    if !remember::verify(&user, token, mac) {
        return Ok(None);
    }

    if let Ok(session) = request.session() {
        session.put(SESSION_UID_KEY, user.uid);
    }

    Ok(Some(user))
}

/// 登录成功后写入 session（先轮换 session id，防 fixation）。
pub fn login(session: &Session, uid: i64) -> laravel::Result<()> {
    session.regenerate()?;
    session.put(SESSION_UID_KEY, uid);

    Ok(())
}

/// 登出：清空 session 并换新 id。
pub fn logout(session: &Session) -> laravel::Result<()> {
    session.invalidate()
}
