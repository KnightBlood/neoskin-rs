//! 角色名校验（对应 PHP `Rules\PlayerName` 与 `player_name_rule` 选项）。

use crate::support::{i18n, options};

/// PHP `/pattern/flags` 形式的正则是否匹配（供材质名等共用）。
pub fn php_pattern_matches(pattern: &str, value: &str) -> bool {
    custom_pattern_matches(pattern, value)
}

/// `Rules\PlayerName` 的规则判定：按 `player_name_rule` 选项选择
/// official / cjk / utf8 / custom 正则；通过返回 `None`，失败返回可直接展示的
/// 消息（`user.player.player-name-rule.<rule>`）。required 与 min/max 长度由
/// 框架校验规则负责，这里不再检查。
pub async fn validate_name(locale: &str, name: &str) -> laravel::Result<Option<String>> {
    let rule = options::value("player_name_rule").await?;
    let rule = if rule.is_empty() {
        "official".to_string()
    } else {
        rule
    };

    let allowed = match rule.as_str() {
        "official" => name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_'),
        "cjk" => name.chars().all(|character| {
            character.is_ascii_alphanumeric()
                || character == '_'
                || character == '§'
                || ('\u{4e00}'..='\u{9fff}').contains(&character)
        }),
        "utf8" => !name.chars().any(char::is_whitespace),
        "custom" => {
            let pattern = options::value("custom_player_name_regexp").await?;
            custom_pattern_matches(&pattern, name)
        }
        _ => true,
    };

    if !allowed {
        let message = i18n::translate(
            locale,
            &format!("user.player.player-name-rule.{rule}"),
            None,
        );
        return Ok(Some(message));
    }

    Ok(None)
}

/// `player_name_length_min` 选项（默认 3，与 PHP 一致）。
pub async fn min_length() -> laravel::Result<i64> {
    options::int_or("player_name_length_min", 3).await
}

/// `player_name_length_max` 选项（默认 16，与 PHP 一致）。
pub async fn max_length() -> laravel::Result<i64> {
    options::int_or("player_name_length_max", 16).await
}

/// 把 PHP 的 `/pattern/flags` 转成 Rust `regex` 并匹配。
pub(crate) fn custom_pattern_matches(pattern: &str, name: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return true;
    }

    let (body, flags) = if pattern.starts_with('/')
        && let Some(end) = pattern.rfind('/')
        && end > 0
    {
        (&pattern[1..end], &pattern[end + 1..])
    } else {
        (pattern, "")
    };

    let mut builder = regex::RegexBuilder::new(body);
    builder
        .case_insensitive(flags.contains('i'))
        .dot_matches_new_line(flags.contains('s'))
        .multi_line(flags.contains('m'));

    builder
        .build()
        .map(|regex| regex.is_match(name))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::custom_pattern_matches;

    #[test]
    fn understands_php_pattern_flags() {
        assert!(custom_pattern_matches("/^[a-z]+$/i", "Steve"));
        assert!(!custom_pattern_matches("/^[a-z]+$/", "Steve"));
        assert!(custom_pattern_matches("", "anything"));
        assert!(!custom_pattern_matches("/(unclosed/", "x"));
    }
}
