//! 管理端公告与站内信：`/admin/communications*` 与 `/api/admin/communications*`。
//!
//! 业务语义来自 PHP `CommunicationsController` + `Services\Communications`：
//!
//! - `announcement` 只写公告（同语言下原地更新最新一条）；
//! - `message` 只发站内信；`both` 两者都写，公告记录用 `audience.communication_id`
//!   反向指回站内信，撤回时一并撤回；
//! - 首次发布（或从草稿转发布）才生成新的 `delivery_token` 并投递；
//!   已投递过的内容再编辑走 `synchronize`，只改已发出的通知载荷、不重发；
//! - 已发布内容的受众不允许改动（改的是「发给谁」，重投会重复打扰）。
//!
//! 与 PHP 的差异：PHP 的 `store`/`update`/`withdraw` 是表单跳转，这里统一返回
//! 包裹式 JSON（`{code, message, data}`），因为共享前端用 XHR 提交。

use laravel::db;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::models::communication::{
    ANNOUNCEMENT, BOTH, Communication, DRAFT, Draft, MESSAGE, PUBLISHED, audience_text,
    audience_value,
};
use crate::models::user::User;
use crate::support::api::require_admin;
use crate::support::{api, communication, hash, locale, query, storage, validation};

/// 列表每页条数（PHP `paginate(15)`）。
const PER_PAGE: i64 = 15;
/// 正文源文本上限（PHP `max:100000`）。
const MAX_SOURCE: usize = 100_000;
/// 单块内容 / 标题上限。
const MAX_BLOCK_CONTENT: usize = 10_000;
const MAX_BLOCK_TITLE: usize = 200;

fn not_found() -> Response {
    Json(json!({ "message": "Not Found" }))
        .into_response()
        .with_status(404)
}

fn text_of(body: &Value, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn int_of(body: &Value, key: &str) -> Option<i64> {
    match body.get(key) {
        Some(Value::Number(number)) => number.as_i64(),
        Some(Value::String(text)) => text.trim().parse::<i64>().ok(),
        Some(Value::Bool(flag)) => Some(i64::from(*flag)),
        _ => None,
    }
}

/// 管理端列表：`{id,title,kind,status,read_count,delivery_count,updated_at}`。
pub async fn list_api(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let page = query::page(&request, 1);
    let total = Communication::count_messages().await?;
    let rows = Communication::page_messages(PER_PAGE, (page - 1) * PER_PAGE).await?;
    let counts = delivery_counts().await;

    let data: Vec<Value> = rows
        .iter()
        .map(|row| {
            let (delivered, read) = counts.get(&row.id).copied().unwrap_or((0, 0));
            json!({
                "id": row.id,
                "title": row.title,
                "kind": row.kind,
                "status": row.status,
                "read_count": read,
                "delivery_count": delivered,
                "updated_at": row.updated_at.map(storage::datetime_string),
            })
        })
        .collect();

    Ok(Json(api::paginate(&request, data, total, page, PER_PAGE)).into_response())
}

/// 一次性统计所有通知的投递/已读条数，键是 `communication_id`。
async fn delivery_counts() -> std::collections::HashMap<i64, (i64, i64)> {
    let mut counts: std::collections::HashMap<i64, (i64, i64)> = std::collections::HashMap::new();
    let rows = db::query!("SELECT data, read_at FROM notifications")
        .select_as::<(String, Option<laravel::time::civil::DateTime>)>()
        .await
        .unwrap_or_default();

    for (data, read_at) in rows {
        let Ok(value) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let Some(id) = value.get("communication_id").and_then(Value::as_i64) else {
            continue;
        };
        let entry = counts.entry(id).or_insert((0, 0));
        entry.0 += 1;
        if read_at.is_some() {
            entry.1 += 1;
        }
    }

    counts
}

/// `GET /api/admin/communications/{communication}`：编辑器初始数据。
pub async fn editor_api(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let Some(id) = id.parse::<i64>().ok().filter(|id| *id > 0) else {
        return Ok(not_found());
    };
    let Some(row) = Communication::find(id).await? else {
        return Ok(not_found());
    };

    let blocks: Value = row
        .blocks
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(Value::is_array)
        .unwrap_or_else(|| json!([]));
    let receiver = audience_text(row.audience.as_deref(), "receiver", "all");
    let email = audience_text(row.audience.as_deref(), "email", "");

    Ok(Json(json!({
        "id": row.id,
        "title": row.title,
        "kind": row.kind,
        "status": row.status,
        "locale": row.locale,
        "editor": if row.editor.is_empty() { "blocks".to_string() } else { row.editor },
        "source": row.source.unwrap_or_default(),
        "blocks": blocks,
        "audience": {
            "receiver": receiver,
            "uid": audience_value(row.audience.as_deref(), "uid"),
            "email": (!email.is_empty()).then_some(email),
        },
    }))
    .into_response())
}

/// 校验 `blocks` 数组（PHP `blocks|max:80` + 每块的规则）。
fn validate_blocks(
    value: &Value,
    locale_code: &str,
    errors: &mut Map<String, Value>,
) -> Option<String> {
    let items = value.as_array()?;
    if items.len() > communication::MAX_BLOCKS {
        errors.insert(
            "blocks".into(),
            json!([validation::message(
                locale_code,
                "max.array",
                "blocks",
                &[("max", "80")]
            )]),
        );

        return None;
    }

    for (index, block) in items.iter().enumerate() {
        let Some(object) = block.as_object() else {
            errors.insert(
                format!("blocks.{index}"),
                json!([validation::message(locale_code, "array", "blocks", &[])]),
            );

            return None;
        };
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(kind, "text" | "heading" | "alert" | "collapse" | "divider") {
            errors.insert(
                format!("blocks.{index}.type"),
                json!([validation::message(locale_code, "in", "type", &[])]),
            );

            return None;
        }
        if object
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|text| text.chars().count() > MAX_BLOCK_CONTENT)
        {
            errors.insert(
                format!("blocks.{index}.content"),
                json!([validation::message(
                    locale_code,
                    "max.string",
                    "content",
                    &[("max", "10000")]
                )]),
            );

            return None;
        }
        if object
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(|text| text.chars().count() > MAX_BLOCK_TITLE)
        {
            errors.insert(
                format!("blocks.{index}.title"),
                json!([validation::message(
                    locale_code,
                    "max.string",
                    "title",
                    &[("max", "200")]
                )]),
            );

            return None;
        }
        if let Some(tone) = object.get("tone").and_then(Value::as_str)
            && !communication::TONES.contains(&tone)
        {
            errors.insert(
                format!("blocks.{index}.tone"),
                json!([validation::message(locale_code, "in", "tone", &[])]),
            );

            return None;
        }
    }

    serde_json::to_string(items).ok()
}

/// 校验后的提交内容（PHP `validateContent()` 的返回值）。
struct Form {
    title: String,
    kind: String,
    editor: String,
    source: Option<String>,
    blocks: Option<String>,
    locale: String,
    receiver: String,
    uid: Option<i64>,
    email: Option<String>,
    publish: bool,
}

async fn parse_form(
    request: &Request,
    locale_code: &str,
) -> laravel::Result<Result<Form, Response>> {
    let body: Value = request.parse()?;
    let mut errors = Map::new();

    // `blocks_json` 优先（前端把整块列表序列化成一个字段发过来）。
    let blocks = if body.get("blocks_json").is_some() {
        let text = text_of(&body, "blocks_json");
        match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_array() => validate_blocks(&value, locale_code, &mut errors),
            _ => {
                errors.insert(
                    "blocks_json".into(),
                    json!([validation::message(locale_code, "json", "blocks_json", &[])]),
                );
                None
            }
        }
    } else {
        body.get("blocks")
            .filter(|value| value.is_array())
            .and_then(|value| validate_blocks(value, locale_code, &mut errors))
    };

    let title = text_of(&body, "title").trim().to_string();
    if title.is_empty() {
        errors.insert(
            "title".into(),
            json!([validation::required(locale_code, "title")]),
        );
    } else if title.chars().count() > 100 {
        errors.insert(
            "title".into(),
            json!([validation::max_string(locale_code, "title", 100)]),
        );
    }

    let kind = text_of(&body, "kind");
    if !matches!(kind.as_str(), ANNOUNCEMENT | MESSAGE | BOTH) {
        errors.insert(
            "kind".into(),
            json!([validation::message(locale_code, "in", "kind", &[])]),
        );
    }

    let editor = text_of(&body, "editor");
    if !matches!(editor.as_str(), "source" | "blocks") {
        errors.insert(
            "editor".into(),
            json!([validation::message(locale_code, "in", "editor", &[])]),
        );
    }

    let source = text_of(&body, "source");
    if source.chars().count() > MAX_SOURCE {
        errors.insert(
            "source".into(),
            json!([validation::message(
                locale_code,
                "max.string",
                "source",
                &[("max", "100000")]
            )]),
        );
    }

    let receiver = {
        let value = text_of(&body, "receiver");
        if value.is_empty() {
            "all".to_string()
        } else {
            value
        }
    };
    if !matches!(receiver.as_str(), "all" | "normal" | "uid" | "email") {
        errors.insert(
            "receiver".into(),
            json!([validation::message(locale_code, "in", "receiver", &[])]),
        );
    }

    let uid = int_of(&body, "uid").filter(|uid| *uid > 0);
    if receiver == "uid" {
        match uid {
            None => {
                errors.insert(
                    "uid".into(),
                    json!([validation::required(locale_code, "uid")]),
                );
            }
            Some(uid) if User::find_by_id(uid).await?.is_none() => {
                errors.insert(
                    "uid".into(),
                    json!([validation::message(locale_code, "exists", "uid", &[])]),
                );
            }
            Some(_) => {}
        }
    }

    let email = {
        let value = text_of(&body, "email").trim().to_string();
        (!value.is_empty()).then_some(value)
    };
    if receiver == "email" {
        match &email {
            None => {
                errors.insert(
                    "email".into(),
                    json!([validation::required(locale_code, "email")]),
                );
            }
            Some(email) if User::find_by_email(email).await?.is_none() => {
                errors.insert(
                    "email".into(),
                    json!([validation::message(locale_code, "exists", "email", &[])]),
                );
            }
            Some(_) => {}
        }
    }

    let operation = text_of(&body, "operation");
    if !matches!(operation.as_str(), "draft" | "publish") {
        errors.insert(
            "operation".into(),
            json!([validation::message(locale_code, "in", "operation", &[])]),
        );
    }

    if !errors.is_empty() {
        return Ok(Err(validation::failed(errors)));
    }

    Ok(Ok(Form {
        title,
        kind,
        editor,
        source: (!source.is_empty()).then_some(source),
        blocks,
        locale: text_of(&body, "locale").trim().to_string(),
        receiver,
        uid,
        email,
        publish: operation == "publish",
    }))
}

impl Form {
    fn status(&self) -> &'static str {
        if self.publish { PUBLISHED } else { DRAFT }
    }

    fn audience_json(&self) -> String {
        let mut audience = Map::new();
        audience.insert("receiver".into(), json!(self.receiver));
        if let Some(uid) = self.uid {
            audience.insert("uid".into(), json!(uid));
        }
        if let Some(email) = &self.email {
            audience.insert("email".into(), json!(email));
        }

        Value::Object(audience).to_string()
    }

    /// 站内信/`both` 的草稿（`audience` 由调用方决定是否覆盖）。
    fn draft(&self, author: i64, audience: Option<String>) -> Draft {
        Draft {
            title: self.title.clone(),
            kind: self.kind.clone(),
            status: self.status().to_string(),
            locale: self.locale.clone(),
            editor: self.editor.clone(),
            source: self.source.clone(),
            blocks: self.blocks.clone(),
            audience: Some(audience.unwrap_or_else(|| self.audience_json())),
            author_id: Some(author),
            delivery_token: None,
            published_at: self.publish.then(storage::now_datetime),
        }
    }
}

/// 写入后回查失败时的兜底（三种方言的 `timestamp` 都可能读成 `None`）。
fn row_of(id: i64, draft: &Draft) -> Communication {
    Communication {
        id,
        title: draft.title.clone(),
        kind: draft.kind.clone(),
        status: draft.status.clone(),
        locale: draft.locale.clone(),
        editor: draft.editor.clone(),
        source: draft.source.clone(),
        blocks: draft.blocks.clone(),
        audience: draft.audience.clone(),
        author_id: draft.author_id,
        delivery_token: draft.delivery_token.clone(),
        published_at: draft.published_at,
        created_at: None,
        updated_at: None,
    }
}

/// 通知载荷（PHP `Communications::payload()`）。
fn payload(row: &Communication) -> String {
    let content = communication::render(&row.editor, row.source.as_deref(), row.blocks.as_deref());

    json!({
        "title": row.title,
        "content": content,
        "format": "html",
        "communication_id": row.id,
        "delivery_token": row.delivery_token,
    })
    .to_string()
}

/// 投递：把站内信写给受众范围内的每个用户（PHP `Communications::deliver()`）。
async fn deliver(row: &Communication) -> laravel::Result<()> {
    if row.status != PUBLISHED || !matches!(row.kind.as_str(), MESSAGE | BOTH) {
        return Ok(());
    }

    let receiver = audience_text(row.audience.as_deref(), "receiver", "all");
    let uid = audience_value(row.audience.as_deref(), "uid");
    let email = audience_text(row.audience.as_deref(), "email", "");

    // PHP：`all` 只要 permission >= NORMAL（被ban的账号收不到）。
    let ids: Vec<i64> = match receiver.as_str() {
        "normal" => {
            db::query!("SELECT uid FROM users WHERE permission = 0 ORDER BY uid")
                .select_as::<i64>()
                .await?
        }
        "uid" => {
            let uid = uid.unwrap_or_default();
            db::query!("SELECT uid FROM users WHERE uid = {uid} ORDER BY uid")
                .select_as::<i64>()
                .await?
        }
        "email" => {
            db::query!("SELECT uid FROM users WHERE email = {email} ORDER BY uid")
                .select_as::<i64>()
                .await?
        }
        _ => {
            db::query!("SELECT uid FROM users WHERE permission >= 0 ORDER BY uid")
                .select_as::<i64>()
                .await?
        }
    };

    let data = payload(row);
    let now = storage::now_datetime();
    for uid in ids {
        let id = hash::random_uuid();
        crate::models::notification::Notification::insert(uid, &id, &data, now).await?;
    }

    Ok(())
}

/// 保存公告（PHP `Communications::saveAnnouncement()`）。
async fn save_announcement(
    form: &Form,
    author: i64,
    origin: Option<i64>,
) -> laravel::Result<Communication> {
    let existing = Communication::latest_announcement(&form.locale).await?;
    let audience = origin.map(|id| json!({ "communication_id": id }).to_string());
    let mut draft = form.draft(author, audience);
    // 公告的 `kind` 恒为 `announcement`，`audience` 只在关联 `both` 时才有值。
    draft.kind = ANNOUNCEMENT.to_string();
    draft.delivery_token = None;

    match existing.filter(|row| row.kind == ANNOUNCEMENT) {
        Some(row) => {
            Communication::update(row.id, &draft).await?;
            Ok(Communication::find(row.id).await?.unwrap_or(row))
        }
        None => {
            let id = Communication::insert(&draft).await?;

            Ok(match Communication::find(id).await? {
                Some(row) => row,
                None => row_of(id, &draft),
            })
        }
    }
}

/// PHP `Communications::save()`。
async fn save(
    form: &Form,
    existing: Option<&Communication>,
    author: i64,
) -> laravel::Result<Communication> {
    if form.kind == ANNOUNCEMENT {
        return save_announcement(form, author, None).await;
    }

    let was_published = existing.is_some_and(|row| row.status == PUBLISHED);
    let was_inbox =
        was_published && existing.is_some_and(|row| matches!(row.kind.as_str(), MESSAGE | BOTH));
    // 已发布内容的受众保持不变。
    let audience = existing
        .filter(|row| row.status == PUBLISHED)
        .and_then(|row| row.audience.clone());

    let mut draft = form.draft(author, audience);
    // 首次进入「已发布 + 站内信」，或从非站内信切换到站内信时新建投递批次。
    let start_delivery = form.publish && matches!(form.kind.as_str(), MESSAGE | BOTH) && !was_inbox;
    if start_delivery {
        draft.delivery_token = Some(hash::random_hex(16));
    } else if let Some(row) = existing {
        draft.delivery_token = row.delivery_token.clone();
        if row.status == PUBLISHED && draft.published_at.is_none() {
            draft.published_at = row.published_at;
        }
    }

    let id = match existing {
        Some(row) => {
            Communication::update(row.id, &draft).await?;
            row.id
        }
        None => Communication::insert(&draft).await?,
    };

    let saved = match Communication::find(id).await? {
        Some(row) => row,
        None => row_of(id, &draft),
    };

    if saved.status == PUBLISHED && matches!(saved.kind.as_str(), MESSAGE | BOTH) {
        if start_delivery {
            deliver(&saved).await?;
        } else if let Some(token) = saved.delivery_token.clone() {
            // 已经投递过：只同步已发出通知的正文，不重发。
            Communication::synchronize(saved.id, &token, &payload(&saved)).await?;
        }
    }

    if saved.kind == BOTH && saved.status == PUBLISHED {
        save_announcement(form, author, Some(saved.id)).await?;
    }

    Ok(saved)
}

fn saved_json(row: &Communication, message: &str) -> Response {
    api::success(message, Some(json!({ "id": row.id, "status": row.status })))
}

/// `POST /admin/communications`。
pub async fn store(request: Request) -> laravel::Result<Response> {
    let admin = match require_admin(&request).await? {
        Ok(admin) => admin,
        Err(response) => return Ok(response),
    };
    let locale_code = locale::resolve(&request, request.session().ok());
    let form = match parse_form(&request, &locale_code).await? {
        Ok(form) => form,
        Err(response) => return Ok(response),
    };

    let row = save(&form, None, admin.uid).await?;
    let message = if row.status == PUBLISHED {
        "内容已发布。"
    } else {
        "草稿已保存。"
    };

    Ok(saved_json(&row, message))
}

/// `PUT /admin/communications/{communication}`。
pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let admin = match require_admin(&request).await? {
        Ok(admin) => admin,
        Err(response) => return Ok(response),
    };
    let Some(id) = id.parse::<i64>().ok().filter(|id| *id > 0) else {
        return Ok(not_found());
    };
    let Some(existing) = Communication::find(id).await? else {
        return Ok(not_found());
    };

    let locale_code = locale::resolve(&request, request.session().ok());
    let form = match parse_form(&request, &locale_code).await? {
        Ok(form) => form,
        Err(response) => return Ok(response),
    };

    let row = save(&form, Some(&existing), admin.uid).await?;

    Ok(saved_json(&row, "内容已更新。"))
}

/// `POST /admin/communications/{communication}/withdraw`。
pub async fn withdraw(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }
    let Some(id) = id.parse::<i64>().ok().filter(|id| *id > 0) else {
        return Ok(not_found());
    };
    let Some(row) = Communication::find(id).await? else {
        return Ok(not_found());
    };

    Communication::withdraw(row.id).await?;
    // `both` 的公告是一起发出去的，撤回时一并下掉。
    if row.kind == BOTH {
        for announcement in Communication::announcements_of(row.id).await? {
            Communication::withdraw(announcement.id).await?;
        }
    }

    Ok(api::success("内容已撤回。", None))
}

/// `POST /admin/communications/preview`：按编辑器当前内容渲染 HTML。
pub async fn preview(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let body: Value = request.parse()?;
    let editor = text_of(&body, "editor");
    let editor = if editor == "blocks" {
        "blocks"
    } else {
        "source"
    };
    let source = text_of(&body, "source");
    let blocks = if editor == "blocks" {
        // 前端可能发 `blocks_json`（字符串）或 `blocks`（数组）。
        body.get("blocks_json")
            .map(|_| text_of(&body, "blocks_json"))
            .or_else(|| body.get("blocks").map(Value::to_string))
    } else {
        None
    };

    let html = communication::render(editor, Some(&source), blocks.as_deref());

    Ok(Json(json!({ "html": html }))
        .into_response()
        .with_header("cache-control", "no-store"))
}

/// `POST /admin/communications/import`：Markdown 源 → 块列表。
pub async fn import(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let body: Value = request.parse()?;
    let source = text_of(&body, "source");
    if source.chars().count() > MAX_SOURCE {
        return Ok(validation::one(
            "source",
            validation::message(
                &locale::resolve(&request, request.session().ok()),
                "max.string",
                "source",
                &[("max", "100000")],
            ),
        ));
    }

    Ok(Json(json!({ "blocks": communication::import_blocks(&source) })).into_response())
}

/// `/admin/communications` 的页面壳（列表与编辑器都在 SPA 里）。
pub async fn page(request: Request) -> laravel::Result<Response> {
    crate::http::handlers::admin::page_shell(request).await
}
