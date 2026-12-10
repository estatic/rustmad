//! HTML-страницы UI (без Node). Тема подключается ссылкой `/theme.css`.

use crate::http::AppState;
use crate::search::{SearchError, SearchHit, DEFAULT_COLLECTION, DEFAULT_TOP_K};
use axum::extract::{Query, State};
use axum::response::Html;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Deserialize;
use std::collections::HashMap;

/// Сегмент пути статьи для href: кодируем всё, кроме незарезервированных символов.
const PATH_SEG: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Deserialize)]
pub struct UiSearchParams {
    pub q: Option<String>,
}

/// Главная страница: форма поиска и результаты (если задан `q`).
pub async fn search_page(
    State(state): State<AppState>,
    Query(p): Query<UiSearchParams>,
) -> Html<String> {
    let q = p.q.unwrap_or_default();
    let results = if q.trim().is_empty() {
        String::new()
    } else {
        match state
            .search()
            .search(q.trim(), DEFAULT_TOP_K, DEFAULT_COLLECTION)
            .await
        {
            Ok(hits) => render_hits(&hits, &library_book_map(&state).await),
            Err(e) => format!("<p class=\"error\">{}</p>", esc(&search_error(&e))),
        }
    };
    let body = format!(
        concat!(
            "{header}",
            "<div class=\"split\">\n",
            "<section class=\"chat\" aria-label=\"@@ui.t001@@\"{ops_open}>\n",
            "<div class=\"sessions\">\n",
            "  <button type=\"button\" id=\"session-new\">@@ui.t002@@</button>\n",
            "  <ol id=\"session-list\" class=\"session-list\" aria-label=\"@@ui.t003@@\"></ol>\n",
            "</div>\n",
            "<div id=\"chat-log\" class=\"chat-log\" aria-live=\"polite\"></div>\n",
            "<form id=\"chat-form\" class=\"chat-form\">\n",
            "  <select id=\"chat-agent\" class=\"chat-agent\" aria-label=\"@@ui.t089@@\" ",
            "title=\"@@ui.t092@@\">",
            "<option value=\"assistant\">@@ui.t090@@</option>",
            "<option value=\"navigator\">@@ui.t091@@</option></select>\n",
            "  <span class=\"prompt\" aria-hidden=\"true\"></span>\n",
            "  <input type=\"text\" name=\"message\" class=\"term-input\" maxlength=\"4000\" ",
            "placeholder=\"@@ui.t004@@\" aria-label=\"@@ui.t004@@\" ",
            "autocomplete=\"off\" required autofocus>\n",
            "  <button type=\"submit\" class=\"term-submit\">@@ui.t005@@</button>\n",
            "</form>\n",
            "<noscript><p>@@ui.t006@@</p></noscript>\n",
            "</section>\n",
            "<aside class=\"results-pane\" aria-label=\"@@ui.t007@@\">\n",
            "<details class=\"search-tool\"{open}>\n",
            "<summary>@@ui.t008@@</summary>\n",
            "<form method=\"get\" action=\"/\" role=\"search\">\n",
            "  <input type=\"search\" name=\"q\" value=\"{q}\" ",
            "placeholder=\"@@ui.t009@@\" aria-label=\"@@ui.t010@@\">\n",
            "  <button type=\"submit\" accesskey=\"s\">@@ui.t011@@</button>\n",
            "</form>\n",
            "<main>{results}</main>\n",
            "</details>\n",
            "<div id=\"sources-log\" class=\"sources-log\" aria-live=\"polite\" ",
            "aria-label=\"@@ui.t012@@\"></div>\n",
            "</aside>\n",
            "</div>\n",
        ),
        header = header("@@ui.t013@@", None, &component_items(&state)),
        open = if q.trim().is_empty() { "" } else { " open" },
        // Открытые операции UI: окно импорта из сети пишет без токена.
        ops_open = if state.open_ops() {
            " data-ops-open=\"1\""
        } else {
            ""
        },
        q = esc(&q),
        results = results
    );
    Html(page("@@ui.t014@@", &body))
}

/// Меню (C.2, v3): у каждого пункта своя страница и клавиша (`accesskey`); «s» занята
/// кнопкой поиска. Текущая страница выделена (`aria-current="page"`).
const MENU_ITEMS: [(&str, &str, &str); 6] = [
    ("/ui/ops", "o", "@@ui.t015@@"),
    ("/ui/files", "f", "@@ui.t016@@"),
    ("/ui/library", "l", "@@ui.t017@@"),
    ("/ui/catalog", "w", "@@ui.t018@@"),
    ("/ui/settings", "n", "@@ui.t019@@"),
    ("/ui/status", "t", "@@ui.t020@@"),
];

/// Клавиши ядра: пункты меню и кнопка поиска («s»). Компонент их не получает.
const CORE_KEYS: [char; 7] = ['o', 'f', 'l', 'w', 'n', 't', 's'];

/// Пункт меню компонента (спека компонентов §7).
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentItem {
    /// `/c/<id><path>`.
    pub href: String,
    pub label: String,
    /// `None` — клавиши нет или она занята ядром или более ранним компонентом.
    pub key: Option<char>,
    /// `false` — статус `offline` или неизвестен: пункт помечен «недоступно».
    pub online: bool,
}

/// Пункты меню компонентов: по `order`, затем по `id`. Клавиша, занятая ядром или
/// более ранним пунктом, снимается; запись в журнал — один раз на пару (id, клавиша).
pub fn component_items(state: &AppState) -> Vec<ComponentItem> {
    use crate::components::registry::Status;
    use std::collections::HashSet;
    use std::sync::Mutex;
    static LOGGED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let Some(c) = state.components() else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for e in c.registry.list() {
        let Some(m) = &e.manifest else { continue };
        for item in &m.menu {
            all.push((
                item.order,
                e.id.clone(),
                item.clone(),
                e.status == Status::Online,
            ));
        }
    }
    // Устойчивая сортировка: порядок пунктов внутри компонента сохраняется.
    all.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut taken: HashSet<char> = CORE_KEYS.into_iter().collect();
    all.into_iter()
        .map(|(_, id, item, online)| {
            let key = item.key.and_then(|k| {
                let k = k.to_ascii_lowercase();
                if taken.insert(k) {
                    return Some(k);
                }
                let mut logged = LOGGED.lock().unwrap_or_else(|p| p.into_inner());
                if logged
                    .get_or_insert_with(HashSet::new)
                    .insert(format!("{id}:{k}"))
                {
                    eprintln!(
                        "rustmad-core: component {id}: menu key {k:?} is taken; item has no key"
                    );
                }
                None
            });
            ComponentItem {
                href: format!("/c/{id}{}", item.path),
                label: item.label,
                key,
                online,
            }
        })
        .collect()
}

fn menu(current: Option<&str>, items: &[ComponentItem]) -> String {
    let mut out = String::from("<nav class=\"menu\" aria-label=\"@@ui.t021@@\"><ul>");
    for (href, key, label) in MENU_ITEMS {
        let cur = if current == Some(href) {
            " aria-current=\"page\""
        } else {
            ""
        };
        out.push_str(&format!(
            "<li><a href=\"{href}\" accesskey=\"{key}\"{cur}>{label}</a></li>"
        ));
    }
    for i in items {
        let off = if i.online {
            ""
        } else {
            " class=\"menu-off\" title=\"@@ui.t022@@\""
        };
        let key = i
            .key
            .map(|k| format!(" accesskey=\"{}\"", esc(&k.to_string())))
            .unwrap_or_default();
        let cur = if current == Some(i.href.as_str()) {
            " aria-current=\"page\""
        } else {
            ""
        };
        out.push_str(&format!(
            "<li><a href=\"{}\"{off}{key}{cur}>{}</a></li>",
            esc(&i.href),
            esc(&i.label)
        ));
    }
    out.push_str("</ul></nav>\n");
    out
}

/// Шапка любой страницы: «rustmad · раздел» и меню (ядро + компоненты).
fn header(title: &str, current: Option<&str>, items: &[ComponentItem]) -> String {
    format!(
        "<header><h1><a href=\"/\">rustmad</a> · {}</h1>{}</header>\n",
        esc(title),
        menu(current, items)
    )
}

/// Страница компонента (`/c/<id>/…`): каркас ядра, шапка «rustmad · <title>», меню
/// и фрагмент HTML компонента внутри `<main>`.
pub fn component_page(
    items: &[ComponentItem],
    title: &str,
    current: &str,
    fragment: &str,
) -> String {
    let body = format!(
        "{}<main class=\"component\">\n{fragment}\n</main>\n",
        header(title, Some(current), items)
    );
    page(&format!("{title} — rustmad"), &body)
}

/// `GET /ui/ops` — страница управления. Публичная оболочка без данных:
/// данные и действия идут из `ops.js` в `/ops/*` с токеном операций.
pub async fn ops_page(State(state): State<AppState>) -> Html<String> {
    ops_shell(&state, "@@ui.t015@@", "/ui/ops", &["assistant", "pending"])
}

/// `/ui/files` (и прежний `/ui/index`): загрузка, список файлов, индексация книг.
pub async fn index_page(State(state): State<AppState>) -> Html<String> {
    ops_shell(&state, "@@ui.t016@@", "/ui/files", &["files", "index"])
}

pub async fn settings_page(State(state): State<AppState>) -> Html<String> {
    ops_shell(&state, "@@ui.t019@@", "/ui/settings", &["settings"])
}

pub async fn library_page(State(state): State<AppState>) -> Html<String> {
    ops_shell(&state, "@@ui.t017@@", "/ui/library", &["library"])
}

pub async fn status_page(State(state): State<AppState>) -> Html<String> {
    ops_shell(&state, "@@ui.t020@@", "/ui/status", &["status"])
}

/// Разделы оболочки операций. Каждая страница меню показывает свои разделы,
/// остальные скрыты (`hidden`): ops.js находит все элементы и работает без изменений.
const OPS_SECTIONS: [&str; 7] = [
    "assistant",
    "pending",
    "status",
    "files",
    "index",
    "settings",
    "library",
];

fn ops_shell(state: &AppState, title: &str, current: &str, shown: &[&str]) -> Html<String> {
    let open = state.open_ops();
    let items = component_items(state);
    let mut body = OPS_BODY.replace("{HEADER}", &header(title, Some(current), &items));
    // Read only: the index changes through the installer (a migration, not a setting).
    // The shell is public: the kind only, no address or path (a URL may hold a password).
    let index = match state.index_target() {
        Some(t) if t.name == "index" => "@@ui.t094@@",
        Some(_) => "@@ui.t095@@",
        None => "—",
    };
    body = body.replace("{INDEX}", index);
    // Открытый режим: токен не нужен — формы токена нет, ops.js шлёт запросы без него.
    if open {
        body = body
            .replace(
                "<main id=\"ops\" class=\"ops\">",
                "<main id=\"ops\" class=\"ops\" data-ops-open=\"1\">",
            )
            .replace(
                "<form id=\"ops-auth\" class=\"ops-auth\">",
                "<form id=\"ops-auth\" class=\"ops-auth\" hidden>",
            );
    }
    for id in OPS_SECTIONS.iter().filter(|id| !shown.contains(id)) {
        body = body.replace(
            &format!("<section id=\"{id}\" "),
            &format!("<section id=\"{id}\" hidden "),
        );
    }
    Html(page(&format!("{title} — rustmad"), &body))
}

const OPS_BODY: &str = concat!(
    "{HEADER}",
    "<main id=\"ops\" class=\"ops\">\n",
    "<form id=\"ops-auth\" class=\"ops-auth\">\n",
    "  <label>@@ui.t023@@ <input type=\"password\" name=\"token\" ",
    "autocomplete=\"off\" required></label>\n",
    "  <button type=\"submit\">@@ui.t024@@</button>\n",
    "  <button type=\"button\" id=\"ops-logout\">@@ui.t025@@</button>\n",
    "  <span id=\"ops-auth-state\" class=\"ops-note\" aria-live=\"polite\"></span>\n",
    "</form>\n",
    "<p class=\"ops-note\">@@ui.t026@@</p>\n",
    "<section id=\"assistant\" aria-labelledby=\"h-assistant\">\n",
    "  <h2 id=\"h-assistant\">@@ui.t027@@</h2>\n",
    "  <p class=\"ops-note\">@@ui.t028@@ ",
    "@@ui.t029@@</p>\n",
    "  <div id=\"ops-chat-log\" class=\"chat-log ops-chat-log\" aria-live=\"polite\"></div>\n",
    "  <form id=\"ops-chat-form\" class=\"chat-form\">\n",
    "    <span class=\"prompt\" aria-hidden=\"true\"></span>\n",
    "    <input type=\"text\" name=\"message\" class=\"term-input\" maxlength=\"4000\" ",
    "aria-label=\"@@ui.t030@@\" autocomplete=\"off\" required>\n",
    "    <button type=\"submit\" class=\"term-submit\">@@ui.t031@@</button>\n",
    "  </form>\n",
    "</section>\n",
    "<section id=\"pending\" aria-labelledby=\"h-pending\">\n",
    "  <h2 id=\"h-pending\">@@ui.t032@@</h2>\n",
    "  <button type=\"button\" id=\"pending-refresh\">@@ui.t033@@</button>\n",
    "  <ul id=\"pending-list\" class=\"pending-list\" aria-live=\"polite\"></ul>\n",
    "</section>\n",
    "<section id=\"status\" aria-labelledby=\"h-status\">\n",
    "  <h2 id=\"h-status\">@@ui.t020@@</h2>\n",
    "  <button type=\"button\" id=\"status-refresh\">@@ui.t033@@</button>\n",
    "  <ul id=\"status-list\" class=\"status-list\"></ul>\n",
    "  <h3 id=\"h-tasks\">@@ui.t088@@</h3>\n",
    "  <ul id=\"tasks-list\" class=\"tasks-list\" aria-live=\"polite\"></ul>\n",
    "</section>\n",
    "<section id=\"files\" aria-labelledby=\"h-files\">\n",
    "  <h2 id=\"h-files\">@@ui.t016@@</h2>\n",
    "  <form id=\"files-form\">\n",
    "    <label>@@ui.t016@@ <input type=\"file\" id=\"files-input\" multiple ",
    "accept=\".zim,.md,.markdown,.html,.htm,.pdf,.mp3,.wav,.ogg,.flac,.m4a,.mp4,.mkv,.webm\"></label>\n",
    "    <button type=\"submit\" id=\"files-upload\">@@ui.t034@@</button>\n",
    "  </form>\n",
    "  <p class=\"hint\">ZIM, Markdown, HTML, PDF, @@ui.t035@@ ",
    "<a href=\"/ui/settings\">@@ui.t036@@</a>; @@ui.t037@@</p>\n",
    "  <ul id=\"upload-progress\" class=\"upload-progress\" aria-live=\"polite\"></ul>\n",
    "  <label><input type=\"checkbox\" id=\"files-unindexed\"> @@ui.t038@@</label>\n",
    "  <table class=\"files\"><thead><tr><th>@@ui.t039@@</th><th>@@ui.t040@@</th><th>@@ui.t041@@</th>",
    "<th>@@ui.t042@@</th><th></th></tr></thead><tbody id=\"files-body\"></tbody></table>\n",
    "</section>\n",
    "<section id=\"index\" aria-labelledby=\"h-index\">\n",
    "  <h2 id=\"h-index\">@@ui.t043@@</h2>\n",
    "  <form id=\"index-form\">\n",
    "    <label>@@ui.t044@@ <select name=\"book\" id=\"index-book\" required></select></label>\n",
    "    <label>@@ui.t045@@ <input name=\"collection\" value=\"library\" ",
    "pattern=\"[A-Za-z0-9_\\-]{1,64}\" required></label>\n",
    "    <button type=\"submit\">@@ui.t046@@</button>\n",
    "    <button type=\"button\" id=\"reindex-all\">@@ui.t047@@</button>\n",
    "  </form>\n",
    "  <pre id=\"job\" class=\"job\" aria-live=\"polite\"></pre>\n",
    "</section>\n",
    "<section id=\"settings\" aria-labelledby=\"h-settings\">\n",
    "  <h2 id=\"h-settings\">@@ui.t019@@</h2>\n",
    "  <p class=\"hint\">@@ui.t048@@</p>\n",
    "  <fieldset><legend>@@ui.t049@@</legend>\n",
    "    <label><input type=\"checkbox\" id=\"auto-index\"> @@ui.t050@@</label>\n",
    "    <p class=\"hint\">@@ui.t051@@</p>\n",
    "  </fieldset>\n",
    "  <fieldset><legend>@@ui.t052@@</legend>\n",
    "  <form id=\"model-form\">\n",
    "    <label>@@ui.t052@@ <input name=\"model\" maxlength=\"128\" ",
    "pattern=\"[A-Za-z0-9._:\\/\\-]{1,128}\" required></label>\n",
    "    <button type=\"submit\">@@ui.t053@@</button>\n",
    "  </form>\n",
    "    <p class=\"hint\">@@ui.t054@@</p>\n",
    "  </fieldset>\n",
    "  <fieldset><legend>@@ui.t055@@</legend>\n",
    "  <form id=\"theme-form\">\n",
    "    <label>@@ui.t056@@ <select name=\"theme\" id=\"theme-select\"></select></label>\n",
    "    <button type=\"submit\">@@ui.t057@@</button>\n",
    "    <button type=\"button\" id=\"theme-default\">@@ui.t058@@</button>\n",
    "  </form>\n",
    "    <p class=\"hint\">@@ui.t059@@</p>\n",
    "  </fieldset>\n",
    "  <fieldset><legend>@@ui.t093@@</legend>\n",
    "    <p id=\"index-backend\">{INDEX}</p>\n",
    "    <p class=\"hint\">@@ui.t096@@</p>\n",
    "  </fieldset>\n",
    "  <fieldset><legend>@@ui.t060@@</legend>\n",
    "    <p class=\"hint\">@@ui.t061@@ <a href=\"/ui/status\">@@ui.t020@@</a>.</p>\n",
    "  </fieldset>\n",
    "  <p id=\"settings-state\" class=\"ops-note\" aria-live=\"polite\"></p>\n",
    "</section>\n",
    "<section id=\"library\" aria-labelledby=\"h-library\">\n",
    "  <h2 id=\"h-library\">@@ui.t017@@</h2>\n",
    "  <p><button type=\"button\" id=\"zim-add\" aria-controls=\"zim-panel\" aria-expanded=\"false\">+ @@ui.t097@@</button></p>\n",
    "  <div id=\"zim-panel\" class=\"zim-panel\" hidden>\n",
    "    <div class=\"zim-head\"><h3>@@ui.t097@@</h3>",
    "<button type=\"button\" id=\"zim-close\" aria-label=\"@@ui.t098@@\">×</button></div>\n",
    "    <div class=\"zim-row\">\n",
    "      <label>@@ui.t099@@ <select id=\"zim-source\"></select></label>\n",
    "      <label>@@ui.t100@@ <select id=\"zim-mirror\"></select></label>\n",
    "      <button type=\"button\" id=\"zim-refresh\">@@ui.t101@@</button>\n",
    "      <button type=\"button\" id=\"zim-add-source\" aria-controls=\"zim-source-form\">+ @@ui.t108@@</button>\n",
    "    </div>\n",
    "    <form id=\"zim-source-form\" class=\"zim-row\" hidden>\n",
    "      <label>@@ui.t109@@ <input name=\"name\" required maxlength=\"80\"></label>\n",
    "      <label>@@ui.t110@@ <select name=\"kind\"><option value=\"opds\">@@ui.t111@@</option>",
    "<option value=\"dir\">@@ui.t112@@</option></select></label>\n",
    "      <label>@@ui.t113@@ <input name=\"url\" type=\"url\" required pattern=\"https?://.+\"></label>\n",
    "      <button type=\"submit\">@@ui.t114@@</button>\n",
    "    </form>\n",
    "    <div class=\"zim-row\">\n",
    "      <label>@@ui.t102@@ <input id=\"zim-filter\" type=\"search\" placeholder=\"@@ui.t117@@\"></label>\n",
    "      <label>@@ui.t103@@ <select id=\"zim-lang\"><option value=\"\">@@ui.t116@@</option></select></label>\n",
    "      <label>@@ui.t104@@ <select id=\"zim-category\"><option value=\"\">@@ui.t116@@</option></select></label>\n",
    "      <label>@@ui.t105@@ <select id=\"zim-flavour\"><option value=\"\">@@ui.t116@@</option></select></label>\n",
    "    </div>\n",
    "    <p id=\"zim-note\" class=\"ops-note\" aria-live=\"polite\"></p>\n",
    "    <div id=\"zim-list\" class=\"zim-list\"></div>\n",
    "    <div class=\"zim-bar\">\n",
    "      <span id=\"zim-summary\" aria-live=\"polite\"></span>\n",
    "      <label><input type=\"checkbox\" id=\"zim-index\"> @@ui.t106@@</label>\n",
    "      <button type=\"button\" id=\"zim-download\" disabled>@@ui.t107@@</button>\n",
    "    </div>\n",
    "  </div>\n",
    "  <div id=\"zim-queue\" class=\"zim-queue\" aria-live=\"polite\" aria-label=\"@@ui.t115@@\"></div>\n",
    "  <ul id=\"library-list\" class=\"library-list\"></ul>\n",
    "</section>\n",
    "<noscript><p>@@ui.t062@@</p></noscript>\n",
    "</main>\n"
);

/// `GET /ui/catalog` — каталог курированных тем (D.2): раздел → темы. Тема открывается
/// в читалке; под ней — статьи-источники ZIM (тоже читалка). Показываются только готовые.
pub async fn catalog_page(State(state): State<AppState>) -> Html<String> {
    let header = header("@@ui.t018@@", Some("/ui/catalog"), &component_items(&state));
    let main = match state.curator() {
        None => "<p>@@ui.t063@@</p>".to_string(),
        Some(c) => match c.manifest() {
            Err(e) => {
                eprintln!("rustmad-core: catalog: {e}");
                "<p>@@ui.t064@@</p>".to_string()
            }
            Ok(m) => render_catalog(&m),
        },
    };
    let body = format!(
        "{header}<main class=\"catalog\">\n<p class=\"catalog-note\">@@ui.t085@@ \
         @@ui.t086@@ <a href=\"/wiki/\">@@ui.t065@@</a>.</p>\n{main}</main>\n"
    );
    Html(page("@@ui.t066@@", &body))
}

fn render_catalog(m: &crate::curate::Manifest) -> String {
    use crate::curate::Status;
    let mut sections: std::collections::BTreeMap<(bool, String), Vec<&crate::curate::TopicEntry>> =
        Default::default();
    for t in m
        .topics
        .iter()
        .filter(|t| t.status == Status::Done && !t.slug.is_empty())
    {
        let name = t.section.trim();
        let key = if name.is_empty() {
            (true, "@@ui.t067@@".to_string())
        } else {
            (false, name.to_string())
        };
        sections.entry(key).or_default().push(t);
    }
    if sections.is_empty() {
        return "<p>@@ui.t068@@</p>\n".to_string();
    }
    let mut out = String::new();
    for ((_, name), mut topics) in sections {
        topics.sort_by(|a, b| a.topic.cmp(&b.topic));
        out.push_str(&format!(
            "<section>\n<h2>{}</h2>\n<ul class=\"catalog-topics\">\n",
            esc(&name)
        ));
        for t in topics {
            let href = format!(
                "/reader/wiki?page={}",
                utf8_percent_encode(&t.slug, PATH_SEG)
            );
            out.push_str(&format!(
                "<li><a href=\"{}\" data-reader>{}</a>",
                esc(&href),
                esc(&t.topic)
            ));
            out.push_str(&refs_list(&t.refs));
            out.push_str("</li>\n");
        }
        out.push_str("</ul>\n</section>\n");
    }
    out
}

/// Список статей-источников: ссылки читалки (модалка).
pub(crate) fn refs_list(refs: &[crate::curate::SourceRef]) -> String {
    if refs.is_empty() {
        return String::new();
    }
    let mut out = String::from("<ol class=\"catalog-refs\">");
    for r in refs {
        out.push_str(&format!(
            "<li><a href=\"{}\" data-reader>{}</a></li>",
            esc(&reader_href(&r.book, &r.path)),
            esc(&r.title)
        ));
    }
    out.push_str("</ol>");
    out
}

/// Карта `source` (имя серии) → `book` (имя книги в путях Kiwix) для ссылок на статьи.
pub(crate) async fn library_book_map(state: &AppState) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(lib) = state.library() {
        if let Ok(books) = lib.list().await {
            for b in books {
                map.insert(b.name, b.book);
            }
        }
    }
    map
}

/// Ссылка читалки на статью книги (сырой URL, без HTML-экранирования).
pub(crate) fn reader_href(book: &str, path: &str) -> String {
    format!(
        "/reader?book={}&path={}",
        utf8_percent_encode(book, PATH_SEG),
        utf8_percent_encode(path, PATH_SEG)
    )
}

/// Ссылка читалки для попадания поиска: статья книги Kiwix или перевод (E.1).
pub(crate) fn hit_reader(books: &HashMap<String, String>, h: &SearchHit) -> Option<String> {
    if let Some(book) = books.get(&h.source) {
        return Some(reader_href(book, &h.url));
    }
    let ok = (h.source.starts_with("translation:") && h.url.starts_with("/reader/translation?"))
        || (h.source.starts_with("file:") && h.url.starts_with("/reader/file?"));
    ok.then(|| h.url.clone())
}

/// Подпись источника: серия перевода `translation:<lang>:<key>` → «перевод (<lang>)».
pub(crate) fn source_label(source: &str) -> String {
    if let Some(name) = source.strip_prefix("file:") {
        return format!("@@ui.t069@@ {name}");
    }
    match source
        .strip_prefix("translation:")
        .and_then(|r| r.split(':').next())
    {
        Some(lang) => format!("@@ui.t070@@{lang})"),
        None => source.to_string(),
    }
}

fn render_hits(hits: &[SearchHit], books: &HashMap<String, String>) -> String {
    if hits.is_empty() {
        return "<p>@@ui.t071@@</p>".to_string();
    }
    let mut s = String::from("<ol class=\"results\">\n");
    for h in hits {
        // Заголовок — ссылка на читалку, если книга известна. С JS — модалка (reader.js).
        let title = match hit_reader(books, h) {
            Some(href) => format!(
                "<a href=\"{href}\" data-reader>{title}</a>",
                href = esc(&href),
                title = esc(&h.title),
            ),
            None => esc(&h.title),
        };
        s.push_str(&format!(
            "<li><article><h2>{title}</h2>\
             <p class=\"source\">@@ui.t087@@ {source}</p>\
             <p class=\"snippet\">{snippet}</p></article></li>\n",
            title = title,
            source = esc(&source_label(&h.source)),
            snippet = esc(&h.snippet),
        ));
    }
    s.push_str("</ol>\n");
    s
}

/// Безопасное сообщение об ошибке поиска (без деталей апстрима).
fn search_error(e: &SearchError) -> String {
    match e {
        SearchError::InvalidParams(m) => m.clone(),
        SearchError::CollectionNotFound(c) => format!("@@ui.t072@@ {c} @@ui.t073@@"),
        SearchError::Embed(_) => "@@ui.t074@@".into(),
        SearchError::Qdrant(_) => "@@ui.t075@@".into(),
    }
}

/// Каркас страницы. Тема — из `/theme.css` (cookie выбирает).
fn page(title: &str, body: &str) -> String {
    format!(
        concat!(
            "<!doctype html>\n<html lang=\"@@lang@@\">\n<head>\n",
            "<meta charset=\"utf-8\">\n",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n",
            "<title>{title}</title>\n",
            "<link rel=\"stylesheet\" href=\"/theme.css\">\n",
            "</head>\n<body>\n{body}",
            "<footer class=\"hints\" id=\"hints\" tabindex=\"-1\">",
            "@@ui.t076@@ <kbd>/</kbd> @@ui.t077@@ <kbd>&uarr;</kbd>/<kbd>&darr;</kbd> @@ui.t078@@ ",
            "<kbd>Enter</kbd> @@ui.t079@@ <kbd>Esc</kbd> @@ui.t080@@ <kbd>F1</kbd> @@ui.t081@@ ",
            "<kbd>F3</kbd> @@ui.t082@@",
            "</footer>\n",
            "<div id=\"reader-modal\" class=\"modal\" hidden role=\"dialog\" ",
            "aria-modal=\"true\" aria-label=\"@@ui.t083@@\">",
            "<div class=\"modal-box\">",
            "<button type=\"button\" class=\"modal-close\" aria-label=\"@@ui.t084@@\">&times;</button>",
            "<div class=\"modal-body\" tabindex=\"-1\"></div>",
            "</div></div>\n",
            "<script src=\"/static/keys.js\" defer></script>\n",
            "<script src=\"/static/reader.js\" defer></script>\n",
            "<script src=\"/static/md.js\" defer></script>\n",
            "<script src=\"/static/web-import.js\" defer></script>\n",
            "<script src=\"/static/chat.js\" defer></script>\n",
            "<script src=\"/static/ops.js\" defer></script>\n",
            "</body>\n</html>\n"
        ),
        title = esc(title),
        body = body
    )
}

/// Экранирование HTML для пользовательского и внешнего текста.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// Menu bar for wiki pages (`wiki.home`): nginx inserts this script before
/// `</body>`. Links go to the origin of the script (the core). The texts are
/// `@@key@@` markers, so the bar follows the current language.
pub fn wiki_bar_js() -> String {
    let items: Vec<String> = MENU_ITEMS
        .iter()
        .map(|(href, key, label)| format!("[\"{href}\", \"{key}\", \"{label}\"]"))
        .collect();
    format!(
        r#"// rustmad menu bar for the wiki (built by rustmad-core).
(function () {{
  "use strict";
  var base = new URL(document.currentScript.src).origin;
  var items = [{items}];
  var html = '<header><h1><a href="' + base + '/">rustmad</a> · @@ui.t018@@</h1>' +
    '<nav class="menu" aria-label="@@ui.t021@@"><ul>';
  items.forEach(function (i) {{
    var cur = i[0] === "/ui/catalog" ? ' aria-current="page"' : "";
    html += '<li><a href="' + base + i[0] + '" accesskey="' + i[1] + '"' + cur + '>' + i[2] + '</a></li>';
  }});
  html += "</ul></nav></header>";
  var bar = document.createElement("div");
  bar.className = "rustmad-bar";
  bar.innerHTML = html;
  var at = document.querySelector(".search-container");
  if (at) {{ at.parentNode.insertBefore(bar, at); }} else {{ document.body.insertBefore(bar, document.body.firstChild); }}
}})();
"#,
        items = items.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Страница с подставленными русскими текстами (как после слоя `localize`).
    fn render_hits(hits: &[SearchHit], books: &HashMap<String, String>) -> String {
        crate::i18n::localize(
            crate::i18n::Lang::Ru,
            &super::render_hits(hits, books),
            crate::i18n::Esc::Html,
        )
    }

    /// Загруженный документ (v3 G.2) в выдаче: ссылка на читалку файла, подпись «файл».
    #[test]
    fn file_hit_links_to_reader() {
        let h = hit("file:Заметки.md", "/reader/file?name=%D0%97.md");
        let books = HashMap::new();
        assert_eq!(
            hit_reader(&books, &h),
            Some("/reader/file?name=%D0%97.md".into())
        );
        assert!(render_hits(&[h], &books).contains("Источник: файл Заметки.md"));
        assert_eq!(hit_reader(&books, &hit("file:x", "https://evil/")), None);
    }

    /// Перевод (E.1) в выдаче: ссылка на читалку перевода и понятная подпись источника.
    #[test]
    fn translation_hit_links_to_reader() {
        let key = "a".repeat(64);
        let url = format!("/reader/translation?lang=en&key={key}");
        let h = hit(&format!("translation:en:{key}"), &url);
        let books = HashMap::new();
        assert_eq!(hit_reader(&books, &h), Some(url.clone()));
        let html = render_hits(&[h], &books);
        assert!(
            html.contains(&format!("<a href=\"{}\" data-reader>", esc(&url))),
            "{html}"
        );
        assert!(html.contains("Источник: перевод (en)"), "{html}");
        // Чужой адрес у серии перевода не становится ссылкой.
        let bad = hit("translation:en:x", "https://evil/");
        assert_eq!(hit_reader(&books, &bad), None);
    }

    fn hit(source: &str, url: &str) -> SearchHit {
        SearchHit {
            score: 0.5,
            title: "Ток <b>".into(),
            source: source.into(),
            url: url.into(),
            snippet: "s".into(),
        }
    }

    #[test]
    fn library_hit_links_to_reader_with_data_reader() {
        let books = HashMap::from([("phys".to_string(), "phys_2026-10".to_string())]);
        let html = render_hits(&[hit("phys", "A/Электрический_ток")], &books);
        let enc = "A%2F%D0%AD%D0%BB%D0%B5%D0%BA%D1%82%D1%80%D0%B8%D1%87%D0%B5%D1%81%D0%BA%D0%B8%D0%B9_%D1%82%D0%BE%D0%BA";
        assert!(
            html.contains(&format!(
                "<a href=\"/reader?book=phys_2026-10&amp;path={enc}\" data-reader>Ток &lt;b&gt;</a>"
            )),
            "{html}"
        );
    }

    #[test]
    fn unknown_source_has_no_reader_link() {
        let html = render_hits(&[hit("other", "A/x")], &HashMap::new());
        assert!(!html.contains("data-reader"), "{html}");
        assert!(!html.contains("<a "), "{html}");
    }
}
