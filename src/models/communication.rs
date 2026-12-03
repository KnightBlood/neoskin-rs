//! `communications` 表（公告与站内信的正文来源）。
//!
//! 与 `models::notification` 里只读的投影不同，这里是管理端需要读写的全集：
//! `audience`（投递范围）、`delivery_token`（投递批次）、`published_at` 等。
//!
//! `notifications.data` 是文本列（三种方言都没有 JSON 提取函数），凡是要按
//! JSON 里的字段过滤的地方，都把候选行读进内存再在 Rust 侧判断。

use laravel::db;
use laravel::time::civil::DateTime;
use serde_json::Value;

/// `kind` 取值。
pub const ANNOUNCEMENT: &str = "announcement";
pub const MESSAGE: &str = "message";
pub const BOTH: &str = "both";
/// `status` 取值。
pub const DRAFT: &str = "draft";
pub const PUBLISHED: &str = "published";
pub const WITHDRAWN: &str = "withdrawn";

#[derive(Debug, Clone, db::FromRow)]
pub struct Communication {
    pub id: i64,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub locale: String,
    pub editor: String,
    pub source: Option<String>,
    pub blocks: Option<String>,
    pub audience: Option<String>,
    pub author_id: Option<i64>,
    pub delivery_token: Option<String>,
    pub published_at: Option<DateTime>,
    pub created_at: Option<DateTime>,
    pub updated_at: Option<DateTime>,
}

/// 写入用的字段集合（`id` 之外的所有列）。
#[derive(Debug, Clone, Default)]
pub struct Draft {
    pub title: String,
    pub kind: String,
    pub status: String,
    pub locale: String,
    pub editor: String,
    pub source: Option<String>,
    pub blocks: Option<String>,
    pub audience: Option<String>,
    pub author_id: Option<i64>,
    pub delivery_token: Option<String>,
    pub published_at: Option<DateTime>,
}

impl Communication {
    pub async fn find(id: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, title, kind, status, locale, editor, source, blocks, audience, \
             author_id, delivery_token, published_at, created_at, updated_at \
             FROM communications WHERE id = {id} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// PHP `Communications::currentAnnouncement()`：该语言下最新的公告。
    ///
    /// 排序沿用 PHP：`updated_at DESC, kind ASC, id DESC`，
    /// 且 `kind = 'both'` 的记录只有在已发布时才算公告。
    pub async fn latest_announcement(locale: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, title, kind, status, locale, editor, source, blocks, audience, \
             author_id, delivery_token, published_at, created_at, updated_at \
             FROM communications \
             WHERE locale = {locale} \
               AND (kind = 'announcement' OR (kind = 'both' AND status = 'published')) \
             ORDER BY updated_at DESC, kind, id DESC LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 站内信列表的总条数（`kind in ('message','both')`）。
    pub async fn count_messages() -> laravel::Result<i64> {
        Ok(
            db::query!("SELECT COUNT(*) FROM communications WHERE kind IN ('message', 'both')")
                .scalar::<i64>()
                .await?
                .unwrap_or(0),
        )
    }

    /// 站内信列表的一页（新的在前）。
    pub async fn page_messages(limit: i64, offset: i64) -> laravel::Result<Vec<Self>> {
        db::query!(
            "SELECT id, title, kind, status, locale, editor, source, blocks, audience, \
             author_id, delivery_token, published_at, created_at, updated_at \
             FROM communications WHERE kind IN ('message', 'both') \
             ORDER BY id DESC LIMIT {limit} OFFSET {offset}"
        )
        .select_as()
        .await
    }

    /// 关联到某条 `both` 通信的公告记录（PHP `audience->communication_id`）。
    pub async fn announcements_of(origin: i64) -> laravel::Result<Vec<Self>> {
        let rows: Vec<Self> = db::query!(
            "SELECT id, title, kind, status, locale, editor, source, blocks, audience, \
             author_id, delivery_token, published_at, created_at, updated_at \
             FROM communications WHERE kind = 'announcement'"
        )
        .select_as()
        .await?;

        Ok(rows
            .into_iter()
            .filter(|row| {
                audience_value(row.audience.as_deref(), "communication_id") == Some(origin)
            })
            .collect())
    }

    /// 插入一条记录并回查自增 id（MySQL 不支持 `RETURNING`）。
    pub async fn insert(draft: &Draft) -> laravel::Result<i64> {
        let Draft {
            title,
            kind,
            status,
            locale,
            editor,
            source,
            blocks,
            audience,
            author_id,
            delivery_token,
            published_at,
        } = draft.clone();
        let now = crate::support::storage::now_datetime();

        db::query!(
            "INSERT INTO communications \
             (title, kind, status, locale, editor, source, blocks, audience, author_id, \
              delivery_token, published_at, created_at, updated_at) \
             VALUES ({title}, {kind}, {status}, {locale}, {editor}, {source}, {blocks}, {audience}, \
                     {author_id}, {delivery_token}, {published_at}, {now}, {now})"
        )
        .insert()
        .await?;

        Ok(db::query!(
            "SELECT id FROM communications WHERE title = {title} AND kind = {kind} \
             AND locale = {locale} AND created_at = {now} ORDER BY id DESC LIMIT 1"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or_default())
    }

    pub async fn update(id: i64, draft: &Draft) -> laravel::Result<()> {
        let Draft {
            title,
            kind,
            status,
            locale,
            editor,
            source,
            blocks,
            audience,
            author_id,
            delivery_token,
            published_at,
        } = draft.clone();
        let now = crate::support::storage::now_datetime();

        db::query!(
            "UPDATE communications SET title = {title}, kind = {kind}, status = {status}, \
             locale = {locale}, editor = {editor}, source = {source}, blocks = {blocks}, \
             audience = {audience}, author_id = {author_id}, delivery_token = {delivery_token}, \
             published_at = {published_at}, updated_at = {now} WHERE id = {id}"
        )
        .update()
        .await?;

        Ok(())
    }

    /// 撤回：`status = withdrawn`（PHP `Communications::withdraw()`）。
    pub async fn withdraw(id: i64) -> laravel::Result<()> {
        let now = crate::support::storage::now_datetime();
        let status = WITHDRAWN;
        db::query!(
            "UPDATE communications SET status = {status}, updated_at = {now} WHERE id = {id}"
        )
        .update()
        .await?;

        Ok(())
    }

    /// 更新已投递站内信的正文载荷（PHP `Communications::synchronize()`）。
    ///
    /// 先按 `data LIKE '%communication_id%'` 收窄，再在 Rust 侧按
    /// `communication_id` + `delivery_token` 精确匹配。
    pub async fn synchronize(id: i64, delivery_token: &str, payload: &str) -> laravel::Result<()> {
        let now = crate::support::storage::now_datetime();
        let pattern = "%communication_id%";
        let rows = db::query!("SELECT id, data FROM notifications WHERE data LIKE {pattern}")
            .select_as::<(String, String)>()
            .await
            .unwrap_or_default();

        for (notification_id, data) in rows {
            let Ok(value) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            let matched = value.get("communication_id").and_then(Value::as_i64) == Some(id)
                && value.get("delivery_token").and_then(Value::as_str) == Some(delivery_token);
            if !matched {
                continue;
            }

            db::query!(
                "UPDATE notifications SET data = {payload}, updated_at = {now} \
                 WHERE id = {notification_id}"
            )
            .update()
            .await?;
        }

        Ok(())
    }
}

/// 读 `audience` JSON 里的整数字段。
pub fn audience_value(audience: Option<&str>, key: &str) -> Option<i64> {
    audience
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| value.get(key).and_then(Value::as_i64))
}

/// 读 `audience` JSON 里的字符串字段。
pub fn audience_text(audience: Option<&str>, key: &str, fallback: &str) -> String {
    audience
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| value.get(key).and_then(Value::as_str).map(str::to_string))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}
