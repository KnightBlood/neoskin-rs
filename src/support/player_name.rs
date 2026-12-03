//! 角色名校验（对应 PHP `Player::validateName` 与 `player_name_rule` 选项）。

use crate::support::options;

/// PHP `/pattern/flags` 形式的正则是否匹配（供材质名等共用）。
pub fn php_pattern_matches(pattern: &str, value: &str) -> bool {
    custom_pattern_matches(pattern, value)
}

/// 校验角色名；通过时返回 `None`，失败时返回可直接展示的消息。
pub async fn validate_name(name: &str) -> laravel::Result<Option<String>> {
    if name.is_empty() {
        return Ok(Some("角色名 不能为空。".to_string()));
    }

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
        let message = match rule.as_str() {
            "cjk" => "角色名可使用拉丁字母、数字、下划线以及汉字（中日韩统一表意文字）。",
            "utf8" => "角色名必须是 UTF-8 字符串。",
            "custom" => "本站使用了自定义的角色名规则，详情请咨询站点管理员。",
            _ => "角色名只能包含拉丁字母、数字以及下划线。",
        };

        return Ok(Some(message.to_string()));
    }

    let length = name.chars().count() as i64;
    let min = options::int_or("player_name_length_min", 3).await?;
    let max = options::int_or("player_name_length_max", 16).await?;

    if length < min {
        return Ok(Some(format!("角色名 至少为 {min} 个字符。")));
    }
    if length > max {
        return Ok(Some(format!("角色名 不能大于 {max} 个字符。")));
    }

    Ok(None)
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
