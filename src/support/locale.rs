//! 语言选择（对应 `config/locales.php` 与 PHP 的 `DetectLocale` 中间件）。
//!
//! 解析顺序：`?lang=` → session → `Accept-Language` → `zh_CN`。
//! 与旧实现相比补齐了 `resources/lang` 下实际存在的 13 种语言。

use laravel::http::Request;
use laravel::session::Session;

/// (id, 名称, short_name)
pub const LOCALES: &[(&str, &str, &str)] = &[
    ("zh_CN", "中文 (简体)", "zh-CN"),
    ("zh_TW", "中文 (正體)", "zh-TW"),
    ("en", "English", "en"),
    ("de_DE", "Deutsch", "de"),
    ("es_ES", "Español", "es"),
    ("fr_FR", "Français", "fr"),
    ("it_IT", "Italiano", "it"),
    ("ja_JP", "日本語", "ja"),
    ("ko_KR", "한국어", "ko"),
    ("nl_NL", "Nederlands", "nl"),
    ("pt_PT", "Português", "pt"),
    ("ru_RU", "Русский язык", "ru"),
    ("el_GR", "Ελληνικά", "el"),
];

/// 只包含 locale id 的列表（供 bootstrap 契约使用）。
pub const SITE_LOCALES: &[&str] = &[
    "zh_CN", "zh_TW", "en", "de_DE", "es_ES", "fr_FR", "it_IT", "ja_JP", "ko_KR", "nl_NL", "pt_PT",
    "ru_RU", "el_GR",
];

pub fn is_supported(locale: &str) -> bool {
    LOCALES.iter().any(|(id, _, _)| *id == locale)
}

fn from_accept_language(value: &str) -> Option<String> {
    let tags: Vec<&str> = value
        .split(',')
        .filter_map(|part| {
            let tag = part.split(';').next()?.trim();
            (!tag.is_empty()).then_some(tag)
        })
        .collect();

    // 先匹配完整标签（如 `zh-TW` → `zh_TW`），再回退到语言前缀。
    for tag in &tags {
        let normalized = tag.replace('-', "_");
        if let Some((id, _, _)) = LOCALES.iter().find(|(id, _, _)| *id == normalized) {
            return Some((*id).to_string());
        }
    }

    for tag in &tags {
        let language = tag.split('-').next().unwrap_or("");
        if let Some((id, _, _)) = LOCALES
            .iter()
            .find(|(id, _, _)| id.split('_').next() == Some(language))
        {
            return Some((*id).to_string());
        }
    }

    None
}

/// 解析请求语言；`?lang=` 命中时写回 session（与 PHP 中间件一致）。
pub fn resolve(request: &Request, session: Option<&Session>) -> String {
    if let Some(query) = request.uri().query() {
        for pair in query.split('&') {
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            if name == "lang" && is_supported(value) {
                if let Some(session) = session {
                    session.put("locale", value);
                }

                return value.to_string();
            }
        }
    }

    if let Some(session) = session
        && let Some(locale) = session.get::<String>("locale")
        && is_supported(&locale)
    {
        return locale;
    }

    if let Some(header) = request.header("accept-language")
        && let Some(locale) = from_accept_language(header)
    {
        return locale;
    }

    "zh_CN".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_accept_language_variants() {
        assert_eq!(
            from_accept_language("en-US,en;q=0.9"),
            Some("en".to_string())
        );
        assert_eq!(
            from_accept_language("zh-TW;q=0.8"),
            Some("zh_TW".to_string())
        );
        assert_eq!(from_accept_language("xx-YY"), None);
    }

    #[test]
    fn supported_list_matches_lang_directories() {
        for locale in SITE_LOCALES {
            assert!(is_supported(locale), "{locale}");
        }
        assert!(!is_supported("ru"));
    }

    #[test]
    fn matches_language_prefix_when_region_is_unknown() {
        assert_eq!(
            from_accept_language("en-GB,en;q=0.9"),
            Some("en".to_string())
        );
        assert_eq!(
            from_accept_language("ru-RU,ru;q=0.8"),
            Some("ru_RU".to_string())
        );
        assert_eq!(
            from_accept_language("es-MX,es;q=0.8"),
            Some("es_ES".to_string())
        );
        assert_eq!(from_accept_language("ja-JP"), Some("ja_JP".to_string()));
    }

    #[test]
    fn ignores_unknown_languages() {
        assert_eq!(from_accept_language("xx-YY,zz;q=0.9"), None);
        assert_eq!(from_accept_language(""), None);
    }
}
