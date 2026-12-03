//! `options` 表：`option_name`, `option_value`。

use laravel::db;

#[derive(Debug, Clone, db::FromRow)]
pub struct OptionItem {
    pub option_name: String,
    pub option_value: String,
}

impl OptionItem {
    pub async fn find(name: &str) -> laravel::Result<Option<Self>> {
        db::query!(
            "SELECT option_name, option_value FROM options WHERE option_name = {name} LIMIT 1"
        )
        .select_one_as()
        .await
    }
}
