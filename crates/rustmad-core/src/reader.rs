//! Читалка: чистая статья фрагментом HTML (заголовок, разделы, абзацы, ссылка на оригинал).
//! Текст статьи всегда экранируется: разметка источника в фрагмент не попадает.

use crate::zim_reader::{html_title, html_to_blocks, Block};

/// Фрагмент читалки из HTML статьи. `original` — ссылка «открыть оригинал» (путь API).
pub fn article_fragment(html: &str, original: &str) -> String {
    let blocks = html_to_blocks(html);
    let title = html_title(html).or_else(|| {
        blocks.iter().find_map(|b| match b {
            Block::Heading(1, t) => Some(t.clone()),
            _ => None,
        })
    });
    render_fragment(title.as_deref(), &blocks, original)
}

/// Разметка фрагмента. Первый `h1`, равный заголовку, не повторяется.
pub fn render_fragment(title: Option<&str>, blocks: &[Block], original: &str) -> String {
    let mut out = String::from("<article class=\"reader\">\n");
    if let Some(t) = title {
        out.push_str(&format!("<h1>{}</h1>\n", escape(t)));
    }
    let mut skipped_title = false;
    for block in blocks {
        match block {
            Block::Heading(1, t) if !skipped_title && Some(t.as_str()) == title => {
                skipped_title = true;
            }
            Block::Heading(level, t) => {
                // h1 внутри статьи понижается: на фрагмент один h1.
                let level = (*level).clamp(2, 6);
                out.push_str(&format!("<h{level}>{}</h{level}>\n", escape(t)));
            }
            Block::Para(t) => out.push_str(&format!("<p>{}</p>\n", escape(t))),
        }
    }
    out.push_str(&format!(
        "<p class=\"reader-source\"><a href=\"{}\" target=\"_blank\" rel=\"noopener\">@@srv.t029@@</a></p>\n</article>\n",
        escape(original)
    ));
    out
}

/// Фрагмент читалки для перевода (E.1): язык в `lang`, абзацы, пометка машинного
/// перевода и ссылка на оригинал в читалке.
pub fn render_translation(t: &crate::translate::Translation) -> String {
    let mut out = format!(
        "<article class=\"reader\" lang=\"{}\">\n<h1>{}</h1>\n",
        escape(&t.lang),
        escape(&t.title)
    );
    for p in t.text.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
        match crate::translate::heading_line(p) {
            Some((level, h)) => out.push_str(&format!("<h{level}>{}</h{level}>\n", escape(h))),
            None => out.push_str(&format!("<p>{}</p>\n", escape(p))),
        }
    }
    out.push_str(&format!(
        "<p class=\"reader-note\">@@srv.t030@@{}).",
        escape(&t.model)
    ));
    if let Some(href) = crate::translate::source_href(&t.source) {
        out.push_str(&format!(
            " <a href=\"{}\" data-reader>@@srv.t031@@</a>",
            escape(&href)
        ));
    }
    out.push_str("</p>\n</article>\n");
    out
}

/// Фрагмент читалки для загруженного документа (v3 G.2): заголовок и абзацы.
pub fn render_document(title: &str, text: &str) -> String {
    let mut out = format!("<article class=\"reader\">\n<h1>{}</h1>\n", escape(title));
    for p in text.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
        out.push_str(&format!("<p>{}</p>\n", escape(p)));
    }
    out.push_str("</article>\n");
    out
}

/// Экранирование текста и значений атрибутов HTML.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}
