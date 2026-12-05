//! `user_closet` 表：`user_uid` + `texture_tid` + `item_name`。
//!
//! 该表在 PHP 里没有主键（`$table->primary(['user_uid', 'texture_tid'])` 之外无自增），
//! 因此所有读写都按 `(user_uid, texture_tid)` 组合定位。

use laravel::db::{self, col};

#[derive(Debug, Clone, db::FromRow)]
pub struct ClosetItem {
    pub user_uid: i64,
    pub texture_tid: i64,
    pub item_name: Option<String>,
}

impl ClosetItem {
    /// 某个用户衣柜里的全部条目（按 `texture_tid` 倒序，与 PHP `orderBy('tid','desc')` 一致）。
    pub async fn list_of(uid: i64) -> laravel::Result<Vec<Self>> {
        db::table("user_closet")
            .filter(col("user_uid").eq(uid))
            .order_by(col("texture_tid").desc())
            .get()
            .await
    }

    /// 衣柜内的材质 id（`/api/closet/ids`）。
    pub async fn ids_of(uid: i64) -> laravel::Result<Vec<i64>> {
        db::table("user_closet")
            .filter(col("user_uid").eq(uid))
            .order_by(col("texture_tid").desc())
            .pluck("texture_tid")
            .await
    }

    pub async fn contains(uid: i64, tid: i64) -> laravel::Result<bool> {
        Ok(db::table("user_closet")
            .filter(col("user_uid").eq(uid) & col("texture_tid").eq(tid))
            .count()
            .await?
            > 0)
    }
}
