//! `textures` 表：`tid`, `name`, `type`, `hash`, `size`, `uploader`, `public`, `upload_at`。
//!
//! `type` 是 Rust 关键字，用 `#[db(rename = "type")]` 映射回原列名。

use laravel::db;

#[derive(Debug, Clone, db::FromRow)]
pub struct Texture {
    pub tid: i64,
    pub name: String,
    #[db(rename = "type")]
    pub texture_type: String,
    pub hash: String,
    pub size: i64,
    pub uploader: i64,
    /// PHP `tinyInteger`：0 = 私有，1 = 公开，2 = 私密分享；保持整数语义。
    pub public: i64,
    pub likes: i64,
    pub upload_at: laravel::time::civil::DateTime,
}

impl Texture {
    pub async fn find_by_id(tid: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT tid, name, type, hash, size, uploader, public, upload_at, likes \
             FROM textures WHERE tid = {tid} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 按 `hash` 查找（同 hash 可能被多个用户引用，取最早一条）。
    pub async fn find_by_hash(hash: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT tid, name, type, hash, size, uploader, public, upload_at, likes \
             FROM textures WHERE hash = {hash} ORDER BY tid LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 该纹理是否为 Alex（slim）模型。
    pub fn is_slim(&self) -> bool {
        self.texture_type == "alex"
    }

    /// 皮肤（steve/alex）还是披风。
    pub fn is_cape(&self) -> bool {
        self.texture_type == "cape"
    }

    /// 按 tid 批量取（衣柜列表用）。
    ///
    /// 空列表必须提前返回：`{...tids}` 的展开在空输入时会报
    /// 「SQL expansion requires at least one value or row」，`IN ()` 也不是合法 SQL。
    pub async fn find_many(tids: &[i64]) -> laravel::Result<Vec<Self>> {
        if tids.is_empty() {
            return Ok(Vec::new());
        }

        db::query!(
            "SELECT tid, name, type, hash, size, uploader, public, upload_at, likes \
             FROM textures WHERE tid IN ({...tids})"
        )
        .select_as()
        .await
    }

    /// PHP `Texture::toJson()` 里前端实际用到的字段。
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "tid": self.tid,
            "name": self.name,
            "type": self.texture_type,
            "hash": self.hash,
            "size": self.size,
            "uploader": self.uploader,
            "public": self.public != 0,
            "upload_at": crate::support::storage::datetime_string(self.upload_at),
            "likes": self.likes,
            "model": if self.is_slim() { "slim" } else { "default" },
        })
    }
}
