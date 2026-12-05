//! OAuth2（Passport 兼容）的 Bearer token 校验。
//!
//! 与 PHP/Go 对齐的三层语义：
//!
//! 1. Session / remember cookie 登录的请求等价于 Passport 的 transient
//!    token：拥有全部权限，scope 校验直接放行。
//! 2. `Authorization: Bearer <JWT>` 的请求：RS256 验签 → 用 `jti` 查
//!    `oauth_access_tokens` → 检查 `revoked` / `expires_at` → 按存储的
//!    scope 列表判断。签名无效或 token 无效一律视为未登录（401），
//!    scope 不满足返回 403 `{"message":"Invalid scope(s) provided."}`。
//! 3. 密钥与 Passport 一致放在 `storage/oauth-private.key` /
//!    `oauth-public.key`（PKCS#1 PEM），缺失时生成 2048 位密钥对。
//!
//! 注意 scope 名称沿用 PHP `AuthServiceProvider` 里的字符串
//! （`User.Read`、`Player.ReadWrite`、`Closet.ReadWrtie`……其中
//! `Closet.ReadWrtie` 是 PHP 源头的拼写笔误，四端必须保持一致）。

use std::sync::{Arc, OnceLock};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::prelude::*;
use rsa::pkcs1v15::{Signature, SigningKey, VerifyingKey};
use rsa::sha2::Sha256;
use rsa::signature::{SignatureEncoding, Signer, Verifier};
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde_json::{Map, Value, json};

use crate::models::user::User;
use crate::support::{auth, storage};

/// scope 名 → 语言包 key（`/oauth/scopes` 展示用，与 PHP 一一对应）。
pub fn scope_map() -> &'static [(&'static str, &'static str)] {
    &[
        ("User.Read", "auth.oauth.scope.user.read"),
        ("Notification.Read", "auth.oauth.scope.notification.read"),
        (
            "Notification.ReadWrite",
            "auth.oauth.scope.notification.readwrite",
        ),
        ("Player.Read", "auth.oauth.scope.player.read"),
        ("Player.ReadWrite", "auth.oauth.scope.player.readwrite"),
        ("Closet.Read", "auth.oauth.scope.closet.read"),
        // PHP 源头的拼写笔误：`ReadWrtie`。为了兼容既有客户端，保持原样。
        ("Closet.ReadWrtie", "auth.oauth.scope.closet.readwrite"),
        (
            "UsersManagement.Read",
            "auth.oauth.scope.users-management.read",
        ),
        (
            "UsersManagement.ReadWrite",
            "auth.oauth.scope.users-management.readwrite",
        ),
        (
            "PlayersManagement.Read",
            "auth.oauth.scope.players-management.read",
        ),
        (
            "PlayersManagement.ReadWrite",
            "auth.oauth.scope.players-management.readwrite",
        ),
        (
            "ClosetManagement.Read",
            "auth.oauth.scope.closet-management.read",
        ),
        (
            "ClosetManagement.ReadWrite",
            "auth.oauth.scope.closet-management.readwrite",
        ),
        (
            "ReportsManagement.Read",
            "auth.oauth.scope.reports-management.read",
        ),
        (
            "ReportsManagement.ReadWrite",
            "auth.oauth.scope.reports-management.readwrite",
        ),
    ]
}

// ---------------------------------------------------------------------------
// RSA 密钥
// ---------------------------------------------------------------------------

pub struct Keys {
    pub private: RsaPrivateKey,
    pub public: RsaPublicKey,
}

static KEYS: OnceLock<Arc<Keys>> = OnceLock::new();

fn private_key_path() -> std::path::PathBuf {
    storage::storage_root().join("oauth-private.key")
}

fn public_key_path() -> std::path::PathBuf {
    storage::storage_root().join("oauth-public.key")
}

/// 进程级共享密钥：从 `storage/` 读取；文件缺失时生成并落盘（与 Go 一致）。
///
/// `OnceLock` 保证并发调用只采用一份结果：赛跑中落败的线程也必须返回
/// 已存入的那份，否则签发与验签会在同进程内使用不同的密钥对。
pub fn keys() -> laravel::Result<Arc<Keys>> {
    if let Some(keys) = KEYS.get() {
        return Ok(Arc::clone(keys));
    }

    let keys = Arc::new(load_or_generate()?);
    match KEYS.set(Arc::clone(&keys)) {
        Ok(()) => Ok(keys),
        // 另一个线程先存入了它的那份：以它为准。
        Err(_) => Ok(Arc::clone(KEYS.get().expect("stored by racing thread"))),
    }
}

/// 探针：确认私钥/公钥确属同一对（磁盘上可能残留竞写产生的错配文件）。
fn pair_matches(keys: &Keys) -> bool {
    let signing = SigningKey::<Sha256>::new(keys.private.clone());
    let signature = signing.sign(b"neoskin-key-probe");

    VerifyingKey::<Sha256>::new(keys.public.clone())
        .verify(b"neoskin-key-probe", &signature)
        .is_ok()
}

fn load_or_generate() -> laravel::Result<Keys> {
    use rsa::pkcs1::{DecodeRsaPrivateKey, EncodeRsaPrivateKey, EncodeRsaPublicKey};
    use rsa::pkcs8::{DecodePrivateKey, LineEnding};

    let private_path = private_key_path();

    if let Ok(data) = std::fs::read_to_string(&private_path) {
        let private = RsaPrivateKey::from_pkcs1_pem(&data)
            .or_else(|_| RsaPrivateKey::from_pkcs8_pem(&data))
            .map_err(|e| laravel::Error::msg(format!("invalid oauth private key: {e}")))?;
        let public_path = public_key_path();
        let public = match std::fs::read_to_string(&public_path) {
            // 兼容两种 PEM 标签（与 Go 一致）：PKCS#1 的
            // `RSA PUBLIC KEY` 与 SPKI 的 `PUBLIC KEY`。
            Ok(data) => rsa::pkcs1::DecodeRsaPublicKey::from_pkcs1_pem(&data)
                .or_else(|_| rsa::pkcs8::DecodePublicKey::from_public_key_pem(&data))
                .map_err(|e| laravel::Error::msg(format!("invalid oauth public key: {e}")))?,
            Err(_) => RsaPublicKey::from(&private),
        };

        let keys = Keys { private, public };
        if pair_matches(&keys) {
            return Ok(keys);
        }
        // 私钥与公钥不是一对：按缺失处理，重新生成并覆盖。
    }

    let mut rng = rsa::rand_core::OsRng;
    let private = RsaPrivateKey::new(&mut rng, 2048)
        .map_err(|e| laravel::Error::msg(format!("generate rsa key: {e}")))?;
    let public = RsaPublicKey::from(&private);

    // 落盘尽力而为：目录不可写时仍在进程内可用（测试环境不会报错）。
    if let Some(dir) = private_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(pem) = private.to_pkcs1_pem(LineEnding::LF) {
        let _ = std::fs::write(&private_path, pem.as_bytes());
    }
    if let Ok(pem) = public.to_pkcs1_pem(LineEnding::LF) {
        let _ = std::fs::write(public_key_path(), pem.as_bytes());
    }

    Ok(Keys { private, public })
}

// ---------------------------------------------------------------------------
// JWT（RS256，最小结构与 league/oauth2-server 一致）
// ---------------------------------------------------------------------------

/// 签发最小 JWT（`{jti, sub, aud, ...}` 由调用方给）。
pub fn sign_rs256(claims: &Map<String, Value>) -> laravel::Result<String> {
    let keys = keys()?;

    let mut header = Map::new();
    header.insert("typ".into(), json!("JWT"));
    header.insert("alg".into(), json!("RS256"));

    let head = URL_SAFE_NO_PAD.encode(Value::Object(header).to_string());
    let body = URL_SAFE_NO_PAD.encode(Value::Object(claims.clone()).to_string());
    let input = format!("{head}.{body}");

    let signing = SigningKey::<Sha256>::new(keys.private.clone());
    let signature = signing.sign(input.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(signature.to_bytes());

    Ok(format!("{input}.{signature}"))
}

/// 验签并返回 claims；任何一步失败都返回 `None`（调用方按未登录处理）。
pub fn verify_rs256(token: &str) -> Option<Map<String, Value>> {
    let keys = keys().ok()?;

    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return None;
    }

    let input = format!("{}.{}", parts[0], parts[1]);
    let signature = URL_SAFE_NO_PAD.decode(parts[2]).ok()?;
    let signature = Signature::try_from(signature.as_slice()).ok()?;

    let verifying = VerifyingKey::<Sha256>::new(keys.public.clone());
    verifying.verify(input.as_bytes(), &signature).ok()?;

    let payload = URL_SAFE_NO_PAD.decode(parts[1]).ok()?;
    serde_json::from_slice(&payload).ok()
}

/// 用 APP_KEY 签 HS256 JWT（Passport 的 transient token / `laravel_token` cookie）。
pub fn sign_hs256(claims: &Map<String, Value>) -> laravel::Result<String> {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;

    let key = crate::support::remember::app_key_bytes()?;

    let mut header = Map::new();
    header.insert("typ".into(), json!("JWT"));
    header.insert("alg".into(), json!("HS256"));

    let head = URL_SAFE_NO_PAD.encode(Value::Object(header).to_string());
    let body = URL_SAFE_NO_PAD.encode(Value::Object(claims.clone()).to_string());
    let input = format!("{head}.{body}");

    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&key)
        .map_err(|_| laravel::Error::msg("invalid APP_KEY"))?;
    mac.update(input.as_bytes());

    Ok(format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    ))
}

/// 随机 token（refresh token 等用，与 Go 的 RandomToken 一致）。
pub fn random_token(length: usize) -> String {
    use rsa::rand_core::RngCore;

    // base64 每 3 字节出 4 字符，多备一些字节保证截取满 `length`。
    let mut buffer = vec![0u8; length + 12];
    rsa::rand_core::OsRng.fill_bytes(&mut buffer);

    let encoded = URL_SAFE_NO_PAD.encode(buffer);
    encoded.chars().take(length).collect()
}

// ---------------------------------------------------------------------------
// 签发（Passport `TokenRepository` 的等价物）
// ---------------------------------------------------------------------------

/// Passport 默认 access token 有效期：一年。
pub const TOKEN_TTL_SECONDS: i64 = 31_536_000;
/// 授权码有效期：Passport `Passport::$authorizationCodeTTL` 的默认 10 分钟。
pub const CODE_TTL_SECONDS: i64 = 600;

pub struct Issued {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub token_id: String,
    pub expires_in: i64,
}

/// 时间 → Unix 秒（`civil::DateTime` 按 UTC 语义解释）。
fn unix_seconds(value: laravel::time::civil::DateTime) -> i64 {
    let date = value.date();
    let time = value.time();

    storage::days_from_civil(
        i64::from(date.year()),
        i64::from(date.month()),
        i64::from(date.day()),
    ) * 86_400
        + i64::from(time.hour()) * 3_600
        + i64::from(time.minute()) * 60
        + i64::from(time.second())
}

/// 签发 access token（可选 refresh token）。
///
/// 与 Passport 一致：`aud` 是客户端 id 的数组，`sub` 是用户 id（客户端凭据
/// 场景下用客户端 id），scope 同时写进 JWT 与 `oauth_access_tokens`。
pub async fn issue(
    user_id: Option<i64>,
    client_id: i64,
    name: Option<&str>,
    scopes: &[String],
    with_refresh: bool,
) -> laravel::Result<Issued> {
    let token_id = crate::support::hash::random_hex(20);
    let now = storage::now_datetime();
    let ttl = std::time::Duration::from_secs(TOKEN_TTL_SECONDS as u64);
    let expires_at = now + ttl;

    let scopes_json = serde_json::to_string(scopes).unwrap_or_else(|_| "[]".to_string());
    crate::models::oauth::AccessToken::insert(
        &token_id,
        user_id,
        client_id,
        name,
        &scopes_json,
        expires_at,
        now,
    )
    .await?;

    let mut claims = Map::new();
    claims.insert("aud".into(), json!([client_id.to_string()]));
    claims.insert("jti".into(), json!(token_id));
    claims.insert("iat".into(), json!(unix_seconds(now)));
    claims.insert("nbf".into(), json!(unix_seconds(now)));
    claims.insert("exp".into(), json!(unix_seconds(expires_at)));
    claims.insert(
        "sub".into(),
        json!(user_id.unwrap_or(client_id).to_string()),
    );
    claims.insert("scopes".into(), json!(scopes));

    let access_token = sign_rs256(&claims)?;

    let refresh_token = if with_refresh {
        let refresh = crate::support::hash::random_hex(20);
        crate::models::oauth::RefreshToken::insert(&refresh, &token_id, expires_at).await?;
        Some(refresh)
    } else {
        None
    };

    Ok(Issued {
        access_token,
        refresh_token,
        token_id,
        expires_in: TOKEN_TTL_SECONDS,
    })
}

// ---------------------------------------------------------------------------
// Bearer token → 数据库校验 → scope 判断
// ---------------------------------------------------------------------------

/// 从数据库读出的 access token（Passport 的 `Token` 模型）。
#[derive(Debug, Clone)]
pub struct AccessToken {
    pub id: String,
    pub user_id: Option<i64>,
    pub client_id: i64,
    pub name: Option<String>,
    pub scopes: Vec<String>,
}

/// 解析并校验请求的 Bearer token；无效或不带 token 返回 `None`（与 Go 一致）。
pub async fn bearer_token(request: &Request) -> laravel::Result<Option<AccessToken>> {
    let Some(raw) = request.bearer_token() else {
        return Ok(None);
    };

    let Some(claims) = verify_rs256(raw) else {
        return Ok(None);
    };
    let Some(Value::String(jti)) = claims.get("jti") else {
        return Ok(None);
    };

    // Passport 把 scopes 存成 JSON 数组文本；revoked 是布尔列。
    let row: Option<AccessTokenRow> = laravel::db::table("oauth_access_tokens")
        .select([
            "user_id",
            "client_id",
            "name",
            "scopes",
            "revoked",
            "expires_at",
        ])
        .filter(laravel::db::col("id").eq(jti.as_str()))
        .first()
        .await?;

    let Some(row) = row else { return Ok(None) };
    if row.revoked != 0 {
        return Ok(None);
    }
    if let Some(expires_at) = row.expires_at
        && expires_at <= now_civil()
    {
        return Ok(None);
    }

    let scopes = row
        .scopes
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .unwrap_or_default();

    Ok(Some(AccessToken {
        id: jti.clone(),
        user_id: row.user_id,
        client_id: row.client_id,
        name: row.name,
        scopes,
    }))
}

#[derive(laravel::db::FromRow)]
struct AccessTokenRow {
    user_id: Option<i64>,
    client_id: i64,
    name: Option<String>,
    scopes: Option<String>,
    revoked: i64,
    expires_at: Option<laravel::time::civil::DateTime>,
}

/// 当前时刻（库里的 `expires_at` 与同一时区比较，四端统一存本地时间）。
fn now_civil() -> laravel::time::civil::DateTime {
    let text = laravel::now().format("%Y-%m-%dT%H:%M:%S");
    text.parse()
        .unwrap_or_else(|_| laravel::time::civil::DateTime::new(2026, 1, 1, 0, 0, 0, 0).unwrap())
}

// ---------------------------------------------------------------------------
// authorize：session（transient，全通过）或 Bearer（scope 校验）
// ---------------------------------------------------------------------------

/// 当前请求的操作者。`uid()` 供「只能操作自己资源」的判断使用。
#[derive(Debug)]
pub enum Actor {
    /// Session / remember cookie 登录（Passport transient token）。
    Session(User),
    /// Bearer token（scope 受限）。
    Token { uid: i64, scopes: Vec<String> },
}

impl Actor {
    pub fn uid(&self) -> i64 {
        match self {
            Actor::Session(user) => user.uid,
            Actor::Token { uid, .. } => *uid,
        }
    }

    /// 需要完整用户对象时按 uid 加载（Bearer 场景）。
    pub async fn user(&self) -> laravel::Result<Option<User>> {
        match self {
            Actor::Session(user) => Ok(Some(user.clone())),
            Actor::Token { uid, .. } => User::find_by_id(*uid).await,
        }
    }
}

/// Passport 风格的 scope 判断：session 登录全通过；`*` 是超级 scope。
pub fn has_any_scope(granted: Option<&[String]>, required: &[&str]) -> bool {
    if required.is_empty() {
        return true;
    }

    let Some(granted) = granted else {
        // 无 Bearer token（transient token）→ 全部权限。
        return true;
    };
    if granted.iter().any(|scope| scope == "*") {
        return true;
    }

    required
        .iter()
        .any(|want| granted.iter().any(|scope| scope == want))
}

/// 统一鉴权入口：session 登录 → `Actor::Session`；Bearer token → 校验 scope；
/// 都没有 → 401。scope 不满足 → 403。
///
/// 用法与 `api::require_user` 相同：
/// `match oauth::authorize(&request, &["Player.Read"])? { Ok(actor) => .., Err(resp) => return Ok(resp) }`
pub async fn authorize(
    request: &Request,
    required: &[&str],
) -> laravel::Result<Result<Actor, Response>> {
    if let Some(user) = auth::current_user(request).await? {
        return Ok(Ok(Actor::Session(user)));
    }

    if let Some(token) = bearer_token(request).await? {
        if !has_any_scope(Some(&token.scopes), required) {
            return Ok(Err(Json(
                json!({ "message": "Invalid scope(s) provided." }),
            )
            .into_response()
            .with_status(403)));
        }

        return Ok(Ok(Actor::Token {
            uid: token.user_id.unwrap_or(0),
            scopes: token.scopes,
        }));
    }

    Ok(Err(super::api::unauthenticated()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn scope_map_matches_php() {
        let map: HashMap<&str, &str> = scope_map().iter().copied().collect();
        // PHP 源头的笔误必须保留，否则存量客户端的 scope 会失配。
        assert_eq!(
            map.get("Closet.ReadWrtie"),
            Some(&"auth.oauth.scope.closet.readwrite")
        );
        assert!(!map.contains_key("Closet.ReadWrite"));
    }

    #[test]
    fn has_any_scope_semantics() {
        let granted = vec!["player.read".to_string()];
        // 空要求 → 放行；无 token（transient）→ 放行；`*` → 放行。
        assert!(has_any_scope(Some(&granted), &[]));
        assert!(has_any_scope(None, &["anything"]));
        assert!(has_any_scope(Some(&["*".to_string()]), &["anything"]));
        // 精确匹配，不做前缀推导。
        assert!(has_any_scope(Some(&granted), &["player.read", "other"]));
        assert!(!has_any_scope(Some(&granted), &["player.readwrite"]));
    }

    #[test]
    fn jwt_roundtrip() {
        let mut claims = Map::new();
        claims.insert("jti".into(), json!("token-abc"));
        claims.insert("sub".into(), json!("1"));

        let token = sign_rs256(&claims).expect("sign");
        let verified = verify_rs256(&token).expect("verify");
        assert_eq!(verified.get("jti"), Some(&json!("token-abc")));

        // 篡改 payload 后必须验签失败。
        let parts: Vec<&str> = token.split('.').collect();
        let forged = format!("{}.{}.{}", parts[0], parts[1], "AAAA");
        assert!(verify_rs256(&forged).is_none());
        assert!(verify_rs256("not-a-jwt").is_none());
    }

    #[test]
    fn random_token_is_url_safe() {
        let token = random_token(40);
        assert_eq!(token.len(), 40);
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
    }
}
