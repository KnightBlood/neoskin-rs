//! OAuth2 相关表：`oauth_clients`、`oauth_access_tokens`、
//! `oauth_refresh_tokens`、`oauth_auth_codes`、`oauth_personal_access_clients`。
//!
//! 表结构完全沿用 Passport 的迁移，四端共用同一份数据库。`revoked` 在
//! SQLite 是 0/1、PostgreSQL 是 boolean，统一按 `bool` 读。

use laravel::db::{self, col, values};
use laravel::time::civil::DateTime;
use serde_json::{Value, json};

/// 表里的列（顺序与迁移一致）。
const CLIENT_COLUMNS: [&str; 11] = [
    "id",
    "user_id",
    "name",
    "secret",
    "provider",
    "redirect",
    "personal_access_client",
    "password_client",
    "revoked",
    "created_at",
    "updated_at",
];

const ACCESS_TOKEN_COLUMNS: [&str; 9] = [
    "id",
    "user_id",
    "client_id",
    "name",
    "scopes",
    "revoked",
    "created_at",
    "updated_at",
    "expires_at",
];

const REFRESH_TOKEN_COLUMNS: [&str; 4] = ["id", "access_token_id", "revoked", "expires_at"];

const AUTH_CODE_COLUMNS: [&str; 6] = [
    "id",
    "user_id",
    "client_id",
    "scopes",
    "revoked",
    "expires_at",
];

fn datetime_or_empty(value: Option<DateTime>) -> Value {
    match value {
        Some(value) => json!(crate::support::storage::datetime_string(value)),
        None => Value::Null,
    }
}

fn scopes_of(raw: Option<&str>) -> Value {
    raw.and_then(|text| serde_json::from_str::<Vec<String>>(text).ok())
        .map(Value::from)
        .unwrap_or_else(|| json!([]))
}

// ---------------------------------------------------------------------------
// oauth_clients
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, db::FromRow)]
pub struct Client {
    pub id: i64,
    pub user_id: Option<i64>,
    pub name: String,
    pub secret: Option<String>,
    pub provider: Option<String>,
    pub redirect: String,
    pub personal_access_client: bool,
    pub password_client: bool,
    pub revoked: bool,
    pub created_at: Option<DateTime>,
    pub updated_at: Option<DateTime>,
}

impl Client {
    fn query() -> db::Builder {
        db::table("oauth_clients").select(CLIENT_COLUMNS)
    }

    pub async fn find(id: i64) -> laravel::Result<Option<Self>> {
        Self::query().filter(col("id").eq(id)).first().await
    }

    pub async fn for_user(uid: i64) -> laravel::Result<Vec<Self>> {
        Self::query()
            .filter(col("user_id").eq(uid))
            .order_by(col("id"))
            .get()
            .await
    }

    pub async fn create(
        uid: i64,
        name: &str,
        secret: &str,
        redirect: &str,
        now: DateTime,
    ) -> laravel::Result<i64> {
        let off = false;
        db::table("oauth_clients")
            .insert_get_id(
                values! {
                    user_id: uid,
                    name: name,
                    secret: secret,
                    redirect: redirect,
                    personal_access_client: off,
                    password_client: off,
                    revoked: off,
                    created_at: now,
                    updated_at: now,
                },
                "id",
            )
            .await
    }

    pub async fn update(id: i64, name: &str, redirect: &str, now: DateTime) -> laravel::Result<()> {
        db::table("oauth_clients")
            .filter(col("id").eq(id))
            .update(values! { name: name, redirect: redirect, updated_at: now })
            .await?;

        Ok(())
    }

    pub async fn delete(id: i64) -> laravel::Result<()> {
        db::table("oauth_clients")
            .filter(col("id").eq(id))
            .delete()
            .await?;

        Ok(())
    }

    /// Passport 的 `personal_access` 客户端（`/oauth/personal-access-tokens` 用）。
    pub async fn personal_access_client() -> laravel::Result<Option<Self>> {
        let client_ids: Vec<i64> = db::table("oauth_personal_access_clients")
            .order_by(col("id"))
            .limit(1)
            .pluck("client_id")
            .await?;

        match client_ids.first() {
            Some(client_id) => Self::find(*client_id).await,
            None => Ok(None),
        }
    }

    /// Passport `Client::toArray()`（因 `$clientUuids = false`，`id` 是整数）。
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "name": self.name,
            "provider": self.provider,
            "redirect": self.redirect,
            "personal_access_client": self.personal_access_client,
            "password_client": self.password_client,
            "revoked": self.revoked,
            "created_at": datetime_or_empty(self.created_at),
            "updated_at": datetime_or_empty(self.updated_at),
        })
    }
}

// ---------------------------------------------------------------------------
// oauth_access_tokens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, db::FromRow)]
pub struct AccessToken {
    pub id: String,
    pub user_id: Option<i64>,
    pub client_id: i64,
    pub name: Option<String>,
    pub scopes: Option<String>,
    pub revoked: bool,
    pub created_at: Option<DateTime>,
    pub updated_at: Option<DateTime>,
    pub expires_at: Option<DateTime>,
}

impl AccessToken {
    fn query() -> db::Builder {
        db::table("oauth_access_tokens").select(ACCESS_TOKEN_COLUMNS)
    }

    pub async fn find(id: &str) -> laravel::Result<Option<Self>> {
        Self::query().filter(col("id").eq(id)).first().await
    }

    /// 未撤销、未过期的 token（Passport `Token::notExpired()` 的语义）。
    pub async fn active_for_user(uid: i64, now: DateTime) -> laravel::Result<Vec<Self>> {
        let revoked = false;
        Self::query()
            .filter(
                col("user_id").eq(uid)
                    & col("revoked").eq(revoked)
                    & (col("expires_at").is_null() | col("expires_at").gt(now)),
            )
            .order_by(col("id"))
            .get()
            .await
    }

    pub async fn find_for_user(id: &str, uid: i64) -> laravel::Result<Option<Self>> {
        Self::query()
            .filter(col("id").eq(id) & col("user_id").eq(uid))
            .first()
            .await
    }

    pub async fn insert(
        id: &str,
        user_id: Option<i64>,
        client_id: i64,
        name: Option<&str>,
        scopes: &str,
        expires_at: DateTime,
        now: DateTime,
    ) -> laravel::Result<()> {
        let revoked = false;
        db::table("oauth_access_tokens")
            .insert(values! {
                id: id,
                user_id: user_id,
                client_id: client_id,
                name: name,
                scopes: scopes,
                revoked: revoked,
                created_at: now,
                updated_at: now,
                expires_at: expires_at,
            })
            .await?;

        Ok(())
    }

    pub async fn revoke(id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::table("oauth_access_tokens")
            .filter(col("id").eq(id))
            .update(values! { revoked: revoked })
            .await?;

        Ok(())
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "client_id": self.client_id,
            "name": self.name,
            "scopes": scopes_of(self.scopes.as_deref()),
            "revoked": self.revoked,
            "created_at": datetime_or_empty(self.created_at),
            "updated_at": datetime_or_empty(self.updated_at),
            "expires_at": datetime_or_empty(self.expires_at),
        })
    }
}

// ---------------------------------------------------------------------------
// oauth_refresh_tokens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, db::FromRow)]
pub struct RefreshToken {
    pub id: String,
    pub access_token_id: String,
    pub revoked: bool,
    pub expires_at: Option<DateTime>,
}

impl RefreshToken {
    fn query() -> db::Builder {
        db::table("oauth_refresh_tokens").select(REFRESH_TOKEN_COLUMNS)
    }

    pub async fn find(id: &str) -> laravel::Result<Option<Self>> {
        Self::query().filter(col("id").eq(id)).first().await
    }

    pub async fn insert(
        id: &str,
        access_token_id: &str,
        expires_at: DateTime,
    ) -> laravel::Result<()> {
        let revoked = false;
        db::table("oauth_refresh_tokens")
            .insert(values! {
                id: id,
                access_token_id: access_token_id,
                revoked: revoked,
                expires_at: expires_at,
            })
            .await?;

        Ok(())
    }

    pub async fn revoke(id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::table("oauth_refresh_tokens")
            .filter(col("id").eq(id))
            .update(values! { revoked: revoked })
            .await?;

        Ok(())
    }

    pub async fn revoke_for_access(access_token_id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::table("oauth_refresh_tokens")
            .filter(col("access_token_id").eq(access_token_id))
            .update(values! { revoked: revoked })
            .await?;

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// oauth_auth_codes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, db::FromRow)]
pub struct AuthCode {
    pub id: String,
    pub user_id: i64,
    pub client_id: i64,
    pub scopes: Option<String>,
    pub revoked: bool,
    pub expires_at: Option<DateTime>,
}

impl AuthCode {
    fn query() -> db::Builder {
        db::table("oauth_auth_codes").select(AUTH_CODE_COLUMNS)
    }

    pub async fn find(id: &str) -> laravel::Result<Option<Self>> {
        Self::query().filter(col("id").eq(id)).first().await
    }

    pub async fn insert(
        id: &str,
        user_id: i64,
        client_id: i64,
        scopes: &str,
        expires_at: DateTime,
    ) -> laravel::Result<()> {
        let revoked = false;
        db::table("oauth_auth_codes")
            .insert(values! {
                id: id,
                user_id: user_id,
                client_id: client_id,
                scopes: scopes,
                revoked: revoked,
                expires_at: expires_at,
            })
            .await?;

        Ok(())
    }

    pub async fn revoke(id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::table("oauth_auth_codes")
            .filter(col("id").eq(id))
            .update(values! { revoked: revoked })
            .await?;

        Ok(())
    }

    /// 授权码里的 scope 列表（Passport 存 JSON 文本）。
    pub fn scope_list(&self) -> Vec<String> {
        self.scopes
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default()
    }
}
