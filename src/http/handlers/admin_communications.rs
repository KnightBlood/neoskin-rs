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
use laravel::validation::{
    Field, InputValue, Rule, RuleError, Rules, ValidatesRequest, ValidationRule,
};
use serde_json::{Map, Value, json};

use crate::models::communication::{
    ANNOUNCEMENT, BOTH, Communication, DRAFT, Draft, MESSAGE, PUBLISHED, audience_text,
    audience_value,
};
use crate::models::user::User;
use crate::support::api::require_admin;
use crate::support::{api, communication, hash, query, storage, validation};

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

/// `delivery_counts` 只需要 `notifications` 的两列。
#[derive(Debug, db::FromRow)]
struct DeliveryRow {
    data: String,
    read_at: Option<laravel::time::civil::DateTime>,
}

/// 一次性统计所有通知的投递/已读条数，键是 `communication_id`。
async fn delivery_counts() -> std::collections::HashMap<i64, (i64, i64)> {
    let mut counts: std::collections::HashMap<i64, (i64, i64)> = std::collections::HashMap::new();
    let rows: Vec<DeliveryRow> = db::table("notifications")
        .select(["data", "read_at"])
        .get()
        .await
        .unwrap_or_default();

    for row in rows {
        let data = row.data;
        let read_at = row.read_at;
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

/// 校验块列表（PHP `blocks.*` 一族规则），返回第一条错误消息。
fn check_blocks(value: &Value, locale_code: &str) -> Option<String> {
    let items = value.as_array()?;
    if items.len() > communication::MAX_BLOCKS {
        return Some(validation::message(
            locale_code,
            "max.array",
            "blocks",
            &[("max", "80")],
        ));
    }

    for block in items {
        let Some(object) = block.as_object() else {
            return Some(validation::message(locale_code, "array", "blocks", &[]));
        };
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind.is_empty() {
            return Some(validation::message(locale_code, "required", "type", &[]));
        }
        if !matches!(kind, "text" | "heading" | "alert" | "collapse" | "divider") {
            return Some(validation::message(locale_code, "in", "type", &[]));
        }
        if object
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|text| text.chars().count() > MAX_BLOCK_CONTENT)
        {
            return Some(validation::message(
                locale_code,
                "max.string",
                "content",
                &[("max", "10000")],
            ));
        }
        if object
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(|text| text.chars().count() > MAX_BLOCK_TITLE)
        {
            return Some(validation::message(
                locale_code,
                "max.string",
                "title",
                &[("max", "200")],
            ));
        }
        if let Some(tone) = object.get("tone").and_then(Value::as_str)
            && !communication::TONES.contains(&tone)
        {
            return Some(validation::message(locale_code, "in", "tone", &[]));
        }
    }

    None
}

/// 发布请求体（PHP `validateContent()` 的输入）。
#[laravel::input]
pub struct CommunicationInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub editor: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub blocks_json: Option<String>,
    #[serde(default)]
    pub blocks: Option<Value>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub receiver: Option<String>,
    #[serde(default)]
    pub uid: Option<Value>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub operation: Option<String>,
}

/// 把框架原始输入值转成 JSON（框架未公开 `InputValue` 的序列化实现）。
fn json_of(value: &InputValue) -> Value {
    if let Some(flag) = value.as_bool() {
        return Value::Bool(flag);
    }
    if let Some(number) = value.as_number() {
        return match number.as_i64() {
            Some(number) => json!(number),
            None => json!(number.as_f64().unwrap_or_default()),
        };
    }
    if let Some(text) = value.as_str() {
        return Value::String(text.to_owned());
    }
    if let Some(items) = value.as_array() {
        return Value::Array(items.iter().map(json_of).collect());
    }
    if let Some(object) = value.as_object() {
        return Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), json_of(value)))
                .collect(),
        );
    }
    // Null 与上传文件都降级为 JSON null（与旧版逐分支行为一致）。
    Value::Null
}

/// `blocks`（数组形式）的块列表规则：非数组跳过，数组则逐块校验。
struct BlocksRule {
    locale: String,
}

impl ValidationRule for BlocksRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(value) = field.value else {
            return Ok(());
        };
        if !value.is_array() {
            return Ok(());
        }

        match check_blocks(&json_of(value), &self.locale) {
            Some(message) => Err(RuleError::invalid(message)),
            None => Ok(()),
        }
    }
}

/// `uid` 规则：`receiver` 为 `uid` 时必须是可解析的用户 ID 且存在。
struct UidRule {
    locale: String,
}

impl ValidationRule for UidRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        if field.get("receiver").and_then(InputValue::as_str) != Some("uid") {
            return Ok(());
        }
        let Some(value) = field.value else {
            return Ok(()); // 缺失交给 required_if
        };
        let uid = if let Some(number) = value.as_number() {
            number.as_i64()
        } else if let Some(text) = value.as_str() {
            text.trim().parse::<i64>().ok()
        } else {
            value.as_bool().map(i64::from)
        }
        .filter(|uid| *uid > 0);

        match uid {
            None => Err(RuleError::invalid(validation::message(
                &self.locale,
                "integer",
                "uid",
                &[],
            ))),
            Some(uid) => {
                if User::find_by_id(uid).await?.is_some() {
                    Ok(())
                } else {
                    Err(RuleError::invalid(validation::message(
                        &self.locale,
                        "exists",
                        "uid",
                        &[],
                    )))
                }
            }
        }
    }
}

/// `email` 规则：`receiver` 为 `email` 时必须是已注册邮箱。
struct EmailExistsRule {
    locale: String,
}

impl ValidationRule for EmailExistsRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        if field.get("receiver").and_then(InputValue::as_str) != Some("email") {
            return Ok(());
        }
        let Some(value) = field.value else {
            return Ok(()); // 缺失交给 required_if
        };
        let Some(email) = value.as_str() else {
            return Ok(()); // 格式交给 email 规则
        };

        if User::find_by_email(email.trim()).await?.is_some() {
            Ok(())
        } else {
            Err(RuleError::invalid(validation::message(
                &self.locale,
                "exists",
                "email",
                &[],
            )))
        }
    }
}

impl ValidatesRequest for CommunicationInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = validation::Vr::for_request(request);
        let locale_code = crate::support::locale::resolve(request, request.session().ok());
        let mut rules = validation::rules()
            // PHP：'title' => 'required|string|max:100'（输入前先去首尾空白）。
            .field(
                "title",
                [
                    vr.required("title"),
                    vr.func({
                        let locale_code = locale_code.clone();
                        move |value| {
                            let locale_code = locale_code.clone();
                            Box::pin(async move {
                                let trimmed = value.trim();
                                if trimmed.is_empty() {
                                    Ok::<Option<String>, String>(Some(validation::required(
                                        &locale_code,
                                        "title",
                                    )))
                                } else if trimmed.chars().count() > 100 {
                                    Ok(Some(validation::max_string(&locale_code, "title", 100)))
                                } else {
                                    Ok(None)
                                }
                            })
                        }
                    }),
                ],
            )
            // PHP：'kind' => 'required|in:announcement,message,both'。
            .field(
                "kind",
                [
                    vr.required("kind"),
                    vr.in_list("kind", &[ANNOUNCEMENT, MESSAGE, BOTH]),
                ],
            )
            // PHP：'editor' => 'required|in:source,blocks'。
            .field(
                "editor",
                [
                    vr.required("editor"),
                    vr.in_list("editor", &["source", "blocks"]),
                ],
            )
            // PHP：'source' => 'nullable|string|max:100000'。
            .field("source", [vr.max_string("source", MAX_SOURCE)])
            // PHP：'locale' => 'nullable|string|max:20'。
            .field("locale", [vr.max_string("locale", 20)])
            // PHP：'receiver' => 'required|in:all,normal,uid,email'。
            .field(
                "receiver",
                [
                    vr.required("receiver"),
                    vr.in_list("receiver", &["all", "normal", "uid", "email"]),
                ],
            )
            // PHP：'operation' => 'required|in:draft,publish'。
            .field(
                "operation",
                [
                    vr.required("operation"),
                    vr.in_list("operation", &["draft", "publish"]),
                ],
            )
            .field(
                "uid",
                [
                    vr.required_if("uid", "receiver", "uid"),
                    Rule::custom(UidRule {
                        locale: locale_code.clone(),
                    }),
                ],
            )
            .field(
                "email",
                [
                    vr.required_if("email", "receiver", "email"),
                    vr.email("email"),
                    Rule::custom(EmailExistsRule {
                        locale: locale_code.clone(),
                    }),
                ],
            );

        // `blocks_json` 优先（前端把整块列表序列化成一个字段发过来）。
        if self.blocks_json.is_some() {
            rules = rules.field(
                "blocks_json",
                [vr.func({
                    let locale_code = locale_code.clone();
                    move |text| {
                        let locale_code = locale_code.clone();
                        Box::pin(async move {
                            match serde_json::from_str::<Value>(&text) {
                                Ok(value) if value.is_array() => {
                                    Ok::<Option<String>, String>(check_blocks(&value, &locale_code))
                                }
                                _ => Ok(Some(validation::message(
                                    &locale_code,
                                    "json",
                                    "blocks_json",
                                    &[],
                                ))),
                            }
                        })
                    }
                })],
            );
        } else if self.blocks.is_some() {
            rules = rules.field(
                "blocks",
                [Rule::custom(BlocksRule {
                    locale: locale_code.clone(),
                })],
            );
        }

        Ok(rules)
    }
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

/// 从已校验的输入组装表单（纯转换，不再产生错误）。
fn form_of(input: CommunicationInput) -> Form {
    let uid = input.uid.as_ref().and_then(|value| match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    });

    let blocks = if let Some(text) = &input.blocks_json {
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_array)
            .map(|value| value.to_string())
    } else {
        input
            .blocks
            .as_ref()
            .filter(|value| value.is_array())
            .map(Value::to_string)
    };

    Form {
        title: input
            .title
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_string(),
        kind: input.kind.unwrap_or_default(),
        editor: input.editor.unwrap_or_default(),
        source: input.source.filter(|source| !source.is_empty()),
        blocks,
        locale: input
            .locale
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_string(),
        receiver: input.receiver.unwrap_or_else(|| "all".to_string()),
        uid,
        email: input
            .email
            .as_deref()
            .map(str::trim)
            .filter(|email| !email.is_empty())
            .map(str::to_string),
        publish: input.operation.as_deref() == Some("publish"),
    }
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
    let users = db::table("users").order_by(db::col("uid"));
    let users = match receiver.as_str() {
        "normal" => users.filter(db::col("permission").eq(0)),
        "uid" => users.filter(db::col("uid").eq(uid.unwrap_or_default())),
        "email" => users.filter(db::col("email").eq(email.as_str())),
        _ => users.filter(db::col("permission").ge(0)),
    };
    let ids: Vec<i64> = users.pluck("uid").await?;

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
    let input: CommunicationInput = request.validate().await?;
    let form = form_of(input);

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

    let input: CommunicationInput = request.validate().await?;
    let form = form_of(input);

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

/// `POST /admin/communications/import` 的输入（PHP `'source' => 'nullable|string|max:100000'`）。
#[laravel::input]
pub struct ImportInput {
    #[serde(default)]
    pub source: Option<String>,
}

impl ValidatesRequest for ImportInput {
    async fn authorize(_request: &Request) -> laravel::Result<bool> {
        Ok(true)
    }

    async fn rules(&self, request: &Request, _rules: Rules) -> laravel::Result<Rules> {
        let vr = validation::Vr::for_request(request);

        Ok(validation::rules().field("source", [vr.max_string("source", MAX_SOURCE)]))
    }
}

/// `POST /admin/communications/import`：Markdown 源 → 块列表。
pub async fn import(request: Request) -> laravel::Result<Response> {
    match require_admin(&request).await? {
        Ok(_) => {}
        Err(response) => return Ok(response),
    }

    let input: ImportInput = request.validate().await?;
    let source = input.source.unwrap_or_default();

    Ok(Json(json!({ "blocks": communication::import_blocks(&source) })).into_response())
}

/// `/admin/communications` 的页面壳（列表与编辑器都在 SPA 里）。
pub async fn page(request: Request) -> laravel::Result<Response> {
    crate::http::handlers::admin::page_shell(request).await
}
