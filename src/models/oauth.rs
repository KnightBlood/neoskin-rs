//! OAuth2 相关表：`oauth_clients`、`oauth_access_tokens`、
//! `oauth_refresh_tokens`、`oauth_auth_codes`、`oauth_personal_access_clients`。
//!
//! 表结构完全沿用 Passport 的迁移，四端共用同一份数据库。`revoked` 在
//! SQLite 是 0/1、PostgreSQL 是 boolean，统一按 `bool` 读。

use laravel::db;
use laravel::time::civil::DateTime;
use serde_json::{Value, json};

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
    pub async fn find(id: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, user_id, name, secret, provider, redirect, personal_access_client, \
             password_client, revoked, created_at, updated_at \
             FROM oauth_clients WHERE id = {id} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    pub async fn for_user(uid: i64) -> laravel::Result<Vec<Self>> {
        db::query!(
            "SELECT id, user_id, name, secret, provider, redirect, personal_access_client, \
             password_client, revoked, created_at, updated_at \
             FROM oauth_clients WHERE user_id = {uid} ORDER BY id"
        )
        .select_as()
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
        db::query!(
            "INSERT INTO oauth_clients \
             (user_id, name, secret, redirect, personal_access_client, password_client, revoked, \
              created_at, updated_at) \
             VALUES ({uid}, {name}, {secret}, {redirect}, {off}, {off}, {off}, {now}, {now})"
        )
        .insert()
        .await?;

        // MySQL 不支持 `RETURNING`，按「uid + 名称 + 密钥」回查。
        Ok(db::query!(
            "SELECT id FROM oauth_clients WHERE user_id = {uid} AND name = {name} \
             AND secret = {secret} ORDER BY id DESC LIMIT 1"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or_default())
    }

    pub async fn update(id: i64, name: &str, redirect: &str, now: DateTime) -> laravel::Result<()> {
        db::query!(
            "UPDATE oauth_clients SET name = {name}, redirect = {redirect}, updated_at = {now} \
             WHERE id = {id}"
        )
        .update()
        .await?;

        Ok(())
    }

    pub async fn delete(id: i64) -> laravel::Result<()> {
        db::query!("DELETE FROM oauth_clients WHERE id = {id}")
            .delete()
            .await?;

        Ok(())
    }

    /// Passport 的 `personal_access` 客户端（`/oauth/personal-access-tokens` 用）。
    pub async fn personal_access_client() -> laravel::Result<Option<Self>> {
        let Some(client_id) =
            db::query!("SELECT client_id FROM oauth_personal_access_clients ORDER BY id LIMIT 1")
                .scalar::<i64>()
                .await?
        else {
            return Ok(None);
        };

        Self::find(client_id).await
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
    pub async fn find(id: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, user_id, client_id, name, scopes, revoked, created_at, updated_at, \
             expires_at FROM oauth_access_tokens WHERE id = {id} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 未撤销、未过期的 token（Passport `Token::notExpired()` 的语义）。
    pub async fn active_for_user(uid: i64, now: DateTime) -> laravel::Result<Vec<Self>> {
        let revoked = false;
        db::query!(
            "SELECT id, user_id, client_id, name, scopes, revoked, created_at, updated_at, \
             expires_at FROM oauth_access_tokens \
             WHERE user_id = {uid} AND revoked = {revoked} AND (expires_at IS NULL OR expires_at > {now}) \
             ORDER BY id"
        )
        .select_as()
        .await
    }

    pub async fn find_for_user(id: &str, uid: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, user_id, client_id, name, scopes, revoked, created_at, updated_at, \
             expires_at FROM oauth_access_tokens \
             WHERE id = {id} AND user_id = {uid} LIMIT 1"
        )
        .select_one_as()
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
        db::query!(
            "INSERT INTO oauth_access_tokens \
             (id, user_id, client_id, name, scopes, revoked, created_at, updated_at, expires_at) \
             VALUES ({id}, {user_id}, {client_id}, {name}, {scopes}, {revoked}, {now}, {now}, {expires_at})"
        )
        .insert()
        .await?;

        Ok(())
    }

    pub async fn revoke(id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::query!("UPDATE oauth_access_tokens SET revoked = {revoked} WHERE id = {id}")
            .update()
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
    pub async fn find(id: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, access_token_id, revoked, expires_at FROM oauth_refresh_tokens \
             WHERE id = {id} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    pub async fn insert(
        id: &str,
        access_token_id: &str,
        expires_at: DateTime,
    ) -> laravel::Result<()> {
        let revoked = false;
        db::query!(
            "INSERT INTO oauth_refresh_tokens (id, access_token_id, revoked, expires_at) \
             VALUES ({id}, {access_token_id}, {revoked}, {expires_at})"
        )
        .insert()
        .await?;

        Ok(())
    }

    pub async fn revoke(id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::query!("UPDATE oauth_refresh_tokens SET revoked = {revoked} WHERE id = {id}")
            .update()
            .await?;

        Ok(())
    }

    pub async fn revoke_for_access(access_token_id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::query!(
            "UPDATE oauth_refresh_tokens SET revoked = {revoked} WHERE access_token_id = {access_token_id}"
        )
        .update()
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
    pub async fn find(id: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, user_id, client_id, scopes, revoked, expires_at FROM oauth_auth_codes \
             WHERE id = {id} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    pub async fn insert(
        id: &str,
        user_id: i64,
        client_id: i64,
        scopes: &str,
        expires_at: DateTime,
    ) -> laravel::Result<()> {
        let revoked = false;
        db::query!(
            "INSERT INTO oauth_auth_codes (id, user_id, client_id, scopes, revoked, expires_at) \
             VALUES ({id}, {user_id}, {client_id}, {scopes}, {revoked}, {expires_at})"
        )
        .insert()
        .await?;

        Ok(())
    }

    pub async fn revoke(id: &str) -> laravel::Result<()> {
        let revoked = true;
        db::query!("UPDATE oauth_auth_codes SET revoked = {revoked} WHERE id = {id}")
            .update()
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
