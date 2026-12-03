//! 站内信正文渲染：PHP `CommunicationRenderer` 的最小等价物。
//!
//! 用 pulldown-cmark 把 Markdown（含 GFM 表格/删除线/任务列表）转成 HTML。
//! 与 PHP 的差异在于安全策略更严格：PHP 先渲染再消毒 HTML，这里直接把原始
//! HTML 当普通文本转义，并只放行 `http` / `https` / `mailto` 与相对链接。

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, html};

/// 允许出现在 `href` 里的协议（空表示相对路径或锚点）。
fn safe_url(url: &str) -> bool {
    match url.split_once(':') {
        None => true,
        Some((scheme, _)) => matches!(
            scheme.trim().to_ascii_lowercase().as_str(),
            "http" | "https" | "mailto"
        ),
    }
}

/// Markdown → HTML。空输入返回空串（PHP 同样如此）。
pub fn render(source: &str) -> String {
    if source.trim().is_empty() {
        return String::new();
    }

    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);

    let parser = Parser::new_ext(source, options).map(|event| match event {
        // 原文里的 HTML 一律转义，避免管理员误粘贴的脚本被执行。
        Event::Html(text) | Event::InlineHtml(text) => Event::Text(text),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            let dest = if safe_url(&dest_url) {
                dest_url
            } else {
                CowStr::Borrowed("#")
            };
            Event::Start(Tag::Link {
                link_type,
                dest_url: dest,
                title,
                id,
            })
        }
        other => other,
    });

    let mut out = String::new();
    html::push_html(&mut out, parser);

    out
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn renders_paragraphs_and_emphasis() {
        let text = render("hello **world**");
        assert!(text.contains("<strong>world</strong>"), "{text}");
        assert!(text.starts_with("<p>"), "{text}");
    }

    #[test]
    fn escapes_raw_html() {
        let text = render("<script>alert(1)</script>");
        assert!(!text.contains("<script>"), "{text}");
        assert!(text.contains("&lt;script&gt;"), "{text}");
    }

    #[test]
    fn drops_dangerous_link_schemes() {
        let text = render("[x](javascript:alert(1))");
        assert!(!text.contains("javascript:"), "{text}");
        let text = render("[ok](https://example.com)");
        assert!(text.contains("https://example.com"), "{text}");
    }
}
