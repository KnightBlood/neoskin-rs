//! 站内信与收件箱：`/api/user/notifications`、`/api/user/inbox`、`/admin/notifications/*`。
//!
//! 数据来自 Laravel 的 `notifications` 表，正文由 `communications` 的
//! `editor` / `source` / `blocks` 渲染（PHP `Communications` + `CommunicationRenderer`）。
//! 可见性规则与 PHP 一致：关联的通信必须仍是 `published` 且投递令牌相同；
//! 已撤回的站内信在列表里不出现，直接访问详情返回 404。
//!
//! 与 PHP 的差异：原始 HTML 一律转义（`support::markdown`），不做「先放行再消毒」。

use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::models::notification::{Communication, Notification};
use crate::models::user::User;
use crate::support::{api, hash, i18n, locale, markdown, query, storage, validation};

/// 收件箱默认每页条数（PHP `paginate(20)`；前端契约按 10 请求）。
const DEFAULT_PER_PAGE: i64 = 10;
/// 站内信列表里 `title` 缺失时的兜底（PHP 硬编码"站内信"）。
const FALLBACK_TITLE: &str = "站内信";
/// `blocks` 编辑器里允许的语气。
const TONES: [&str; 6] = ["info", "success", "warning", "danger", "primary", "secondary"];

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

/// PHP `CommunicationRenderer::render()`：`source` 走 Markdown，`blocks` 走块模板。
fn render_blocks(blocks: &Value) -> String {
    let Some(blocks) = blocks.as_array() else {
        return String::new();
    };

    let mut out = String::new();
    for (index, block) in blocks.iter().enumerate() {
        let text = markdown::render(block.get("content").and_then(Value::as_str).unwrap_or(""));
        let title = escape_html(block.get("title").and_then(Value::as_str).unwrap_or(""));
        let tone = block
            .get("tone")
            .and_then(Value::as_str)
            .filter(|tone| TONES.contains(tone))
            .unwrap_or("info");

        match block.get("type").and_then(Value::as_str).unwrap_or("text") {
            "heading" => out.push_str(&format!("<h3>{title}</h3>")),
            "alert" => out.push_str(&format!(r#"<div class="alert alert-{tone}">{text}</div>"#)),
            "collapse" => {
                let expanded = block
                    .get("expanded")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let show = if expanded { " show" } else { "" };
                let aria = if expanded { "true" } else { "false" };
                out.push_str(&format!(
                    r##"<div class="card card-outline card-{tone}"><div class="card-header"><button type="button" class="btn btn-link text-left p-0" data-toggle="collapse" data-target="#block-{index}" aria-expanded="{aria}">{title}</button></div><div id="block-{index}" class="card-body collapse{show}">{text}</div></div>"##
                ));
            }
            "divider" => out.push_str("<hr>"),
            _ => out.push_str(&text),
        }
    }

    out
}

/// 一个站内信的 `data` 载荷。
#[derive(Default)]
struct Payload {
    title: String,
    content: String,
    format: String,
    communication_id: Option<i64>,
    delivery_token: Option<String>,
}

impl Payload {
    fn parse(data: &str) -> Self {
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            return Self::default();
        };
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };

        Self {
            title: text("title"),
            content: text("content"),
            format: text("format"),
            communication_id: value
                .get("communication_id")
                .and_then(Value::as_i64)
                .filter(|id| *id > 0),
            delivery_token: value
                .get("delivery_token")
                .and_then(Value::as_str)
                .filter(|token| !token.is_empty())
                .map(str::to_string),
        }
    }

    /// 正文：有通信记录时按通信渲染，否则退回载荷里的内容（历史站内信）。
    fn body(&self, communications: &[Communication]) -> String {
        let Some(id) = self.communication_id else {
            return markdown::render(&self.content);
        };
        let Some(message) = communications.iter().find(|row| row.id == id) else {
            return String::new();
        };

        if message.editor == "source" {
            return markdown::render(message.source.as_deref().unwrap_or(""));
        }

        let blocks = message
            .blocks
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or(Value::Null);

        render_blocks(&blocks)
    }

    /// 标题：通信标题优先（PHP `Communications::title()`）。
    fn heading(&self, communications: &[Communication]) -> String {
        if let Some(id) = self.communication_id
            && let Some(message) = communications.iter().find(|row| row.id == id)
        {
            return message.title.clone();
        }

        if self.title.is_empty() {
            FALLBACK_TITLE.to_string()
        } else {
            self.title.clone()
        }
    }

    /// 可见性：无通信关联直接可见，否则看通信状态与投递令牌。
    fn visible(&self, communications: &[Communication]) -> bool {
        let Some(id) = self.communication_id else {
            return true;
        };
        let Some(message) = communications.iter().find(|row| row.id == id) else {
            return false;
        };

        message.visible_to(self.delivery_token.as_deref())
    }
}

/// 一条可见的站内信（已解析载荷并渲染正文）。
struct Entry {
    id: String,
    title: String,
    content: String,
    format: String,
    read_at: Option<String>,
    created_at: Option<String>,
    communication_id: Option<i64>,
    unread: bool,
}

/// 取某用户的可见站内信（新的在前）。
async fn visible_entries(uid: i64) -> laravel::Result<Vec<Entry>> {
    let rows = Notification::all_for(uid).await?;

    // 一次性把涉及的通信读出来，避免逐条回查。
    let mut ids: Vec<i64> = rows
        .iter()
        .filter_map(|row| Payload::parse(&row.data).communication_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let communications = Communication::find_many(&ids).await?;

    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let payload = Payload::parse(&row.data);
        if !payload.visible(&communications) {
            continue;
        }
        entries.push(Entry {
            title: payload.heading(&communications),
            content: payload.body(&communications),
            format: if payload.format.is_empty() {
                "html".to_string()
            } else {
                payload.format.clone()
            },
            communication_id: payload.communication_id,
            read_at: row.read_at.map(storage::datetime_string),
            created_at: row.created_at.map(storage::datetime_string),
            unread: row.read_at.is_none(),
            id: row.id,
        });
    }

    Ok(entries)
}

/// 富文本 → 纯文本预览（契约要求最多 120 字）。
fn preview_text(content: &str, limit: usize) -> String {
    let mut plain = String::with_capacity(content.len());
    let mut inside_tag = false;
    for character in content.chars() {
        match character {
            '<' => inside_tag = true,
            '>' => {
                inside_tag = false;
                plain.push(' ');
            }
            other if !inside_tag => plain.push(other),
            _ => {}
        }
    }

    let plain = plain
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if limit > 0 && collapsed.chars().count() > limit {
        return collapsed.chars().take(limit).collect();
    }

    collapsed
}

/// `GET /api/user/inbox`：分页收件箱，附带未读数。
pub async fn inbox(request: Request) -> laravel::Result<Response> {
    let user = match api::require_user(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let page = query::page(&request, 1);
    let per_page = query::positive(query::param(&request, "per_page"), DEFAULT_PER_PAGE).min(100);
    let entries = visible_entries(user.uid).await?;
    let unread = entries.iter().filter(|entry| entry.unread).count() as i64;
    let total = entries.len() as i64;

    let data: Vec<Value> = entries
        .into_iter()
        .skip(((page - 1) * per_page) as usize)
        .take(per_page as usize)
        .map(|entry| {
            json!({
                "id": entry.id,
                "title": entry.title,
                "preview": preview_text(&entry.content, 120),
                "format": entry.format,
                "read_at": entry.read_at,
                "created_at": entry.created_at.unwrap_or_default(),
                "communication_id": entry.communication_id,
            })
        })
        .collect();

    let mut payload = api::paginate(&request, data, total, page, per_page);
    if let Some(object) = payload.as_object_mut() {
        object.insert("unread".into(), json!(unread));
    }

    Ok(Json(payload).into_response())
}

/// `GET /api/user/inbox/{id}`：详情并标记已读。
pub async fn message(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let user = match api::require_user(&request).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };

    let Some(row) = Notification::find_for(user.uid, &id).await? else {
        return Ok(not_found());
    };
    let payload = Payload::parse(&row.data);
    let communications = match payload.communication_id {
        Some(comm_id) => Communication::find_many(&[comm_id]).await?,
        None => Vec::new(),
    };
    if !payload.visible(&communications) {
        return Ok(not_found());
    }

    if row.read_at.is_none() {
        Notification::mark_read(user.uid, &id, storage::now_datetime()).await?;
    }

    Ok(Json(json!({
        "code": 0,
        "message": "",
        "data": {
            "id": row.id,
            "title": payload.heading(&communications),
            "content": payload.body(&communications),
            "format": if payload.format.is_empty() { "html".to_string() } else { payload.format.clone() },
            "read_at": row.read_at.map(storage::datetime_string).or_else(|| Some(storage::datetime_string(storage::now_datetime()))),
            "created_at": row.created_at.map(storage::datetime_string).unwrap_or_default(),
            "communication_id": payload.communication_id,
        },
    }))
    .into_response())
}

fn not_found() -> Response {
    Json(json!({ "message": "Not Found" }))
        .into_response()
        .with_status(404)
}

/// `GET /api/user/notifications`：未读列表（PHP `NotificationsController@all`）。
///
/// 只返回 `{id, title}`，前端用它轮询未读角标。
pub async fn all(request: Request) -> laravel::Result<Response> {
    let scopes = ["Notification.Read", "Notification.ReadWrite"];
    let actor = match crate::support::oauth::authorize(&request, &scopes).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let entries = visible_entries(actor.uid()).await?;
    let data: Vec<Value> = entries
        .into_iter()
        .filter(|entry| entry.unread)
        .map(|entry| json!({ "id": entry.id, "title": entry.title }))
        .collect();

    Ok(Json(Value::Array(data)).into_response())
}

/// `POST /api/user/notifications/{id}`：标记已读并返回详情。
///
/// PHP 只在「未读且可见」时命中，否则 404（已读的不再返回正文）。
pub async fn read(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let scopes = ["Notification.Read", "Notification.ReadWrite"];
    let actor = match crate::support::oauth::authorize(&request, &scopes).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };

    let Some(row) = Notification::find_for(actor.uid(), &id).await? else {
        return Ok(not_found());
    };
    if row.read_at.is_some() {
        return Ok(not_found());
    }
    let payload = Payload::parse(&row.data);
    let communications = match payload.communication_id {
        Some(comm_id) => Communication::find_many(&[comm_id]).await?,
        None => Vec::new(),
    };
    if !payload.visible(&communications) {
        return Ok(not_found());
    }

    let now = storage::now_datetime();
    Notification::mark_read(actor.uid(), &id, now).await?;

    Ok(Json(json!({
        "title": payload.heading(&communications),
        "content": payload.body(&communications),
        "time": storage::datetime_string(row.created_at.unwrap_or(now)),
    }))
    .into_response())
}

/// `/api/admin/notifications`：`scope:Notification.ReadWrite` + 管理员身份。
///
/// Bearer 场景没有 session，`auth::current_user()` 取不到人，所以这里
/// 先由 token 解析出管理员，再交给同一个发送流程。
pub async fn send_api(request: Request) -> laravel::Result<Response> {
    let actor = match crate::support::oauth::authorize(&request, &["Notification.ReadWrite"]).await? {
        Ok(actor) => actor,
        Err(response) => return Ok(response),
    };
    let Some(admin) = actor.user().await? else {
        return Ok(api::unauthenticated());
    };
    if !admin.is_admin() {
        return Ok(forbidden());
    }

    dispatch_send(request, admin).await
}

/// 管理员发送站内信的前置：登录 + `permission == admin`。
async fn require_admin(request: &Request) -> laravel::Result<Result<User, Response>> {
    let Some(user) = crate::support::auth::current_user(request).await? else {
        return Ok(Err(api::unauthenticated()));
    };

    Ok(if user.is_admin() {
        Ok(user)
    } else {
        Err(forbidden())
    })
}

fn forbidden() -> Response {
    Json(json!({ "message": "Forbidden" }))
        .into_response()
        .with_status(403)
}

/// 按受众挑出接收者 uid（PHP `send()` 里的 `User::all()` 等分支）。
async fn audience_uids(receiver: &str, uid: i64, email: &str) -> laravel::Result<Vec<i64>> {
    let rows: Vec<(i64,)> = match receiver {
        "normal" => {
            db::query!("SELECT uid FROM users WHERE permission = 0")
                .select_as()
                .await?
        }
        "uid" => {
            db::query!("SELECT uid FROM users WHERE uid = {uid}")
                .select_as()
                .await?
        }
        "email" => {
            db::query!("SELECT uid FROM users WHERE email = {email}")
                .select_as()
                .await?
        }
        _ => db::query!("SELECT uid FROM users").select_as().await?,
    };

    Ok(rows.into_iter().map(|row| row.0).collect())
}

/// `POST /admin/notifications/send`、`/api/admin/notifications`：发送站内信。
///
/// 先把内容落成一条 `communications`（kind = message，status = published），
/// 再给每个接收者写一条通知——之后撤回通信即可让这批站内信同时失效。
pub async fn send(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(admin) => dispatch_send(request, admin).await,
        Err(response) => Ok(response),
    }
}

/// 发送主体：校验字段、落 `communications`、再给每个接收者写通知。
async fn dispatch_send(request: Request, admin: User) -> laravel::Result<Response> {
    let locale_code = locale::resolve(&request, request.session().ok());

    let body: Value = request.parse()?;
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let receiver = text("receiver");
    let title = text("title");
    let content = text("content");
    let email = text("email");
    let uid = body
        .get("uid")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .unwrap_or_default();

    let mut errors = Map::new();
    if !matches!(receiver.as_str(), "all" | "normal" | "uid" | "email") {
        errors.insert(
            "receiver".into(),
            json!([if receiver.is_empty() {
                validation::required(&locale_code, "receiver")
            } else {
                validation::message(&locale_code, "in", "receiver", &[])
            }]),
        );
    }
    if receiver == "uid" && uid <= 0 {
        errors.insert("uid".into(), json!([validation::required(&locale_code, "uid")]));
    } else if receiver == "uid" && User::find_by_id(uid).await?.is_none() {
        errors.insert(
            "uid".into(),
            json!([validation::message(&locale_code, "exists", "uid", &[])]),
        );
    }
    if receiver == "email" {
        if email.is_empty() {
            errors.insert(
                "email".into(),
                json!([validation::required(&locale_code, "email")]),
            );
        } else if User::find_by_email(&email).await?.is_none() {
            errors.insert(
                "email".into(),
                json!([validation::message(&locale_code, "exists", "email", &[])]),
            );
        }
    }
    if title.is_empty() {
        errors.insert(
            "title".into(),
            json!([validation::required(&locale_code, "title")]),
        );
    } else if title.chars().count() > 20 {
        errors.insert(
            "title".into(),
            json!([validation::max_string(&locale_code, "title", 20)]),
        );
    }
    if !errors.is_empty() {
        return Ok(validation::failed(errors));
    }

    let now = storage::now_datetime();
    let audience = json!({
        "receiver": receiver,
        "uid": (receiver == "uid").then_some(uid),
        "email": (receiver == "email").then_some(email.clone()),
    })
    .to_string();
    let delivery_token = hash::random_hex(16);
    let author = admin.uid;
    let rendered = markdown::render(&content);

    db::query!(
        "INSERT INTO communications \
         (author_id, delivery_token, title, kind, status, editor, source, audience, published_at, \
          created_at, updated_at) \
         VALUES ({author}, {delivery_token}, {title}, 'message', 'published', 'source', {content}, \
                 {audience}, {now}, {now}, {now})"
    )
    .insert()
    .await?;

    // MySQL 不支持 `RETURNING`，用「作者 + 投递令牌」回查自增 ID。
    let communication_id = db::query!(
        "SELECT id FROM communications WHERE author_id = {author} AND delivery_token = {delivery_token} \
         ORDER BY id DESC LIMIT 1"
    )
    .scalar::<i64>()
    .await?
    .ok_or_else(|| laravel::Error::msg("communications 插入后查不到自增 ID"))?;

    let payload = json!({
        "title": title,
        "content": rendered,
        "format": "html",
        "communication_id": communication_id,
        "delivery_token": delivery_token,
    })
    .to_string();

    for notifiable in audience_uids(&receiver, uid, &email).await? {
        let id = hash::random_uuid();
        Notification::insert(notifiable, &id, &payload, now).await?;
    }

    // PHP 把结果 flash 进 session 再 302 回后台首页。
    let message = i18n::translate(&locale_code, "admin.notifications.send.success", None);
    Ok(Redirect::to("/admin").with("sentResult", message).into_response())
}
