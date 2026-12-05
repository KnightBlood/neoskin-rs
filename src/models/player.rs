//! `players` 表：`pid`, `uid`, `name`, `tid_skin`, `tid_cape`, `last_modified`。

use laravel::db::{self, col};

#[derive(Debug, Clone, db::FromRow)]
pub struct Player {
    pub pid: i64,
    pub uid: i64,
    pub name: String,
    pub tid_skin: i64,
    pub tid_cape: i64,
    pub last_modified: laravel::time::civil::DateTime,
}

impl Player {
    /// 按角色名精确查找（PHP 的 `Player::where('name', ...)`）。
    pub async fn find_by_name(name: &str) -> laravel::Result<Option<Self>> {
        db::table("players")
            .filter(col("name").eq(name))
            .first()
            .await
    }

    pub async fn find_by_id(pid: i64) -> laravel::Result<Option<Self>> {
        db::table("players")
            .filter(col("pid").eq(pid))
            .first()
            .await
    }

    /// 某个用户下的全部角色（PHP `$user->players`，按 `pid` 升序）。
    pub async fn list_of(uid: i64) -> laravel::Result<Vec<Self>> {
        db::table("players")
            .filter(col("uid").eq(uid))
            .order_by(col("pid"))
            .get()
            .await
    }

    /// 某个用户下的全部角色名（升序），用于 `/api/players`。
    pub async fn names_of(uid: i64) -> laravel::Result<Vec<String>> {
        db::table("players")
            .filter(col("uid").eq(uid))
            .order_by(col("pid"))
            .pluck("name")
            .await
    }

    pub async fn count_of(uid: i64) -> laravel::Result<i64> {
        Ok(db::table("players")
            .filter(col("uid").eq(uid))
            .count()
            .await? as i64)
    }

    /// 管理端列表的总条数（`q` 为空时是全部角色）。
    pub async fn count_search(keyword: &str, pattern: &str) -> laravel::Result<i64> {
        let query = db::table("players");
        let query = if keyword.is_empty() {
            query
        } else {
            query.filter(col("name").like(pattern))
        };

        Ok(query.count().await? as i64)
    }

    /// 管理端列表的一页（新的在前）。
    pub async fn page_search(
        keyword: &str,
        pattern: &str,
        limit: i64,
        offset: i64,
    ) -> laravel::Result<Vec<Self>> {
        let query = db::table("players");
        let query = if keyword.is_empty() {
            query
        } else {
            query.filter(col("name").like(pattern))
        };

        query
            .order_by(col("pid").desc())
            .limit(limit.max(0) as u64)
            .offset(offset.max(0) as u64)
            .get()
            .await
    }
}
