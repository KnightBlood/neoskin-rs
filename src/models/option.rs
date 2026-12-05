//! `options` 表：`option_name`, `option_value`。

use laravel::db::{self, col};

#[derive(Debug, Clone, db::FromRow)]
pub struct OptionItem {
    pub option_name: String,
    pub option_value: String,
}

impl OptionItem {
    pub async fn find(name: &str) -> laravel::Result<Option<Self>> {
        db::table("options")
            .select(["option_name", "option_value"])
            .filter(col("option_name").eq(name))
            .first()
            .await
    }
}
