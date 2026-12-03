//! 公告/站内信的正文渲染（PHP `CommunicationRenderer`）。
//!
//! `editor = source` 时整段走 Markdown；`editor = blocks` 时逐块渲染：
//! `text`、`heading`、`alert`、`collapse`、`divider`。
//!
//! 与 PHP 的差异：原始 HTML 一律转义（见 `support::markdown`），因此不需要
//! `DOMDocument` 那一步消毒；`importBlocks` 也不再解析 HTML，而是直接在
//! Markdown 事件流上切块——Markdown 本来就表达不出 alert/collapse，
//! 导入结果只会是 text / heading / divider，与编辑器能力一致。

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};
use serde_json::{Value, json};

use crate::support::markdown;

/// 合法的色调（Bootstrap 4 的语义色）。
pub const TONES: [&str; 6] = [
    "info",
    "success",
    "warning",
    "danger",
    "primary",
    "secondary",
];

/// 单块数量上限（PHP `blocks|max:80`）。
pub const MAX_BLOCKS: usize = 80;

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }

    out
}

/// 渲染一组块（PHP `CommunicationRenderer::render()` 的 `blocks` 分支）。
pub fn render_blocks(blocks: &Value) -> String {
    let Some(blocks) = blocks.as_array() else {
        return String::new();
    };

    let mut out = String::new();
    for (index, block) in blocks.iter().enumerate() {
        let text = markdown::render(block.get("content").and_then(Value::as_str).unwrap_or(""));
        let title = escape_html(block.get("title").and_then(Value::as_str).unwrap_or(""));
        let tone = block
            .get("tone")
            .and_then(Value::as_str)
            .filter(|tone| TONES.contains(tone))
            .unwrap_or("info");

        match block.get("type").and_then(Value::as_str).unwrap_or("text") {
            "heading" => out.push_str(&format!("<h3>{title}</h3>")),
            "alert" => out.push_str(&format!(r#"<div class="alert alert-{tone}">{text}</div>"#)),
            "collapse" => {
                let expanded = block
                    .get("expanded")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let show = if expanded { " show" } else { "" };
                let aria = if expanded { "true" } else { "false" };
                out.push_str(&format!(
                    r##"<div class="card card-outline card-{tone}"><div class="card-header"><button type="button" class="btn btn-link text-left p-0" data-toggle="collapse" data-target="#block-{index}" aria-expanded="{aria}">{title}</button></div><div id="block-{index}" class="card-body collapse{show}">{text}</div></div>"##
                ));
            }
            "divider" => out.push_str("<hr>"),
            _ => out.push_str(&text),
        }
    }

    out
}

/// 按通信记录渲染正文：`editor` 决定走 Markdown 还是块模板。
pub fn render(editor: &str, source: Option<&str>, blocks: Option<&str>) -> String {
    if editor == "source" {
        return markdown::render(source.unwrap_or(""));
    }

    let blocks = blocks
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .unwrap_or(Value::Null);

    render_blocks(&blocks)
}

fn options() -> Options {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);

    options
}

/// PHP `CommunicationRenderer::importBlocks()`：把 Markdown 源切成块。
///
/// 只切块、不改写内容：每个 `text` 块仍是可再次渲染的 HTML 片段，
/// 标题取纯文本（前端标题框里再编辑）。
pub fn import_blocks(source: &str) -> Vec<Value> {
    let mut blocks: Vec<Value> = Vec::new();
    let mut group: Vec<Event> = Vec::new();
    let mut depth = 0usize;
    // 正在收集文本的标题（`Some` 时其余事件都让位）。
    let mut heading: Option<String> = None;

    for event in Parser::new_ext(source, options()) {
        if let Some(title) = heading.as_mut() {
            match &event {
                Event::Text(value) => title.push_str(value),
                Event::End(TagEnd::Heading(_)) => {
                    if blocks.len() < MAX_BLOCKS && !title.trim().is_empty() {
                        blocks.push(json!({ "type": "heading", "title": title.trim() }));
                    }
                    heading = None;
                }
                _ => {}
            }
            continue;
        }

        match &event {
            Event::Start(Tag::Heading { .. }) if depth == 0 && blocks.len() < MAX_BLOCKS => {
                push_text_block(&mut blocks, &mut group);
                heading = Some(String::new());
            }
            Event::Rule if depth == 0 && blocks.len() < MAX_BLOCKS => {
                push_text_block(&mut blocks, &mut group);
                blocks.push(json!({ "type": "divider" }));
            }
            Event::Start(_) => {
                depth += 1;
                group.push(event);
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                group.push(event);
            }
            _ => group.push(event),
        }
    }

    push_text_block(&mut blocks, &mut group);

    blocks
}

fn push_text_block(blocks: &mut Vec<Value>, group: &mut Vec<Event<'_>>) {
    if group.is_empty() || blocks.len() >= MAX_BLOCKS {
        group.clear();

        return;
    }

    let mut html = String::new();
    html::push_html(&mut html, group.drain(..));
    if !html.trim().is_empty() {
        blocks.push(json!({ "type": "text", "content": html }));
    }
}

#[cfg(test)]
mod tests {
    use super::{import_blocks, render, render_blocks};

    #[test]
    fn renders_source_with_markdown() {
        let html = render("source", Some("**粗体**"), None);
        assert!(html.contains("<strong>粗体</strong>"), "{html}");
    }

    #[test]
    fn renders_blocks_with_tones() {
        let blocks = serde_json::json!([
            { "type": "heading", "title": "标题" },
            { "type": "alert", "content": "*注意*", "tone": "danger" },
            { "type": "divider" },
        ]);
        let html = render_blocks(&blocks);

        assert!(html.contains("<h3>标题</h3>"), "{html}");
        assert!(html.contains(r#"class="alert alert-danger""#), "{html}");
        assert!(html.contains("<em>注意</em>"), "{html}");
        assert!(html.contains("<hr>"), "{html}");
    }

    #[test]
    fn unknown_tone_falls_back_to_info() {
        let blocks = serde_json::json!([{ "type": "alert", "content": "x", "tone": "purple" }]);

        assert!(render_blocks(&blocks).contains("alert-info"));
    }

    #[test]
    fn imports_markdown_into_blocks() {
        let blocks = import_blocks("# 标题\n\n第一段\n\n---\n\n## 小标题\n\n- a\n- b\n");
        let types: Vec<&str> = blocks
            .iter()
            .map(|block| block["type"].as_str().unwrap_or_default())
            .collect();

        assert_eq!(
            types,
            ["heading", "text", "divider", "heading", "text"],
            "{blocks:?}"
        );
        assert_eq!(blocks[0]["title"], "标题");
        assert!(blocks[1]["content"].as_str().unwrap().contains("第一段"));
        assert_eq!(blocks[3]["title"], "小标题");
        assert!(blocks[4]["content"].as_str().unwrap().contains("<li>"));
    }

    #[test]
    fn empty_source_imports_nothing() {
        assert!(import_blocks("   \n\n").is_empty());
    }
}
