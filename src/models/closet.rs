//! `user_closet` 表：`user_uid` + `texture_tid` + `item_name`。
//!
//! 该表在 PHP 里没有主键（`$table->primary(['user_uid', 'texture_tid'])` 之外无自增），
//! 因此所有读写都按 `(user_uid, texture_tid)` 组合定位。

use laravel::db;

#[derive(Debug, Clone, db::FromRow)]
pub struct ClosetItem {
    pub user_uid: i64,
    pub texture_tid: i64,
    pub item_name: Option<String>,
}

impl ClosetItem {
    /// 某个用户衣柜里的全部条目（按 `texture_tid` 倒序，与 PHP `orderBy('tid','desc')` 一致）。
    pub async fn list_of(uid: i64) -> laravel::Result<Vec<Self>> {
        db::query!(
            "SELECT user_uid, texture_tid, item_name FROM user_closet \
             WHERE user_uid = {uid} ORDER BY texture_tid DESC"
        )
        .select_as()
        .await
    }

    /// 衣柜内的材质 id（`/api/closet/ids`）。
    pub async fn ids_of(uid: i64) -> laravel::Result<Vec<i64>> {
        db::query!(
            "SELECT texture_tid FROM user_closet WHERE user_uid = {uid} ORDER BY texture_tid DESC"
        )
        .select_as::<i64>()
        .await
    }

    pub async fn contains(uid: i64, tid: i64) -> laravel::Result<bool> {
        Ok(db::query!(
            "SELECT COUNT(*) FROM user_closet WHERE user_uid = {uid} AND texture_tid = {tid}"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or(0)
            > 0)
    }
}
