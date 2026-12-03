//! `users` 表。
//!
//! 列与 PHP `users` 表严格对应；布尔列在三种方言下分别存 `0/1`（SQLite）、
//! `tinyint(1)`（MySQL）与 `boolean`（PostgreSQL），因此统一用 `bool` 读取。

use laravel::db;

#[derive(Debug, Clone, db::FromRow)]
pub struct User {
    pub uid: i64,
    pub email: String,
    pub nickname: String,
    pub locale: Option<String>,
    pub score: i64,
    pub avatar: i64,
    pub password: String,
    pub ip: String,
    pub is_dark_mode: bool,
    pub permission: i64,
    pub last_sign_at: laravel::time::civil::DateTime,
    pub register_at: laravel::time::civil::DateTime,
    pub verified: bool,
    pub verification_token: String,
    pub remember_token: Option<String>,
}

/// PHP `User::BANNED`。
pub const PERMISSION_BANNED: i64 = -1;
/// PHP `User::NORMAL`。
pub const PERMISSION_NORMAL: i64 = 0;
/// PHP `User::ADMIN`。
pub const PERMISSION_ADMIN: i64 = 1;
/// PHP `User::SUPER_ADMIN`。
pub const PERMISSION_SUPER_ADMIN: i64 = 2;

impl User {
    pub async fn find_by_id(uid: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT uid, email, nickname, locale, score, avatar, password, ip, is_dark_mode, \
             permission, last_sign_at, register_at, verified, verification_token, remember_token \
             FROM users WHERE uid = {uid} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    pub async fn find_by_email(email: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT uid, email, nickname, locale, score, avatar, password, ip, is_dark_mode, \
             permission, last_sign_at, register_at, verified, verification_token, remember_token \
             FROM users WHERE email = {email} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    pub async fn count_by_ip(ip: &str) -> laravel::Result<i64> {
        Ok(db::query!("SELECT COUNT(*) FROM users WHERE ip = {ip}")
            .scalar::<i64>()
            .await?
            .unwrap_or(0))
    }

    /// PHP `User::isAdmin()`：`permission >= ADMIN`（普通管理员 `1`、超级管理员 `2`）。
    pub fn is_admin(&self) -> bool {
        self.permission >= PERMISSION_ADMIN
    }

    /// PHP `User::isSuperAdmin()`。
    pub fn is_super_admin(&self) -> bool {
        self.permission >= PERMISSION_SUPER_ADMIN
    }

    /// PHP `User::isBanned()`。
    pub fn is_banned(&self) -> bool {
        self.permission == PERMISSION_BANNED
    }

    /// 未验证邮箱的账号在需要验证时不能登录（PHP `User::canLogin()`）。
    pub fn can_login(&self) -> bool {
        !self.is_banned() && (self.verified || self.verification_token.is_empty())
    }

    /// 该用户是否有权管理某个角色（PHP `Player::canBeManagedBy`）。
    pub fn owns_player(&self, player_uid: i64) -> bool {
        self.is_admin() || self.uid == player_uid
    }

    /// 管理端列表的总条数（`q` 为空时是全部用户）。
    pub async fn count_search(keyword: &str, pattern: &str) -> laravel::Result<i64> {
        Ok(db::query!(
            "SELECT COUNT(*) FROM users \
             WHERE ({keyword} = '' OR email LIKE {pattern} OR nickname LIKE {pattern})"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or(0))
    }

    /// 管理端列表的一页（新的在前，与 PHP `paginate(10)` 的顺序一致）。
    pub async fn page_search(
        keyword: &str,
        pattern: &str,
        limit: i64,
        offset: i64,
    ) -> laravel::Result<Vec<Self>> {
        db::query!(
            "SELECT uid, email, nickname, locale, score, avatar, password, ip, is_dark_mode, \
             permission, last_sign_at, register_at, verified, verification_token, remember_token \
             FROM users \
             WHERE ({keyword} = '' OR email LIKE {pattern} OR nickname LIKE {pattern}) \
             ORDER BY uid DESC LIMIT {limit} OFFSET {offset}"
        )
        .select_as()
        .await
    }
}
