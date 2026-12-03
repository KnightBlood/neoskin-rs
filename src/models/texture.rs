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
    pub upload_at: laravel::time::civil::DateTime,
}

impl Texture {
    pub async fn find_by_id(tid: i64) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT tid, name, type, hash, size, uploader, public, upload_at \
             FROM textures WHERE tid = {tid} LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 按 `hash` 查找（同 hash 可能被多个用户引用，取最早一条）。
    pub async fn find_by_hash(hash: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT tid, name, type, hash, size, uploader, public, upload_at \
             FROM textures WHERE hash = {hash} ORDER BY tid LIMIT 1"
        )
        .select_one_as()
        .await
    }

    /// 该纹理是否为 Alex（slim）模型。
    pub fn is_slim(&self) -> bool {
        self.texture_type == "alex"
    }
}
