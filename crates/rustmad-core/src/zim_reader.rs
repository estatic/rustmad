//! Чтение статей из ZIM (крейт `zim`, чистый Rust) и перевод HTML в текст.

use scraper::{Html, Node};
use std::path::{Path, PathBuf};
use zim::{DirectoryEntry, MimeType, Target, Zim};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Article {
    /// Индекс записи в ZIM (по URL).
    pub id: u32,
    pub title: String,
    pub url: String,
    pub text: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ZimError {
    #[error("cannot open ZIM {path}: {msg}")]
    Open { path: PathBuf, msg: String },
    #[error("cannot read ZIM {path}: {msg}")]
    Read { path: PathBuf, msg: String },
}

/// Статьи больше этого размера пропускаются (пустой текст): защита памяти.
pub const DEFAULT_MAX_ARTICLE_BYTES: usize = 8 * 1024 * 1024;

pub struct ZimReader {
    zim: Zim,
    path: PathBuf,
    max_article_bytes: usize,
}

impl ZimReader {
    pub fn open(path: &Path) -> Result<Self, ZimError> {
        let zim = Zim::new(path).map_err(|e| ZimError::Open {
            path: path.to_path_buf(),
            msg: e.to_string(),
        })?;
        Ok(Self {
            zim,
            path: path.to_path_buf(),
            max_article_bytes: DEFAULT_MAX_ARTICLE_BYTES,
        })
    }

    pub fn with_max_article_bytes(mut self, max: usize) -> Self {
        self.max_article_bytes = max;
        self
    }

    /// UUID архива: стабильный идентификатор источника.
    pub fn uuid(&self) -> String {
        self.zim.header.uuid.to_string()
    }

    /// Текстовое поле метаданных (`Name`, `Title`, `Language`…). Нет поля или ошибка чтения — `None`.
    pub fn metadata(&self, key: &str) -> Option<String> {
        let content = self.zim.metadata(key).ok()??;
        let text = content.to_vec().ok()?;
        let text = String::from_utf8_lossy(&text).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// Индексы статей (HTML, без редиректов) в порядке заголовков.
    pub fn article_ids(&self) -> Result<Vec<u32>, ZimError> {
        let listed = match self
            .zim
            .article_list_by_title()
            .map_err(|e| self.read_err(e))?
        {
            Some(listing) => listing.to_vec().map_err(|e| self.read_err(e))?,
            None => (0..self.zim.header.article_count).collect(),
        };
        let mut ids = Vec::with_capacity(listed.len());
        for id in listed {
            let entry = self.entry(id)?;
            if is_html_article(&entry) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Title, URL and raw HTML of an article (empty HTML above the size limit).
    pub fn article_html(&self, id: u32) -> Result<(String, String, String), ZimError> {
        let a = self.article_raw(id)?;
        Ok((a.0, a.1, String::from_utf8_lossy(&a.2).into_owned()))
    }

    fn article_raw(&self, id: u32) -> Result<(String, String, Vec<u8>), ZimError> {
        let entry = self.entry(id)?;
        let html = match self
            .zim
            .entry_content(&entry)
            .map_err(|e| self.read_err(e))?
        {
            Some(content)
                if content.len().map_err(|e| self.read_err(e))? > self.max_article_bytes =>
            {
                Vec::new()
            }
            Some(content) => content.to_vec().map_err(|e| self.read_err(e))?,
            None => Vec::new(),
        };
        let title = if entry.title.is_empty() {
            entry.url.clone()
        } else {
            entry.title.clone()
        };
        Ok((title, entry.url, html))
    }

    pub fn article(&self, id: u32) -> Result<Article, ZimError> {
        let (title, url, html) = self.article_raw(id)?;
        Ok(Article {
            id,
            title,
            url,
            text: article_text(&String::from_utf8_lossy(&html)),
        })
    }

    fn entry(&self, id: u32) -> Result<DirectoryEntry, ZimError> {
        self.zim.get_by_url_index(id).map_err(|e| self.read_err(e))
    }

    fn read_err(&self, e: zim::Error) -> ZimError {
        ZimError::Read {
            path: self.path.clone(),
            msg: e.to_string(),
        }
    }
}

fn is_html_article(entry: &DirectoryEntry) -> bool {
    !matches!(entry.target, Some(Target::Redirect(_)))
        && matches!(&entry.mime_type, MimeType::Type(m) if m.starts_with("text/html"))
}

const SKIP: &[&str] = &["head", "script", "style", "noscript", "template", "svg"];
const BLOCK: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "table",
    "tr",
    "td",
    "th",
    "caption",
    "br",
    "hr",
    "section",
    "article",
    "header",
    "footer",
    "nav",
    "aside",
    "blockquote",
    "pre",
    "figure",
    "figcaption",
    "main",
    "body",
];

/// Служебный элемент Википедии/ZIM (инфобокс, навигация, сноски, editsection, скрытое):
/// его содержимое не попадает в текст статьи. Определяется по id, стилю и классу.
fn is_cruft(el: &scraper::node::Element) -> bool {
    // Навигация и врезки — не текст статьи (M1).
    if matches!(el.name(), "nav" | "aside") {
        return true;
    }
    if let Some(id) = el.attr("id") {
        if matches!(
            id,
            "toc" | "catlinks" | "mw-navigation" | "siteSub" | "footer" | "mw-fr-revisiontag"
        ) {
            return true;
        }
    }
    if let Some(style) = el.attr("style") {
        let s: String = style.chars().filter(|c| !c.is_whitespace()).collect();
        let s = s.to_ascii_lowercase();
        if s.contains("display:none") || s.contains("visibility:hidden") {
            return true;
        }
    }
    el.attr("class")
        .is_some_and(|c| c.split_whitespace().any(is_cruft_class))
}

/// Класс служебного блока. Точные имена + префиксы (`mbox-`, `ambox`, `navbox-`).
fn is_cruft_class(c: &str) -> bool {
    const EXACT: &[&str] = &[
        "infobox",
        // Таблица данных: каждая ячейка стала бы своим абзацем без смысла (M1).
        "wikitable",
        "navbox",
        "vertical-navbox",
        "metadata",
        "mw-editsection",
        "reference",
        "references",
        "reflist",
        "noprint",
        "hatnote",
        "navbar",
        "sistersitebox",
        "toc",
        "thumbcaption",
        "noexcerpt",
        "mw-empty-elt",
        "mw-jump-link",
        "navigation-not-searchable",
        "catlinks",
    ];
    EXACT.contains(&c)
        || c.starts_with("mbox")
        || c.starts_with("ambox")
        || c.starts_with("navbox-")
}

/// Текст из HTML: без `head`/`script`/`style`, служебных блоков (инфобоксы,
/// навигация, сноски, editsection, скрытое) и `htdig_noindex`;
/// блочные элементы разделены пустой строкой; пробелы схлопнуты.
/// Текст статьи для индекса. Заглушка-перенаправление — пустой текст (не индексируется).
pub fn article_text(html: &str) -> String {
    if meta_refresh_target(html).is_some() {
        return String::new();
    }
    html_to_text(html)
}

/// Цель заглушки-перенаправления `<meta http-equiv="refresh" content="0;URL='./X#y'">`.
/// Только статья той же книги (`./X` или `X`): без схемы, абсолютного пути, `..` и `/`.
/// Возвращает декодированный путь без якоря.
pub fn meta_refresh_target(html: &str) -> Option<String> {
    // Дешёвая проверка до разбора: обычные статьи не трогаем.
    if !html.to_ascii_lowercase().contains("http-equiv") {
        return None;
    }
    let doc = Html::parse_document(html);
    let sel = scraper::Selector::parse("meta[http-equiv][content]").ok()?;
    let content = doc.select(&sel).find_map(|m| {
        let v = m.value();
        v.attr("http-equiv")
            .filter(|h| h.eq_ignore_ascii_case("refresh"))
            .and(v.attr("content"))
    })?;
    let (_, rest) = content.split_once(';')?;
    let rest = rest.trim();
    let url = rest
        .get(..4)
        .filter(|p| p.eq_ignore_ascii_case("url="))
        .map(|_| &rest[4..])?
        .trim()
        .trim_matches(|c| c == '\'' || c == '"');
    let url = url.split(['#', '?']).next().unwrap_or("");
    let url = url.strip_prefix("./").unwrap_or(url);
    if url.is_empty() || url.contains(':') || url.contains('/') || url.contains("..") {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(url)
        .decode_utf8()
        .ok()?;
    (!decoded.is_empty() && !decoded.contains('/')).then(|| decoded.into_owned())
}

/// Текст статьи для перевода: заголовки разделов — строки `## …` (уровень 2–6;
/// `h1` тоже `##`), абзацы через пустую строку. Заглушка-перенаправление — пустой текст.
pub fn article_markdown(html: &str) -> String {
    if meta_refresh_target(html).is_some() {
        return String::new();
    }
    html_to_blocks(html)
        .into_iter()
        .map(|b| match b {
            Block::Heading(level, t) => format!("{} {t}", "#".repeat(level.clamp(2, 6).into())),
            Block::Para(t) => t,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn html_to_text(html: &str) -> String {
    html_to_blocks(html)
        .into_iter()
        .map(Block::into_text)
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Блок чистого текста статьи: заголовок (уровень 1–6) или абзац.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading(u8, String),
    Para(String),
}

impl Block {
    pub fn text(&self) -> &str {
        match self {
            Block::Heading(_, t) | Block::Para(t) => t,
        }
    }

    fn into_text(self) -> String {
        match self {
            Block::Heading(_, t) | Block::Para(t) => t,
        }
    }
}

/// Чистые блоки статьи (те же правила отбора, что у [`html_to_text`]) с уровнями заголовков.
pub fn html_to_blocks(html: &str) -> Vec<Block> {
    let doc = Html::parse_document(html);
    let mut walker = TextWalker::default();
    walker.walk(doc.tree.root());
    walker.flush();
    walker.blocks
}

/// Текст `<title>` документа, пробелы схлопнуты. Пустой или нет — `None`.
pub fn html_title(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let sel = scraper::Selector::parse("title").expect("static selector");
    let title = doc
        .select(&sel)
        .next()?
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

#[derive(Default)]
struct TextWalker {
    blocks: Vec<Block>,
    current: String,
    noindex: bool,
    /// Уровень заголовка, внутри которого идёт обход.
    heading: Option<u8>,
}

enum Step<'a> {
    Visit(ego_tree::NodeRef<'a, Node>),
    /// Конец блочного элемента; восстановить уровень заголовка снаружи.
    EndBlock(Option<u8>),
}

fn heading_level(name: &str) -> Option<u8> {
    match name {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

impl TextWalker {
    /// Обход в порядке документа на явном стеке: глубина HTML не ограничена стеком потока.
    fn walk(&mut self, root: ego_tree::NodeRef<'_, Node>) {
        let mut stack: Vec<Step<'_>> = root.children().rev().map(Step::Visit).collect();
        while let Some(step) = stack.pop() {
            let node = match step {
                Step::EndBlock(outer) => {
                    self.flush();
                    self.heading = outer;
                    continue;
                }
                Step::Visit(node) => node,
            };
            match node.value() {
                Node::Comment(c) => match c.trim() {
                    "htdig_noindex" => self.noindex = true,
                    "/htdig_noindex" => self.noindex = false,
                    _ => {}
                },
                Node::Text(t) if !self.noindex => self.current.push_str(t),
                Node::Element(el) => {
                    let name = el.name();
                    if SKIP.contains(&name) || is_cruft(el) {
                        continue;
                    }
                    if BLOCK.contains(&name) {
                        self.flush();
                        stack.push(Step::EndBlock(self.heading));
                        if let Some(level) = heading_level(name) {
                            self.heading = Some(level);
                        }
                    }
                    stack.extend(node.children().rev().map(Step::Visit));
                }
                _ => {}
            }
        }
    }

    fn flush(&mut self) {
        let text = self
            .current
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !text.is_empty() {
            self.blocks.push(match self.heading {
                Some(level) => Block::Heading(level, text),
                None => Block::Para(text),
            });
        }
        self.current.clear();
    }
}
