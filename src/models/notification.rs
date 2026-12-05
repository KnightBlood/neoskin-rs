//! `notifications` 表（Laravel `Notifiable` 的 database 通道）。
//!
//! `data` 是一段 JSON 文本，站内信里放 `title` / `content` / `format` /
//! `communication_id` / `delivery_token`。跨三种方言都没有 JSON 提取函数，
//! 所以过滤与解析都放在 Rust 侧做（见 `http::handlers::notification`）。

use laravel::db::{self, col, values};
use laravel::time::civil::DateTime;

/// `notifiable_type` 的取值（PHP `App\Models\User`）。
pub const NOTIFIABLE_USER: &str = "App\\Models\\User";

#[derive(Debug, Clone, db::FromRow)]
pub struct Notification {
    pub id: String,
    pub data: String,
    pub read_at: Option<DateTime>,
    pub created_at: Option<DateTime>,
}

impl Notification {
    /// 某用户的全部站内信（新的在前）。
    ///
    /// 不在这里分页：可见性依赖 `communications` 的当前状态，只有把整份
    /// 列表过滤完才知道真实总数，因此分页在处理器里做。
    pub async fn all_for(uid: i64) -> laravel::Result<Vec<Self>> {
        db::table("notifications")
            .select(["id", "data", "read_at", "created_at"])
            .filter(col("notifiable_type").eq(NOTIFIABLE_USER) & col("notifiable_id").eq(uid))
            .order_by(col("created_at").desc())
            .order_by(col("id").desc())
            .get()
            .await
    }

    pub async fn find_for(uid: i64, id: &str) -> laravel::Result<Option<Self>> {
        db::table("notifications")
            .select(["id", "data", "read_at", "created_at"])
            .filter(
                col("notifiable_type").eq(NOTIFIABLE_USER)
                    & col("notifiable_id").eq(uid)
                    & col("id").eq(id),
            )
            .first()
            .await
    }

    pub async fn mark_read(uid: i64, id: &str, now: DateTime) -> laravel::Result<()> {
        db::table("notifications")
            .filter(
                col("notifiable_type").eq(NOTIFIABLE_USER)
                    & col("notifiable_id").eq(uid)
                    & col("id").eq(id),
            )
            .update(values! { read_at: now })
            .await?;

        Ok(())
    }

    pub async fn insert(uid: i64, id: &str, data: &str, now: DateTime) -> laravel::Result<()> {
        db::table("notifications")
            .insert(values! {
                id: id,
                "type": "App\\Notifications\\SiteMessage",
                notifiable_type: NOTIFIABLE_USER,
                notifiable_id: uid,
                data: data,
                read_at: Option::<DateTime>::None,
                created_at: now,
                updated_at: now,
            })
            .await?;

        Ok(())
    }
}

/// `communications` 表里与站内信相关的列（可见性判定与正文渲染用）。
#[derive(Debug, Clone, db::FromRow)]
pub struct Communication {
    pub id: i64,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub editor: String,
    pub source: Option<String>,
    pub blocks: Option<String>,
    pub delivery_token: Option<String>,
}

impl Communication {
    /// 按 id 批量取；空列表必须提前返回（`{...ids}` 展开不接受空输入）。
    pub async fn find_many(ids: &[i64]) -> laravel::Result<Vec<Self>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        db::table("communications")
            .select([
                "id",
                "title",
                "kind",
                "status",
                "editor",
                "source",
                "blocks",
                "delivery_token",
            ])
            .filter(col("id").is_in(ids))
            .get()
            .await
    }

    /// PHP `Communications::visible()`：站内信只有在对应通信仍处于
    /// `published`（且 kind 为 message/both、投递令牌一致）时才可见。
    pub fn visible_to(&self, delivery_token: Option<&str>) -> bool {
        if self.status != "published" || !matches!(self.kind.as_str(), "message" | "both") {
            return false;
        }

        match (self.delivery_token.as_deref(), delivery_token) {
            (None, None) => true,
            (left, right) => left == right,
        }
    }
}
