//! OAuth2 端点：Passport 13 的 JSON API（`/oauth/*`）。
//!
//! 与 PHP 的对应关系：
//!
//! - `/oauth/scopes`、`/oauth/clients`、`/oauth/personal-access-tokens`、
//!   `/oauth/tokens` 是 Passport 自带的资源路由，这里逐条复刻其输出形状；
//! - `/oauth/authorize` 的同意页由 Passport 的 Blade 模板渲染，这里直接输出
//!   一份等价的最小 HTML（确认 → 发放授权码，拒绝 → 带 `access_denied` 回跳）；
//! - `/oauth/token` 支持 `authorization_code` / `refresh_token` /
//!   `client_credentials` 三种 grant（Passport 默认关闭 password grant）；
//! - `/oauth/token/refresh` 对应 `TransientTokenController@refresh`：下发
//!   `laravel_token` cookie（HS256，APP_KEY 签名）。

use base64::Engine;
use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::models::oauth::{AccessToken, AuthCode, Client, RefreshToken};
use crate::models::user::User;
use laravel::time::ToSpan;

use crate::support::{api, hash, locale, oauth, query, storage, validation};

/// 同意页在 session 里暂存的字段。
const AUTHORIZE_KEYS: [&str; 5] = [
    "oauth_auth_token",
    "oauth_client_id",
    "oauth_redirect_uri",
    "oauth_state",
    "oauth_scopes",
];

fn split_scopes(raw: &str) -> Vec<String> {
    raw.replace(',', " ")
        .split_whitespace()
        .map(|scope| scope.to_string())
        .collect()
}

/// Passport `Client::redirectsTo()`：注册的多个地址用逗号分隔，必须精确匹配。
fn redirect_allowed(registered: &str, target: &str) -> bool {
    !target.is_empty()
        && registered
            .split(',')
            .map(str::trim)
            .any(|candidate| candidate == target)
}

fn expired_at(
    value: Option<laravel::time::civil::DateTime>,
    now: laravel::time::civil::DateTime,
) -> bool {
    value.is_none_or(|value| value <= now)
}

/// scope 是否已注册（默认表或 `scopes` 表）。
async fn known_scope(name: &str) -> laravel::Result<bool> {
    if oauth::scope_map().iter().any(|(key, _)| *key == name) {
        return Ok(true);
    }

    Ok(
        db::query!("SELECT COUNT(*) FROM scopes WHERE name = {name}")
            .scalar::<i64>()
            .await?
            .unwrap_or(0)
            > 0,
    )
}

/// `GET /oauth/scopes`：`[{id, description}]`（description 是语言包 key）。
pub async fn scopes() -> laravel::Result<Response> {
    let mut all: Vec<(String, String)> = oauth::scope_map()
        .iter()
        .map(|(name, key)| (name.to_string(), key.to_string()))
        .collect();

    let rows: Vec<ScopeRow> = db::query!("SELECT name, description FROM scopes ORDER BY name")
        .select_as()
        .await?;
    for row in rows {
        if !all.iter().any(|(name, _)| *name == row.name) {
            all.push((row.name, row.description));
        }
    }
    all.sort_by(|left, right| left.0.cmp(&right.0));

    let data: Vec<Value> = all
        .into_iter()
        .map(|(name, description)| json!({ "id": name, "description": description }))
        .collect();

    Ok(Json(Value::Array(data)).into_response())
}

#[derive(db::FromRow)]
struct ScopeRow {
    name: String,
    description: String,
}

/// 登录用户；未登录 401。
async fn current(request: &Request) -> laravel::Result<Result<User, Response>> {
    api::require_user(request).await
}

fn not_found() -> Response {
    Json(json!({ "message": "Not Found" }))
        .into_response()
        .with_status(404)
}

fn no_content() -> Response {
    "".to_string().with_status(204)
}

/// `GET /oauth/clients`：当前用户的客户端。
pub async fn clients(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let rows = Client::for_user(user.uid).await?;
    let data: Vec<Value> = rows.iter().map(Client::to_json).collect();

    Ok(Json(Value::Array(data)).into_response())
}

/// `POST /oauth/clients`：创建客户端，明文密钥只在这一次返回。
pub async fn store_client(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let body: Value = request.parse()?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let redirect = body
        .get("redirect")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut errors = Map::new();
    if name.is_empty() {
        errors.insert(
            "name".into(),
            json!([validation::required(&locale_code, "name")]),
        );
    }
    if redirect.is_empty() {
        errors.insert(
            "redirect".into(),
            json!([validation::required(&locale_code, "redirect")]),
        );
    }
    if !errors.is_empty() {
        return Ok(validation::failed(errors));
    }

    let secret = hash::random_hex(20);
    let hashed = hash::hash_password(&secret, None)
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    let now = storage::now_datetime();
    let id = Client::create(user.uid, &name, &hashed, &redirect, now).await?;

    let Some(client) = Client::find(id).await? else {
        return Ok(api::failure("客户端创建失败", 1));
    };
    let mut payload = client.to_json();
    if let Some(object) = payload.as_object_mut() {
        object.insert("plain_secret".into(), json!(secret));
    }

    Ok(Json(payload).into_response())
}

/// 取客户端并确认属于当前用户（Passport `ClientRepository::findForUser`）。
async fn owned_client(request: &Request, id: i64) -> laravel::Result<Result<Client, Response>> {
    let user = match current(request).await? {
        Ok(user) => user,
        Err(response) => return Ok(Err(response)),
    };
    let Some(client) = Client::find(id).await? else {
        return Ok(Err(not_found()));
    };
    if client.user_id != Some(user.uid) {
        return Ok(Err(not_found()));
    }

    Ok(Ok(client))
}

/// `PUT /oauth/clients/{client_id}`：改名 / 改回调地址（未给的字段保持原值）。
pub async fn update_client(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return Ok(not_found());
    };
    let client = match owned_client(&request, id).await? {
        Ok(client) => client,
        Err(response) => return Ok(response),
    };

    let body: Value = request.parse()?;
    let pick = |key: &str, fallback: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(fallback)
            .to_string()
    };
    let name = pick("name", &client.name);
    let redirect = pick("redirect", &client.redirect);

    Client::update(id, &name, &redirect, storage::now_datetime()).await?;

    match Client::find(id).await? {
        Some(client) => Ok(Json(client.to_json()).into_response()),
        None => Ok(not_found()),
    }
}

/// `DELETE /oauth/clients/{client_id}`：删除客户端（204）。
pub async fn delete_client(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return Ok(not_found());
    };
    match owned_client(&request, id).await? {
        Ok(_) => {
            Client::delete(id).await?;
            Ok(no_content())
        }
        Err(response) => Ok(response),
    }
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }

    out
}

/// `GET /oauth/authorize`：校验参数并在 session 里暂存授权请求，返回同意页。
pub async fn authorize(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let session = request.session()?.clone();

    let client_id = query::positive(query::param(&request, "client_id"), 0);
    let redirect_uri = query::param(&request, "redirect_uri").unwrap_or_default();
    let response_type =
        query::param(&request, "response_type").unwrap_or_else(|| "code".to_string());
    let state = query::param(&request, "state").unwrap_or_default();
    let mut scopes = split_scopes(&query::param(&request, "scope").unwrap_or_default());

    let Some(client) = Client::find(client_id).await? else {
        return Ok(bad_request("invalid_client"));
    };
    if client.revoked {
        return Ok(bad_request("invalid_client"));
    }
    if !redirect_allowed(&client.redirect, &redirect_uri) {
        return Ok(bad_request("invalid_redirect_uri"));
    }
    if response_type != "code" {
        return Ok(bad_request("unsupported_response_type"));
    }
    if scopes.is_empty() {
        scopes = vec!["User.Read".to_string()];
    }
    for scope in &scopes {
        if !known_scope(scope).await? {
            return Ok(bad_request("invalid_scope"));
        }
    }

    let auth_token = hash::random_hex(20);
    session.put("oauth_auth_token", auth_token.clone());
    session.put("oauth_client_id", client_id);
    session.put("oauth_redirect_uri", redirect_uri);
    session.put("oauth_state", state);
    session.put("oauth_scopes", scopes.clone());

    let mut items = String::new();
    for scope in &scopes {
        let description = oauth::scope_map()
            .iter()
            .find(|(name, _)| name == scope)
            .map(|(_, key)| key.to_string())
            .unwrap_or_default();
        items.push_str(&format!(
            "<li><code>{}</code> — {}</li>",
            escape_html(scope),
            escape_html(&description)
        ));
    }

    let page = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta name=\"csrf-token\" content=\"{}\"><title>Authorize</title></head><body>\
         <h1>Authorize application</h1>\
         <p>“{}” requests access to your account ({}).</p><ul>{}</ul>\
         <form method=\"post\" action=\"/oauth/authorize\">\
         <input type=\"hidden\" name=\"auth_token\" value=\"{}\">\
         <button type=\"submit\">Authorize</button>\
         <button type=\"button\" onclick=\"fetch('/oauth/authorize',{{method:'DELETE'}}).then(()=>location.reload())\">Deny</button>\
         </form></body></html>",
        escape_html(&session.token()),
        escape_html(&client.name),
        escape_html(&user.nickname),
        items,
        escape_html(&auth_token)
    );

    Ok(page.with_header("content-type", "text/html; charset=utf-8"))
}

fn bad_request(error: &str) -> Response {
    Json(json!({ "error": error }))
        .into_response()
        .with_status(400)
}

/// `POST /oauth/authorize`：确认授权，发授权码并回跳。
pub async fn approve(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let session = request.session()?.clone();

    let body: Value = request.parse()?;
    let posted = body
        .get("auth_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let stored: Option<String> = session.get("oauth_auth_token");
    if stored.as_deref() != Some(posted.as_str()) || posted.is_empty() {
        return Ok(Json(json!({ "message": "Forbidden" }))
            .into_response()
            .with_status(403));
    }

    let client_id: i64 = session.get("oauth_client_id").unwrap_or_default();
    let redirect_uri: String = session.get("oauth_redirect_uri").unwrap_or_default();
    let state: String = session.get("oauth_state").unwrap_or_default();
    let scopes: Vec<String> = session.get("oauth_scopes").unwrap_or_default();

    let code = hash::random_hex(40);
    let now = storage::now_datetime();
    let expires_at = now + std::time::Duration::from_secs(oauth::CODE_TTL_SECONDS as u64);
    let scopes_json = serde_json::to_string(&scopes).unwrap_or_else(|_| "[]".to_string());
    AuthCode::insert(&code, user.uid, client_id, &scopes_json, expires_at).await?;

    for key in AUTHORIZE_KEYS {
        session.forget(key);
    }

    let separator = if redirect_uri.contains('?') { '&' } else { '?' };
    let mut target = format!("{redirect_uri}{separator}code={}", url_encode(&code));
    if !state.is_empty() {
        target.push_str(&format!("&state={}", url_encode(&state)));
    }

    Ok(redirect_to(&target))
}

/// `DELETE /oauth/authorize`：拒绝授权，带 `error=access_denied` 回跳。
pub async fn deny(request: Request) -> laravel::Result<Response> {
    let session = match request.session() {
        Ok(session) => session.clone(),
        Err(_) => return Ok(no_content()),
    };

    let redirect_uri: String = session.get("oauth_redirect_uri").unwrap_or_default();
    let state: String = session.get("oauth_state").unwrap_or_default();
    for key in AUTHORIZE_KEYS {
        session.forget(key);
    }
    if redirect_uri.is_empty() {
        return Ok(no_content());
    }

    let separator = if redirect_uri.contains('?') { '&' } else { '?' };
    let mut target = format!("{redirect_uri}{separator}error=access_denied");
    if !state.is_empty() {
        target.push_str(&format!("&state={}", url_encode(&state)));
    }

    Ok(redirect_to(&target))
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

fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }

    out
}

/// `POST /oauth/token`：按 `grant_type` 分发。
pub async fn token(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse().unwrap_or(Value::Null);
    let field = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };

    match field("grant_type").as_str() {
        "authorization_code" => token_from_code(&request, &body).await,
        "refresh_token" => token_from_refresh(&body).await,
        "client_credentials" => token_from_client_credentials(&request, &body).await,
        _ => Ok(Json(json!({ "error": "unsupported_grant_type" }))
            .into_response()
            .with_status(400)),
    }
}

fn bad_grant(error: &str) -> Response {
    Json(json!({ "error": error }))
        .into_response()
        .with_status(400)
}

/// `Authorization: Basic base64(client_id:client_secret)`。
fn basic_client(request: &Request) -> Option<(i64, String)> {
    let header = request.header(laravel::http::header::AUTHORIZATION)?;
    let value = header.trim();
    if !value.to_ascii_lowercase().starts_with("basic ") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value[6..].trim())
        .ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    let (id, secret) = decoded.split_once(':')?;
    let secret = query::percent_decode(secret);

    Some((id.trim().parse().ok()?, secret))
}

fn int_field(body: &Value, key: &str) -> i64 {
    body.get(key)
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .unwrap_or_default()
}

fn token_response(issued: oauth::Issued) -> Response {
    let mut payload = Map::new();
    payload.insert("token_type".into(), json!("Bearer"));
    payload.insert("expires_in".into(), json!(issued.expires_in));
    payload.insert("access_token".into(), json!(issued.access_token));
    if let Some(refresh) = issued.refresh_token {
        payload.insert("refresh_token".into(), json!(refresh));
    }

    Json(Value::Object(payload)).into_response()
}

/// 授权码换 token。
async fn token_from_code(request: &Request, body: &Value) -> laravel::Result<Response> {
    let mut client_id = int_field(body, "client_id");
    let mut client_secret = body
        .get("client_secret")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if let Some((id, secret)) = basic_client(request) {
        client_id = id;
        client_secret = secret;
    }

    let code_value = body
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let now = storage::now_datetime();

    let Some(code) = AuthCode::find(&code_value).await? else {
        return Ok(bad_grant("invalid_grant"));
    };
    if code.revoked || expired_at(code.expires_at, now) {
        return Ok(bad_grant("invalid_grant"));
    }

    let Some(client) = Client::find(client_id).await? else {
        return Ok(bad_grant("invalid_client"));
    };
    let secret_hash = client.secret.clone().unwrap_or_default();
    if !hash::verify_password(&secret_hash, &client_secret) {
        return Ok(bad_grant("invalid_client"));
    }
    if code.client_id != client_id {
        return Ok(bad_grant("invalid_grant"));
    }

    let redirect_uri = body
        .get("redirect_uri")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !redirect_uri.is_empty() && !redirect_allowed(&client.redirect, redirect_uri) {
        return Ok(bad_grant("invalid_grant"));
    }

    AuthCode::revoke(&code.id).await?;

    let scopes = code.scope_list();
    let issued = oauth::issue(Some(code.user_id), client_id, None, &scopes, true).await?;

    Ok(token_response(issued))
}

/// `refresh_token` 换新 token（旧的 access / refresh 一并作废）。
async fn token_from_refresh(body: &Value) -> laravel::Result<Response> {
    let raw = body
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let now = storage::now_datetime();

    let Some(refresh) = RefreshToken::find(&raw).await? else {
        return Ok(bad_grant("invalid_grant"));
    };
    if refresh.revoked || expired_at(refresh.expires_at, now) {
        return Ok(bad_grant("invalid_grant"));
    }

    let Some(token) = AccessToken::find(&refresh.access_token_id).await? else {
        return Ok(bad_grant("invalid_grant"));
    };

    RefreshToken::revoke(&refresh.id).await?;
    AccessToken::revoke(&token.id).await?;

    let scopes: Vec<String> = token
        .scopes
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let issued = oauth::issue(
        token.user_id,
        token.client_id,
        token.name.as_deref(),
        &scopes,
        true,
    )
    .await?;

    Ok(token_response(issued))
}

/// `client_credentials`：无用户、无 refresh token。
async fn token_from_client_credentials(
    request: &Request,
    body: &Value,
) -> laravel::Result<Response> {
    let mut client_id = int_field(body, "client_id");
    let mut client_secret = body
        .get("client_secret")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if let Some((id, secret)) = basic_client(request) {
        client_id = id;
        client_secret = secret;
    }

    let Some(client) = Client::find(client_id).await? else {
        return Ok(Json(json!({ "error": "invalid_client" }))
            .into_response()
            .with_status(401));
    };
    if client.revoked {
        return Ok(Json(json!({ "error": "invalid_client" }))
            .into_response()
            .with_status(401));
    }
    let secret_hash = client.secret.clone().unwrap_or_default();
    if !secret_hash.is_empty() && !hash::verify_password(&secret_hash, &client_secret) {
        return Ok(Json(json!({ "error": "invalid_client" }))
            .into_response()
            .with_status(401));
    }

    let scopes = match body.get("scope").and_then(Value::as_str) {
        Some(raw) if !raw.trim().is_empty() => split_scopes(raw),
        _ => vec!["User.Read".to_string()],
    };

    let issued = oauth::issue(None, client.id, None, &scopes, false).await?;

    Ok(token_response(issued))
}

/// `GET /oauth/tokens`：当前用户未过期的 token。
pub async fn tokens(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let rows = AccessToken::active_for_user(user.uid, storage::now_datetime()).await?;
    let mut data = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut entry = row.to_json();
        if let Some(client) = Client::find(row.client_id).await?
            && let Some(object) = entry.as_object_mut()
        {
            object.insert("client".into(), client.to_json());
        }
        data.push(entry);
    }

    Ok(Json(Value::Array(data)).into_response())
}

/// 撤销某个 token（必须属于当前用户），同时作废其 refresh token。
async fn revoke_for_user(request: &Request, id: &str) -> laravel::Result<Response> {
    let user = match current(request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let Some(token) = AccessToken::find_for_user(id, user.uid).await? else {
        return Ok(no_content());
    };
    AccessToken::revoke(&token.id).await?;
    RefreshToken::revoke_for_access(&token.id).await?;

    Ok(no_content())
}

/// `DELETE /oauth/tokens/{token_id}`。
pub async fn delete_token(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    revoke_for_user(&request, &id).await
}

/// `GET /oauth/personal-access-tokens`：只列出 personal access 客户端的 token。
pub async fn personal_tokens(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let rows = AccessToken::active_for_user(user.uid, storage::now_datetime()).await?;
    let mut data = Vec::new();
    for row in &rows {
        let Some(client) = Client::find(row.client_id).await? else {
            continue;
        };
        if client.revoked || !client.personal_access_client {
            continue;
        }

        let mut entry = row.to_json();
        if let Some(object) = entry.as_object_mut() {
            object.insert("client".into(), client.to_json());
        }
        data.push(entry);
    }

    Ok(Json(Value::Array(data)).into_response())
}

/// `POST /oauth/personal-access-tokens`：签发个人访问令牌。
pub async fn store_personal_token(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let locale_code = locale::resolve(&request, request.session().ok());

    let body: Value = request.parse()?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if name.is_empty() {
        return Ok(validation::one(
            "name",
            validation::required(&locale_code, "name"),
        ));
    }
    if name.chars().count() > 255 {
        return Ok(validation::one(
            "name",
            validation::max_string(&locale_code, "name", 255),
        ));
    }

    let scopes = match body.get("scopes") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|scope| !scope.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>(),
        Some(Value::String(raw)) => split_scopes(raw),
        _ => Vec::new(),
    };
    for scope in &scopes {
        if !known_scope(scope).await? {
            return Ok(validation::one(
                "scopes",
                validation::message(&locale_code, "in", "scopes", &[]),
            ));
        }
    }

    let Some(client) = Client::personal_access_client().await? else {
        return Ok(api::failure(
            "Personal access client not found for 'users' user provider. Please create one.",
            1,
        ));
    };

    let issued = oauth::issue(Some(user.uid), client.id, Some(&name), &scopes, false).await?;

    Ok(Json(json!({
        "accessTokenId": issued.token_id,
        "tokenType": "Bearer",
        "expiresIn": issued.expires_in,
        "accessToken": issued.access_token,
    }))
    .into_response())
}

/// `DELETE /oauth/personal-access-tokens/{token_id}`。
pub async fn delete_personal_token(
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    revoke_for_user(&request, &id).await
}

/// `POST /oauth/token/refresh`：Passport 的 `TransientTokenController@refresh`。
///
/// 返回空的 JSON 并下发 `laravel_token` cookie；Rust 端只认 session，
/// cookie 仅用于与 PHP 行为保持一致。
pub async fn refresh_transient(request: Request) -> laravel::Result<Response> {
    let user = match current(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let session = request.session()?;

    let minutes = 120i64;
    let expires = storage::now_datetime() + std::time::Duration::from_secs(minutes as u64 * 60);
    let mut claims = Map::new();
    claims.insert("sub".into(), json!(user.uid.to_string()));
    claims.insert("csrf".into(), json!(session.token()));
    claims.insert("exp".into(), json!(unix_seconds(expires)));

    let token = match oauth::sign_hs256(&claims) {
        Ok(token) => token,
        Err(_) => return Ok(Json(json!({})).into_response()),
    };

    let cookie = laravel::cookie::Cookie::new("laravel_token", token)
        .path("/")
        .http_only(true)
        .same_site(laravel::cookie::SameSite::Lax)
        .max_age(minutes.minutes());

    Ok(Json(json!({})).into_response().with_cookie(cookie))
}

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
