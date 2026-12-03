//! `language_lines` 表（Spatie TranslationLoader 的覆盖项）。
//!
//! 列名 `group` 与 `key` 在 MySQL 里是保留字，而 `db::query!` 只接受 SQL 字面量、
//! 没法按方言切换引号，所以这里一律走查询构造器（它会替我们把标识符括起来）。

use laravel::db;
use laravel::db::col;
use laravel::time::civil::DateTime;

/// 表里的列（顺序与迁移一致）。
const COLUMNS: [&str; 6] = ["id", "group", "key", "text", "created_at", "updated_at"];

#[derive(Debug, Clone, db::FromRow)]
pub struct LanguageLine {
    pub id: i64,
    pub group: String,
    pub key: String,
    /// `{locale: text}` 的 JSON 文本（Spatie 用 JSON 列存多语言）。
    pub text: String,
    pub created_at: Option<DateTime>,
    pub updated_at: Option<DateTime>,
}

/// 整表读出来给翻译器做覆盖用（`group` / `key` 是保留字，同样走构造器）。
#[derive(Debug, db::FromRow)]
struct OverrideRow {
    group: String,
    key: String,
    text: Option<String>,
}

/// 一条已展开的覆盖项（一个语言一项）。
pub struct OverrideLine {
    pub locale: String,
    pub group: String,
    pub key: String,
    pub text: String,
}

impl LanguageLine {
    /// `language_lines` 的全部覆盖项，已按语言展开。
    ///
    /// 交给 [`crate::support::i18n::Overrides`]，由请求中间件挂到当前任务上。
    pub async fn override_lines() -> laravel::Result<Vec<OverrideLine>> {
        let rows: Vec<OverrideRow> = db::table("language_lines")
            .select(["group", "key", "text"])
            .get()
            .await?;

        let mut lines = Vec::new();
        for row in rows {
            let Some(raw) = row.text else { continue };
            for (locale, text) in translations(&raw) {
                // 非字符串值不是合法译文，跳过。
                if let Some(text) = text.as_str() {
                    lines.push(OverrideLine {
                        locale,
                        group: row.group.clone(),
                        key: row.key.clone(),
                        text: text.to_string(),
                    });
                }
            }
        }

        Ok(lines)
    }
}

impl LanguageLine {
    fn query() -> db::Builder {
        db::table("language_lines").select(COLUMNS)
    }

    pub async fn count() -> laravel::Result<i64> {
        Ok(db::table("language_lines").count().await? as i64)
    }

    /// 一页（新的在前，与 PHP `paginate(10)` 的顺序一致）。
    pub async fn page(limit: u64, offset: u64) -> laravel::Result<Vec<Self>> {
        Self::query()
            .order_by(col("id").desc())
            .limit(limit)
            .offset(offset)
            .get()
            .await
    }

    pub async fn find(id: i64) -> laravel::Result<Option<Self>> {
        Self::query().filter(col("id").eq(id)).first().await
    }

    pub async fn create(
        group: &str,
        key: &str,
        text: &str,
        now: DateTime,
    ) -> laravel::Result<()> {
        db::table("language_lines")
            .insert(db::values! {
                group: group.to_string(),
                key: key.to_string(),
                text: text.to_string(),
                created_at: now,
                updated_at: now,
            })
            .await?;

        Ok(())
    }

    pub async fn set_text(id: i64, text: &str, now: DateTime) -> laravel::Result<()> {
        db::table("language_lines")
            .filter(col("id").eq(id))
            .update(db::values! {
                text: text.to_string(),
                updated_at: now,
            })
            .await?;

        Ok(())
    }

    pub async fn delete(id: i64) -> laravel::Result<()> {
        db::table("language_lines")
            .filter(col("id").eq(id))
            .delete()
            .await?;

        Ok(())
    }
}

/// 把 `text` 列的 JSON 读成对象；非 JSON 的历史数据按单语言处理。
pub fn translations(raw: &str) -> serde_json::Map<String, serde_json::Value> {
    if raw.trim().is_empty() {
        return serde_json::Map::new();
    }

    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => {
            let mut map = serde_json::Map::new();
            map.insert("zh_CN".to_string(), serde_json::json!(raw));

            map
        }
    }
}

/// 在已有译文上覆盖某个语言（PHP `$line->setTranslation($locale, $text)`）。
pub fn merge_translation(raw: &str, locale: &str, text: &str) -> String {
    let mut map = translations(raw);
    map.insert(locale.to_string(), serde_json::json!(text));

    serde_json::Value::Object(map).to_string()
}

#[cfg(test)]
mod tests {
    use super::{merge_translation, translations};

    #[test]
    fn reads_json_translations() {
        let map = translations(r#"{"zh_CN":"你好","en":"hi"}"#);

        assert_eq!(map.len(), 2);
        assert_eq!(map["en"], "hi");
    }

    #[test]
    fn falls_back_for_plain_text() {
        let map = translations("纯文本");

        assert_eq!(map["zh_CN"], "纯文本");
    }

    #[test]
    fn merges_one_locale() {
        let merged = merge_translation(r#"{"zh_CN":"旧","en":"old"}"#, "en", "new");
        let map = translations(&merged);

        assert_eq!(map["zh_CN"], "旧");
        assert_eq!(map["en"], "new");
    }
}
