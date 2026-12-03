//! 校验消息与 422 响应（与 Laravel `ValidationException` 的输出一致）。
//!
//! 文案来自 `resources/lang/<locale>/validation.yml`；`:attribute` 使用
//! `validation.attributes` 里的友好名称，其余占位符按 key/value 传入。

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::support::i18n;

/// `validation.<rule>`，并把 `:attribute` 换成友好名称。
pub fn message(locale: &str, rule: &str, field: &str, pairs: &[(&str, &str)]) -> String {
    let attribute = i18n::translate(locale, &format!("validation.attributes.{field}"), None);
    let attribute = if attribute == format!("validation.attributes.{field}") {
        field.to_string()
    } else {
        attribute
    };

    let mut params = Map::new();
    params.insert("attribute".to_string(), Value::String(attribute));
    for (key, value) in pairs {
        params.insert((*key).to_string(), Value::String((*value).to_string()));
    }

    i18n::translate(locale, &format!("validation.{rule}"), Some(&params))
}

pub fn required(locale: &str, field: &str) -> String {
    message(locale, "required", field, &[])
}

pub fn email(locale: &str, field: &str) -> String {
    message(locale, "email", field, &[])
}

pub fn unique(locale: &str, field: &str) -> String {
    message(locale, "unique", field, &[])
}

pub fn min_string(locale: &str, field: &str, min: usize) -> String {
    message(locale, "min.string", field, &[("min", &min.to_string())])
}

pub fn max_string(locale: &str, field: &str, max: usize) -> String {
    message(locale, "max.string", field, &[("max", &max.to_string())])
}

pub fn captcha(locale: &str, recaptcha: bool) -> String {
    if recaptcha {
        message(locale, "recaptcha", "captcha", &[])
    } else {
        message(locale, "captcha", "captcha", &[])
    }
}

/// 复刻 Laravel `required|min:N|max:M` 的字符串规则：空值只报 required。
pub fn password_message(
    locale: &str,
    field: &str,
    value: &str,
    min: usize,
    max: usize,
) -> Option<String> {
    let length = value.chars().count();

    if value.is_empty() {
        return Some(required(locale, field));
    }
    if length < min {
        return Some(min_string(locale, field, min));
    }
    if length > max {
        return Some(max_string(locale, field, max));
    }

    None
}

/// 生成 422：`{"message": "...", "errors": {"field": ["..."]}}`。
pub fn failed(errors: Map<String, Value>) -> Response {
    let mut fields: Vec<&String> = errors.keys().collect();
    fields.sort();

    let mut total = 0usize;
    let mut first = String::new();
    for field in &fields {
        if let Some(messages) = errors.get(*field).and_then(Value::as_array)
            && !messages.is_empty()
        {
            total += messages.len();
            if first.is_empty() {
                first = messages[0].as_str().unwrap_or_default().to_string();
            }
        }
    }

    if total > 1 {
        let plural = if total - 1 == 1 { "error" } else { "errors" };
        first = format!("{first} (and {} more {plural})", total - 1);
    }

    Json(json!({ "message": first, "errors": errors })).with_status(422)
}

/// 单字段失败的便捷构造。
pub fn one(field: &str, message: String) -> Response {
    let mut errors = Map::new();
    errors.insert(field.to_string(), json!([message]));

    failed(errors)
}

#[cfg(test)]
mod tests {
    use super::{message, password_message};

    #[test]
    fn renders_localized_required() {
        let text = message("zh_CN", "required", "email", &[]);
        assert!(text.contains("邮箱"), "{text}");
        assert!(!text.contains(":attribute"), "{text}");
    }

    #[test]
    fn password_rules_follow_laravel_order() {
        assert!(password_message("zh_CN", "password", "", 8, 32).is_some());
        let short = password_message("zh_CN", "password", "abc", 8, 32).unwrap();
        assert!(short.contains('8'), "{short}");
        assert!(password_message("zh_CN", "password", "abcdefgh", 8, 32).is_none());
    }
}
