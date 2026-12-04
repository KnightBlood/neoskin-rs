//! `textures` 表：`tid`, `name`, `type`, `hash`, `size`, `uploader`, `public`, `upload_at`。
//!
//! `type` 是 Rust 关键字，用 `#[db(rename = "type")]` 映射回原列名；
//! `public` 是 PostgreSQL 的保留字，裸写在 SQL 字面量里会解析成 schema 名，
//! 所以这里的查询一律走查询构造器（它会替标识符加对应当方言的引号）。

use laravel::db;
use laravel::db::col;

/// 表里的列（顺序与迁移一致）。
const COLUMNS: [&str; 9] = [
    "tid",
    "name",
    "type",
    "hash",
    "size",
    "uploader",
    "public",
    "upload_at",
    "likes",
];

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
    fn query() -> db::Builder {
        db::table("textures").select(COLUMNS)
    }

    pub async fn find_by_id(tid: i64) -> laravel::Result<Option<Self>> {
        Self::query().filter(col("tid").eq(tid)).first().await
    }

    /// 按 `hash` 查找（同 hash 可能被多个用户引用，取最早一条）。
    pub async fn find_by_hash(hash: &str) -> laravel::Result<Option<Self>> {
        Self::query()
            .filter(col("hash").eq(hash))
            .order_by(col("tid"))
            .first()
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

        Self::query()
            .filter(col("tid").is_in(tids.to_vec()))
            .get()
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
