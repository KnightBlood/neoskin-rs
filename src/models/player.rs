//! `players` 表：`pid`, `uid`, `name`, `tid_skin`, `tid_cape`, `last_modified`。

use laravel::db;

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
        db::query!(
            "SELECT pid, uid, name, tid_skin, tid_cape, last_modified \
             FROM players WHERE name = {name} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    pub async fn find_by_id(pid: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT pid, uid, name, tid_skin, tid_cape, last_modified \
             FROM players WHERE pid = {pid} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 某个用户下的全部角色（PHP `$user->players`，按 `pid` 升序）。
    pub async fn list_of(uid: i64) -> laravel::Result<Vec<Self>> {
        db::query!(
            "SELECT pid, uid, name, tid_skin, tid_cape, last_modified \
             FROM players WHERE uid = {uid} ORDER BY pid"
        )
        .select_as()
        .await
    }

    /// 某个用户下的全部角色名（升序），用于 `/api/players`。
    pub async fn names_of(uid: i64) -> laravel::Result<Vec<String>> {
        db::query!("SELECT name FROM players WHERE uid = {uid} ORDER BY pid")
            .select_as::<String>()
            .await
    }

    pub async fn count_of(uid: i64) -> laravel::Result<i64> {
        Ok(db::query!("SELECT COUNT(*) FROM players WHERE uid = {uid}")
            .scalar::<i64>()
            .await?
            .unwrap_or(0))
    }

    /// 管理端列表的总条数（`q` 为空时是全部角色）。
    pub async fn count_search(keyword: &str, pattern: &str) -> laravel::Result<i64> {
        Ok(
            db::query!(
                "SELECT COUNT(*) FROM players WHERE ({keyword} = '' OR name LIKE {pattern})"
            )
            .scalar::<i64>()
            .await?
            .unwrap_or(0),
        )
    }

    /// 管理端列表的一页（新的在前）。
    pub async fn page_search(
        keyword: &str,
        pattern: &str,
        limit: i64,
        offset: i64,
    ) -> laravel::Result<Vec<Self>> {
        db::query!(
            "SELECT pid, uid, name, tid_skin, tid_cape, last_modified FROM players \
             WHERE ({keyword} = '' OR name LIKE {pattern}) \
             ORDER BY pid DESC LIMIT {limit} OFFSET {offset}"
        )
        .select_as()
        .await
    }
}
