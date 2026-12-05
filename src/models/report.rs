//! `reports` 表：`id`, `tid`, `uploader`, `reporter`, `reason`, `status`, `report_at`。
//!
//! 状态是 PHP 的 `Report::PENDING / RESOLVED / REJECTED`（0 / 1 / 2）。
//! 表没有 `updated_at`，`report_at` 只在插入时写一次。

use laravel::db::{self, col, values};
use laravel::time::civil::DateTime;

/// PHP `Report::PENDING`。
pub const PENDING: i64 = 0;
/// PHP `Report::RESOLVED`。
pub const RESOLVED: i64 = 1;
/// PHP `Report::REJECTED`。
pub const REJECTED: i64 = 2;

/// 表里的列（顺序与迁移一致）。
const COLUMNS: [&str; 7] = [
    "id",
    "tid",
    "uploader",
    "reporter",
    "reason",
    "status",
    "report_at",
];

#[derive(Debug, Clone, db::FromRow)]
pub struct Report {
    pub id: i64,
    pub tid: i64,
    pub uploader: i64,
    pub reporter: i64,
    pub reason: String,
    pub status: i64,
    pub report_at: DateTime,
}

impl Report {
    fn query() -> db::Builder {
        db::table("reports").select(COLUMNS)
    }

    pub async fn find(id: i64) -> laravel::Result<Option<Self>> {
        Self::query().filter(col("id").eq(id)).first().await
    }

    /// 同一用户对同一材质的举报是否已存在（PHP 的重复举报拦截）。
    pub async fn exists(reporter: i64, tid: i64) -> laravel::Result<bool> {
        Ok(db::table("reports")
            .filter(col("reporter").eq(reporter) & col("tid").eq(tid))
            .count()
            .await?
            > 0)
    }

    pub async fn create(
        tid: i64,
        uploader: i64,
        reporter: i64,
        reason: &str,
        report_at: DateTime,
    ) -> laravel::Result<()> {
        // 常量先落局部变量：`values!` 的取值位置只接受表达式，路径表达式不够稳妥。
        let status = PENDING;
        db::table("reports")
            .insert(values! {
                tid: tid,
                uploader: uploader,
                reporter: reporter,
                reason: reason,
                status: status,
                report_at: report_at,
            })
            .await?;

        Ok(())
    }

    pub async fn set_status(id: i64, status: i64) -> laravel::Result<()> {
        db::table("reports")
            .filter(col("id").eq(id))
            .update(values! { status: status })
            .await?;

        Ok(())
    }

    pub async fn count_of_reporter(reporter: i64) -> laravel::Result<i64> {
        Ok(db::table("reports")
            .filter(col("reporter").eq(reporter))
            .count()
            .await? as i64)
    }

    /// `GET /api/user/reports` 的一页（新的在前）。
    pub async fn page_of_reporter(
        reporter: i64,
        limit: i64,
        offset: i64,
    ) -> laravel::Result<Vec<Self>> {
        Self::query()
            .filter(col("reporter").eq(reporter))
            .order_by(col("report_at").desc())
            .order_by(col("id").desc())
            .limit(limit.max(0) as u64)
            .offset(offset.max(0) as u64)
            .get()
            .await
    }

    /// 管理端总数。`keyword` 为空时统计全部。
    pub async fn count_managed(keyword: &str, pattern: &str) -> laravel::Result<i64> {
        Ok(managed_query(keyword, pattern).count().await? as i64)
    }

    /// 管理端一页：带材质名与双方昵称（PHP `with(['texture', 'textureUploader', 'informer'])`）。
    pub async fn page_managed(
        keyword: &str,
        pattern: &str,
        limit: i64,
        offset: i64,
    ) -> laravel::Result<Vec<ManagedRow>> {
        managed_query(keyword, pattern)
            .select((
                col("r.id"),
                col("r.tid"),
                col("r.uploader"),
                col("r.reporter"),
                col("r.reason"),
                col("r.status"),
                col("r.report_at"),
                col("t.name").alias("texture_name"),
                col("t.type").alias("texture_type"),
                col("u.nickname").alias("uploader_nickname"),
                col("i.nickname").alias("reporter_nickname"),
            ))
            .order_by(col("r.report_at").desc())
            .order_by(col("r.id").desc())
            .limit(limit.max(0) as u64)
            .offset(offset.max(0) as u64)
            .get()
            .await
    }
}

/// 管理端的公共查询：三个 `LEFT JOIN`，`keyword` 为空时不追加任何条件。
///
/// 被关联的材质/用户可能已被删除，所以只能用 `left_join`（对应 PHP 的
/// `with()` 语义：关联缺失时为 `null`）。
fn managed_query(keyword: &str, pattern: &str) -> db::Builder {
    let search = (!keyword.is_empty()).then(|| {
        col("r.reason").like(pattern)
            | col("t.name").like(pattern)
            | col("u.nickname").like(pattern)
            | col("i.nickname").like(pattern)
    });

    db::table("reports as r")
        .left_join("textures as t", col("t.tid").eq(col("r.tid")))
        .left_join("users as u", col("u.uid").eq(col("r.uploader")))
        .left_join("users as i", col("i.uid").eq(col("r.reporter")))
        .filter(search)
}

/// 管理端列表行：举报本身 + 关联对象的展示字段。
#[derive(Debug, Clone, db::FromRow)]
pub struct ManagedRow {
    pub id: i64,
    pub tid: i64,
    pub uploader: i64,
    pub reporter: i64,
    pub reason: String,
    pub status: i64,
    pub report_at: DateTime,
    pub texture_name: Option<String>,
    pub texture_type: Option<String>,
    pub uploader_nickname: Option<String>,
    pub reporter_nickname: Option<String>,
}

impl ManagedRow {
    /// 与前端 `AdminReport` 契约一致：`texture` / `texture_uploader` / `informer`
    /// 在被关联对象已删除时为 `null`。
    pub fn to_json(&self) -> serde_json::Value {
        let texture = self.texture_name.as_ref().map(|name| {
            serde_json::json!({
                "tid": self.tid,
                "name": name,
                "type": self.texture_type.clone().unwrap_or_default(),
            })
        });
        let uploader = self
            .uploader_nickname
            .as_ref()
            .map(|nickname| serde_json::json!({ "uid": self.uploader, "nickname": nickname }));
        let informer = self
            .reporter_nickname
            .as_ref()
            .map(|nickname| serde_json::json!({ "uid": self.reporter, "nickname": nickname }));

        serde_json::json!({
            "id": self.id,
            "tid": self.tid,
            "uploader": self.uploader,
            "reporter": self.reporter,
            "reason": self.reason,
            "status": self.status,
            "report_at": crate::support::storage::datetime_string(self.report_at),
            "texture": texture,
            "texture_uploader": uploader,
            "informer": informer,
        })
    }
}
