//! `reports` 表：`id`, `tid`, `uploader`, `reporter`, `reason`, `status`, `report_at`。
//!
//! 状态是 PHP 的 `Report::PENDING / RESOLVED / REJECTED`（0 / 1 / 2）。
//! 表没有 `updated_at`，`report_at` 只在插入时写一次。

use laravel::db;
use laravel::time::civil::DateTime;

/// PHP `Report::PENDING`。
pub const PENDING: i64 = 0;
/// PHP `Report::RESOLVED`。
pub const RESOLVED: i64 = 1;
/// PHP `Report::REJECTED`。
pub const REJECTED: i64 = 2;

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
    pub async fn find(id: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT id, tid, uploader, reporter, reason, status, report_at \
             FROM reports WHERE id = {id} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 同一用户对同一材质的举报是否已存在（PHP 的重复举报拦截）。
    pub async fn exists(reporter: i64, tid: i64) -> laravel::Result<bool> {
        Ok(
            db::query!("SELECT COUNT(*) FROM reports WHERE reporter = {reporter} AND tid = {tid}")
                .scalar::<i64>()
                .await?
                .unwrap_or(0)
                > 0,
        )
    }

    pub async fn create(
        tid: i64,
        uploader: i64,
        reporter: i64,
        reason: &str,
        report_at: DateTime,
    ) -> laravel::Result<()> {
        // 宏的绑定值不能是路径表达式（常量也不行），先落局部变量。
        let status = PENDING;
        db::query!(
            "INSERT INTO reports (tid, uploader, reporter, reason, status, report_at) \
             VALUES ({tid}, {uploader}, {reporter}, {reason}, {status}, {report_at})"
        )
        .insert()
        .await?;

        Ok(())
    }

    pub async fn set_status(id: i64, status: i64) -> laravel::Result<()> {
        db::query!("UPDATE reports SET status = {status} WHERE id = {id}")
            .update()
            .await?;

        Ok(())
    }

    pub async fn count_of_reporter(reporter: i64) -> laravel::Result<i64> {
        Ok(
            db::query!("SELECT COUNT(*) FROM reports WHERE reporter = {reporter}")
                .scalar::<i64>()
                .await?
                .unwrap_or(0),
        )
    }

    /// `GET /api/user/reports` 的一页（新的在前）。
    pub async fn page_of_reporter(
        reporter: i64,
        limit: i64,
        offset: i64,
    ) -> laravel::Result<Vec<Self>> {
        db::query!(
            "SELECT id, tid, uploader, reporter, reason, status, report_at \
             FROM reports WHERE reporter = {reporter} \
             ORDER BY report_at DESC, id DESC LIMIT {limit} OFFSET {offset}"
        )
        .select_as()
        .await
    }

    /// 管理端总数。`keyword` 为空时统计全部。
    pub async fn count_managed(keyword: &str, pattern: &str) -> laravel::Result<i64> {
        Ok(db::query!(
            "SELECT COUNT(*) FROM reports r \
             LEFT JOIN textures t ON t.tid = r.tid \
             LEFT JOIN users u ON u.uid = r.uploader \
             LEFT JOIN users i ON i.uid = r.reporter \
             WHERE ({keyword} = '' OR r.reason LIKE {pattern} OR t.name LIKE {pattern} \
                    OR u.nickname LIKE {pattern} OR i.nickname LIKE {pattern})"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or(0))
    }

    /// 管理端一页：带材质名与双方昵称（PHP `with(['texture', 'textureUploader', 'informer'])`）。
    pub async fn page_managed(
        keyword: &str,
        pattern: &str,
        limit: i64,
        offset: i64,
    ) -> laravel::Result<Vec<ManagedRow>> {
        db::query!(
            "SELECT r.id, r.tid, r.uploader, r.reporter, r.reason, r.status, r.report_at, \
                    t.name AS texture_name, t.type AS texture_type, \
                    u.nickname AS uploader_nickname, i.nickname AS reporter_nickname \
             FROM reports r \
             LEFT JOIN textures t ON t.tid = r.tid \
             LEFT JOIN users u ON u.uid = r.uploader \
             LEFT JOIN users i ON i.uid = r.reporter \
             WHERE ({keyword} = '' OR r.reason LIKE {pattern} OR t.name LIKE {pattern} \
                    OR u.nickname LIKE {pattern} OR i.nickname LIKE {pattern}) \
             ORDER BY r.report_at DESC, r.id DESC LIMIT {limit} OFFSET {offset}"
        )
        .select_as()
        .await
    }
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
