//! Основной текст страницы из сети: без меню, шапки, подвала, рекламы и форм.
//!
//! Корень — `article`, иначе `main`, иначе `[role=main]`, иначе блок `div`/`section`
//! с наибольшим текстом абзацев. Результат — Markdown-подобный текст: абзацы через
//! пустую строку, заголовки `## `, пункты списков `- `.

use ego_tree::NodeRef;
use scraper::{ElementRef, Html, Node, Selector};

/// Элементы, которые не дают текста.
const SKIP: &[&str] = &[
    "head", "script", "style", "noscript", "template", "svg", "iframe", "nav", "header", "footer",
    "aside", "form", "button", "input", "select", "textarea", "label", "canvas",
];

/// Блочные элементы: граница абзаца.
const BLOCK: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "main",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "ul",
    "ol",
    "pre",
    "blockquote",
    "table",
    "tr",
    "td",
    "th",
    "dl",
    "dt",
    "dd",
    "figure",
    "figcaption",
    "br",
    "hr",
];

/// Части `class`/`id` служебных блоков.
const NOISE: &[&str] = &[
    "cookie",
    "banner",
    "advert",
    "sidebar",
    "comment",
    "share",
    "social",
    "popup",
    "newsletter",
    "breadcrumb",
    "subscribe",
];

fn is_noise(el: &scraper::node::Element) -> bool {
    if SKIP.contains(&el.name()) {
        return true;
    }
    if el.attr("hidden").is_some() || el.attr("aria-hidden") == Some("true") {
        return true;
    }
    let role = el.attr("role").unwrap_or("");
    if matches!(
        role,
        "navigation" | "banner" | "contentinfo" | "complementary"
    ) {
        return true;
    }
    let marks = format!(
        "{} {}",
        el.attr("class").unwrap_or(""),
        el.attr("id").unwrap_or("")
    )
    .to_ascii_lowercase();
    NOISE.iter().any(|n| marks.contains(n))
}

/// Предел узлов документа: больше — разбор отклоняется.
pub const MAX_NODES: usize = 200_000;
/// Предел вложенности элементов.
pub const MAX_DEPTH: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum CleanError {
    #[error("страница слишком сложная для разбора")]
    TooComplex,
}

/// Как [`main_text`], но отклоняет документ больше [`MAX_NODES`] узлов или
/// глубже [`MAX_DEPTH`]: выбор корня иначе растёт как N × глубина.
pub fn main_text_checked(html: &str) -> Result<(Option<String>, String), CleanError> {
    let doc = Html::parse_document(html);
    let mut nodes = 0usize;
    let mut stack = vec![(doc.tree.root(), 0usize)];
    while let Some((node, depth)) = stack.pop() {
        nodes += 1;
        if nodes > MAX_NODES || depth > MAX_DEPTH {
            return Err(CleanError::TooComplex);
        }
        stack.extend(node.children().map(|c| (c, depth + 1)));
    }
    Ok(clean_doc(&doc, html))
}

/// Заголовок и основной текст страницы.
pub fn main_text(html: &str) -> (Option<String>, String) {
    clean_doc(&Html::parse_document(html), html)
}

fn clean_doc(doc: &Html, html: &str) -> (Option<String>, String) {
    let root = pick_root(doc);
    let h1 = root.and_then(|r| {
        r.select(&sel("h1"))
            .find(|h| !in_noise(h, r))
            .filter(|h| !squash(&h.text().collect::<String>()).is_empty())
    });
    let title = h1
        .map(|h| squash(&h.text().collect::<String>()))
        .or_else(|| crate::zim_reader::html_title(html));
    let Some(root) = root else {
        return (title, String::new());
    };
    let mut w = Walker {
        skip: h1.map(|h| h.id()),
        ..Walker::default()
    };
    w.walk(*root);
    w.flush();
    (title, w.finish())
}

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}

/// Есть ли служебный предок между элементом и корнем (включая сам элемент).
fn in_noise(el: &ElementRef<'_>, root: ElementRef<'_>) -> bool {
    let mut node = Some(**el);
    while let Some(n) = node {
        if n.id() == root.id() {
            return false;
        }
        if let Node::Element(e) = n.value() {
            if is_noise(e) {
                return true;
            }
        }
        node = n.parent();
    }
    false
}

fn pick_root(doc: &Html) -> Option<ElementRef<'_>> {
    for s in ["article", "main", "[role=main]"] {
        if let Some(el) = doc.select(&sel(s)).next() {
            return Some(el);
        }
    }
    let body = doc.select(&sel("body")).next()?;
    let p = sel("p");
    let mut best: Option<(usize, ElementRef<'_>)> = None;
    for el in body.select(&sel("div, section")) {
        if in_noise(&el, body) {
            continue;
        }
        let score: usize = el
            .select(&p)
            .filter(|x| !in_noise(x, el))
            .map(|x| x.text().map(str::len).sum::<usize>())
            .sum();
        // Равный счёт — более глубокий блок (позже в порядке документа).
        if score > 0 && best.is_none_or(|(b, _)| score >= b) {
            best = Some((score, el));
        }
    }
    Some(best.map(|(_, el)| el).unwrap_or(body))
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Para,
    Heading,
    Item,
}

#[derive(Default)]
struct Walker {
    /// Элемент, который не выводится (заголовок страницы).
    skip: Option<ego_tree::NodeId>,
    out: Vec<(Kind, String)>,
    current: String,
    kind: Option<Kind>,
}

enum Step<'a> {
    Visit(NodeRef<'a, Node>),
    End(Option<Kind>),
}

impl Walker {
    fn walk(&mut self, root: NodeRef<'_, Node>) {
        let mut stack: Vec<Step<'_>> = root.children().rev().map(Step::Visit).collect();
        while let Some(step) = stack.pop() {
            let node = match step {
                Step::End(outer) => {
                    self.flush();
                    self.kind = outer;
                    continue;
                }
                Step::Visit(n) => n,
            };
            if Some(node.id()) == self.skip {
                continue;
            }
            match node.value() {
                Node::Text(t) => self.current.push_str(t),
                Node::Element(el) => {
                    if is_noise(el) {
                        continue;
                    }
                    let name = el.name();
                    if BLOCK.contains(&name) {
                        self.flush();
                        stack.push(Step::End(self.kind));
                        match name {
                            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                                self.kind = Some(Kind::Heading)
                            }
                            "li" => self.kind = Some(Kind::Item),
                            _ => {}
                        }
                    }
                    stack.extend(node.children().rev().map(Step::Visit));
                }
                _ => {}
            }
        }
    }

    fn flush(&mut self) {
        let text = squash(&self.current);
        self.current.clear();
        if !text.is_empty() {
            self.out.push((self.kind.unwrap_or(Kind::Para), text));
        }
    }

    fn finish(self) -> String {
        let mut s = String::new();
        let mut prev: Option<Kind> = None;
        for (kind, text) in self.out {
            if let Some(p) = prev {
                s.push_str(if p == Kind::Item && kind == Kind::Item {
                    "\n"
                } else {
                    "\n\n"
                });
            }
            match kind {
                Kind::Heading => s.push_str("## "),
                Kind::Item => s.push_str("- "),
                Kind::Para => {}
            }
            s.push_str(&text);
            prev = Some(kind);
        }
        s
    }
}
