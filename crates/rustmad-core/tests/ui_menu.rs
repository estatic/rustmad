//! Задача C.2: меню управления в UI (индексировать, настройки, библиотека, вики, статус).
//! Страница меню публична (оболочка). Действия идут в `/ops/*` с токеном операций.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::sync::Arc;

const TOKEN: &str = "secret";
const OPS: &str = "ops-secret";

async fn spawn() -> String {
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "nomic-embed-text"),
    );
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some(TOKEN.into()))
        .with_ops_token(Some(OPS.into()))
        .with_ui(std::env::temp_dir(), "terminal".to_string());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

fn no_redirect() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

async fn get(url: &str, token: Option<&str>) -> (u16, String) {
    let mut r = no_redirect().get(url);
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    let r = r.send().await.unwrap();
    (r.status().as_u16(), r.text().await.unwrap_or_default())
}

/// Значение `accesskey` у ссылки с данным `href`.
fn accesskey_of(html: &str, href: &str) -> Option<String> {
    let at = html.find(&format!("href=\"{href}\""))?;
    let tag_end = at + html[at..].find('>')?;
    let tag = &html[at..tag_end];
    let k = tag.find("accesskey=\"")? + "accesskey=\"".len();
    Some(tag[k..k + tag[k..].find('"')?].to_string())
}

#[tokio::test]
async fn main_page_menu_has_six_items_with_unique_hotkeys() {
    let app = spawn().await;
    let (s, html) = get(&format!("{app}/"), None).await;
    assert_eq!(s, 200);
    assert!(html.contains("class=\"menu\""), "нет меню: {html}");
    let items = [
        "/ui/ops",
        "/ui/files",
        "/ui/settings",
        "/ui/library",
        "/ui/catalog",
        "/ui/status",
    ];
    let mut keys = Vec::new();
    for href in items {
        let k = accesskey_of(&html, href).unwrap_or_else(|| panic!("нет пункта {href}"));
        keys.push(k);
    }
    let mut uniq = keys.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), keys.len(), "клавиши не уникальны: {keys:?}");
    // Клавиша поиска «s» не занята пунктами меню.
    assert!(!keys.contains(&"s".to_string()), "{keys:?}");
}

#[tokio::test]
async fn ops_page_is_public_shell_with_sections() {
    let app = spawn().await;
    let (s, html) = get(&format!("{app}/ui/ops"), None).await;
    assert_eq!(s, 200, "{html}");
    for id in [
        "status",
        "index",
        "settings",
        "library",
        "assistant",
        "pending",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "нет раздела {id}");
    }
    assert!(html.contains("/static/ops.js"), "нет ops.js");
    // Токен вводит человек; страница его не содержит.
    assert!(html.contains("type=\"password\""), "нет поля токена");
    assert!(!html.contains(OPS) && !html.contains(TOKEN));
}

/// v3 F.1b: у каждого пункта меню своя страница; на ней виден только свой раздел.
/// Скрытые разделы остаются в разметке (`hidden`): ops.js работает без изменений.
#[tokio::test]
async fn menu_items_lead_to_distinct_pages() {
    let app = spawn().await;
    let pages = [
        ("/ui/ops", &["assistant", "pending"][..]),
        ("/ui/files", &["files", "index"][..]),
        ("/ui/index", &["files", "index"][..]),
        ("/ui/settings", &["settings"][..]),
        ("/ui/library", &["library"][..]),
        ("/ui/status", &["status"][..]),
    ];
    let all = [
        "assistant",
        "pending",
        "status",
        "files",
        "index",
        "settings",
        "library",
    ];
    for (path, shown) in pages {
        let (s, html) = get(&format!("{app}{path}"), None).await;
        assert_eq!(s, 200, "{path}");
        for id in all {
            let visible = html.contains(&format!("<section id=\"{id}\" "));
            let hidden = html.contains(&format!("<section id=\"{id}\" hidden "));
            assert!(visible || hidden, "{path}: нет раздела {id}");
            assert_eq!(!hidden, shown.contains(&id), "{path}: раздел {id}");
        }
    }
}

/// v3 F.1b: «Вики» — каталог курированных тем; Sausagewiki — ссылка «править» оттуда.
#[tokio::test]
async fn wiki_menu_item_opens_topic_catalog() {
    let app = spawn().await;
    let (_, html) = get(&format!("{app}/"), None).await;
    assert!(
        html.contains("<a href=\"/ui/catalog\" accesskey=\"w\">Вики</a>"),
        "{html}"
    );
    assert!(!html.contains("href=\"/wiki/\" accesskey"), "{html}");
    let (_, cat) = get(&format!("{app}/ui/catalog"), None).await;
    assert!(
        cat.contains("href=\"/wiki/\""),
        "ссылка на правку в Sausagewiki: {cat}"
    );
}

/// Таблица файлов: кнопка «Удалить» с подтверждением, запрос DELETE, состояние «удаляется».
#[tokio::test]
async fn ops_js_deletes_files_with_confirm() {
    let app = spawn().await;
    let js = reqwest::get(format!("{app}/static/ops.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(js.contains("\"Удалить\""), "нет кнопки");
    assert!(
        js.contains("ops(\"DELETE\", \"/ops/files/\""),
        "нет запроса удаления"
    );
    assert!(
        js.contains("deleting: \"удаляется\""),
        "нет подписи состояния"
    );
    assert!(
        js.contains("confirm(\"Удалить файл"),
        "удаление — с подтверждением"
    );
}

/// Оформление Sausagewiki (wiki.home): стили поверх темы rustmad. nginx вставляет их в страницы.
#[tokio::test]
async fn wiki_css_is_served() {
    let app = spawn().await;
    let r = reqwest::get(format!("{app}/static/wiki.css"))
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let ctype = r.headers()["content-type"].to_str().unwrap().to_string();
    assert!(ctype.contains("text/css"), "{ctype}");
    let css = r.text().await.unwrap();
    assert!(
        css.contains("--theme-main: var(--bg)"),
        "цвета Sausagewiki — из темы"
    );
    assert!(
        css.contains("max-width: var(--maxw)"),
        "ширина как у страниц rustmad"
    );
    assert!(css.contains(".rustmad-bar"), "шапка rustmad");
    // Ревью phase-i I1: наведение — без зелёного фона темы под светлым текстом.
    assert!(
        css.contains("a:hover { color: var(--accent); background: transparent; }"),
        "ссылка при наведении читается"
    );
    // I2: панель кнопок редактора не закрывает текст на широком экране.
    assert!(css.contains(".editor-controls"), "панель редактора");
    assert!(css.contains("right: 2ch"), "панель — у правого края");
    // M5: заголовки статей — как написаны; всплывающие окна — тёмные.
    assert!(css.contains("text-transform: none"), "без заглавных");
    assert!(css.contains(".popup"), "всплывающие окна");
}

#[tokio::test]
async fn ops_js_is_served_and_sends_ops_token() {
    let app = spawn().await;
    let r = reqwest::get(format!("{app}/static/ops.js")).await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let ctype = r.headers()["content-type"].to_str().unwrap().to_string();
    assert!(ctype.contains("javascript"), "{ctype}");
    let js = r.text().await.unwrap();
    assert!(js.contains("Authorization"), "нет заголовка токена");
    assert!(js.contains("sessionStorage"), "токен — только на вкладку");
    assert!(!js.contains("localStorage"), "токен не хранится долго");
    assert!(!js.contains("innerHTML"), "без innerHTML");
    assert!(js.contains("confirm("), "критичное — с подтверждением");
    assert!(js.contains("/ops/chat"), "нет чата с агентом операций");
    assert!(
        js.contains("/ops/pending"),
        "нет подтверждения действий агента"
    );
    assert!(js.contains("getRandomValues"), "сессия — случайная");
}

#[tokio::test]
async fn ops_services_needs_ops_token() {
    let app = spawn().await;
    let url = format!("{app}/ops/services");
    assert_eq!(get(&url, None).await.0, 401);
    assert_eq!(get(&url, Some(TOKEN)).await.0, 401);
    let (s, body) = get(&url, Some(OPS)).await;
    assert_eq!(s, 200, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(v["services"].is_array(), "{v}");
}

#[tokio::test]
async fn ops_job_status_needs_ops_token_and_reports_unknown() {
    let app = spawn().await;
    let url = format!("{app}/ops/jobs/nope");
    assert_eq!(get(&url, Some(TOKEN)).await.0, 401);
    assert_eq!(get(&url, Some(OPS)).await.0, 404);
}

/// v3 F.1: простой поиск свёрнут без запроса и открыт с запросом.
#[tokio::test]
async fn home_search_is_collapsed_without_query() {
    let app = spawn().await;
    let (_, html) = get(&format!("{app}/"), None).await;
    assert!(html.contains("<details class=\"search-tool\">"), "{html}");
    let (_, html) = get(&format!("{app}/?q=%D1%82%D0%BE%D0%BA"), None).await;
    assert!(
        html.contains("<details class=\"search-tool\" open>"),
        "{html}"
    );
}

/// v3 F.1: меню — в шапке каждой страницы, до основного содержимого (видно без прокрутки).
#[tokio::test]
async fn menu_is_in_header_on_every_page() {
    let app = spawn().await;
    for page in ["/", "/ui/ops", "/ui/catalog"] {
        let (_, html) = get(&format!("{app}{page}"), None).await;
        let header = html
            .find("<header")
            .unwrap_or_else(|| panic!("{page}: нет <header>"));
        let header_end = html[header..]
            .find("</header>")
            .map(|i| header + i)
            .unwrap();
        let nav = html
            .find("<nav class=\"menu\"")
            .unwrap_or_else(|| panic!("{page}: нет меню"));
        assert!(
            header < nav && nav < header_end,
            "{page}: меню не в шапке\n{html}"
        );
        assert_eq!(
            html.matches("<nav class=\"menu\"").count(),
            1,
            "{page}: одно меню"
        );
    }
}

/// v3 F.2: настройки по группам, у каждой — пояснение.
#[tokio::test]
async fn settings_are_grouped() {
    let app = spawn().await;
    let (_, html) = get(&format!("{app}/ui/settings"), None).await;
    for legend in ["Индексация", "Модель", "Интерфейс", "Службы"] {
        assert!(
            html.contains(&format!("<legend>{legend}</legend>")),
            "нет группы {legend}"
        );
    }
    for hint in [
        "Включено — загруженный файл сразу идёт в индексацию. Выключено — файл ждёт в списке «Не проиндексировано».",
        "Модель для ответов, курирования и перевода. Имя как в Ollama, например qwen3:8b.",
        "Оформление страниц.",
        "Адреса служб. Меняются в rustmad.toml вручную.",
    ] {
        assert!(html.contains(&format!("<p class=\"hint\">{hint}")), "нет пояснения: {hint}");
    }
    assert!(
        html.contains("id=\"auto-index\""),
        "нет переключателя автоиндекса"
    );
    assert!(
        html.contains("href=\"/ui/status\""),
        "ссылка на статус служб"
    );
}

/// v3 G.3: страница «Файлы» — загрузка, список, фильтр «Не проиндексировано».
#[tokio::test]
async fn files_section_in_ops_page() {
    let app = spawn().await;
    let (_, home) = get(&format!("{app}/"), None).await;
    assert!(
        home.contains("<a href=\"/ui/files\" accesskey=\"f\">Файлы</a>"),
        "{home}"
    );
    let (s, html) = get(&format!("{app}/ui/files"), None).await;
    assert_eq!(s, 200);
    for id in [
        "files-input",
        "files-upload",
        "upload-progress",
        "files-unindexed",
        "files-body",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "нет {id}");
    }
    assert!(html.contains("Не проиндексировано"));
    assert!(
        html.contains("href=\"/ui/settings\""),
        "ссылка на настройку автоиндекса"
    );
    assert!(
        html.contains("accept=\".zim,.md,.markdown,.html,.htm,.pdf"),
        "{html}"
    );
}

/// Браузер не держит старые скрипты и тему: после деплоя — новая версия (жалоба 2026-11-18:
/// «Загрузить» молчала — в кэше был ops.js без обработчика формы).
#[tokio::test]
async fn static_assets_revalidate() {
    let app = spawn().await;
    for p in [
        "/static/ops.js",
        "/static/chat.js",
        "/static/reader.js",
        "/static/md.js",
        "/static/keys.js",
        "/theme.css",
    ] {
        let r = no_redirect().get(format!("{app}{p}")).send().await.unwrap();
        let cc = r
            .headers()
            .get("cache-control")
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        assert!(cc.contains("no-cache"), "{p}: cache-control {cc:?}");
    }
}

/// Шаблоны `pattern` валидны и в режиме `v` (дефис в классе экранирован).
#[tokio::test]
async fn input_patterns_are_valid_in_v_mode() {
    let app = spawn().await;
    for p in ["/ui/files", "/ui/settings"] {
        let (_, html) = get(&format!("{app}{p}"), None).await;
        for (i, _) in html.match_indices("-]{") {
            assert_eq!(
                &html[i - 1..i],
                "\\",
                "{p}: неэкранированный дефис в pattern"
            );
        }
        assert!(html.contains("pattern="), "{p}: нет pattern");
    }
}

/// Индикатор прогресса индексации в таблице «Файлы»: полоса и оценка времени.
#[tokio::test]
async fn files_table_shows_indexing_progress() {
    let app = spawn().await;
    let js = reqwest::get(format!("{app}/static/ops.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        js.contains("createElement(\"progress\")"),
        "нет полосы прогресса"
    );
    assert!(js.contains("eta_secs"), "нет оценки времени");
    assert!(
        js.contains("\"/ops/jobs/\""),
        "прогресс берётся из статуса задачи"
    );
}

/// Единый интерфейс (жалоба 2026-11-18: «вики тоже узкая… однообразный интерфейс»):
/// одна ширина для всех страниц, без особых правил для отдельных страниц.
#[test]
fn one_width_for_all_pages() {
    let css = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../themes/terminal/theme.css"
    ))
    .unwrap();
    assert!(css.contains("--maxw: min(160ch, 100%);"), "общая ширина");
    for l in css.lines().filter(|l| l.starts_with("body:has(")) {
        assert!(!l.contains("max-width"), "особая ширина страницы: {l}");
    }
}

/// Одинаковая шапка «rustmad · раздел» и выделенный текущий пункт меню на каждой странице.
#[tokio::test]
async fn uniform_header_and_current_menu_item() {
    let app = spawn().await;
    let pages = [
        ("/", None),
        ("/ui/ops", Some("/ui/ops")),
        ("/ui/files", Some("/ui/files")),
        ("/ui/library", Some("/ui/library")),
        ("/ui/catalog", Some("/ui/catalog")),
        ("/ui/settings", Some("/ui/settings")),
        ("/ui/status", Some("/ui/status")),
    ];
    for (path, current) in pages {
        let (s, html) = get(&format!("{app}{path}"), None).await;
        assert_eq!(s, 200, "{path}");
        assert!(
            html.contains("<header><h1><a href=\"/\">rustmad</a> · "),
            "{path}: шапка не по образцу"
        );
        assert_eq!(
            html.matches("aria-current=\"page\"").count(),
            current.map_or(0, |_| 1),
            "{path}"
        );
        if let Some(href) = current {
            let at = html.find("aria-current=\"page\"").unwrap();
            let tag_start = html[..at].rfind("<a ").unwrap();
            assert!(
                html[tag_start..at].contains(&format!("href=\"{href}\"")),
                "{path}: выделен не тот пункт"
            );
        }
    }
}

/// Таблица «Файлы» обновляется на месте по событиям сервера, а не стирается каждые 3 с.
#[tokio::test]
async fn files_table_updates_in_place_from_events() {
    let app = spawn().await;
    let js = reqwest::get(format!("{app}/static/ops.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        js.contains("new EventSource(\"/ops/files/events\")"),
        "поток событий"
    );
    assert!(
        !js.contains("clear(filesBody)"),
        "таблица не стирается целиком"
    );
    assert!(
        js.contains("function put("),
        "текст меняется только при изменении"
    );
}

#[tokio::test]
async fn status_page_has_background_tasks() {
    let app = spawn().await;
    let html = reqwest::get(format!("{app}/ui/status"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("id=\"tasks-list\""), "no task list");
    let js = reqwest::get(format!("{app}/static/ops.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(js.contains("/ops/jobs"), "ops.js does not read /ops/jobs");
    assert!(
        js.contains("<progress>") || js.contains("\"progress\""),
        "no progress bar"
    );
}

/// The settings page shows the search index (read only) and how to change it.
#[tokio::test]
async fn settings_show_the_index() {
    use rustmad_core::services::ServiceTarget;
    for (target, want) in [
        (
            ServiceTarget::new("index", "file:///var/db/rustmad/index", ""),
            "<p id=\"index-backend\">On disk</p>",
        ),
        (
            ServiceTarget::new("qdrant", "http://user:pw@q.home:6333", "/healthz"),
            "<p id=\"index-backend\">Qdrant</p>",
        ),
    ] {
        let cfg = ProviderCfg {
            base_url: "http://127.0.0.1:1".into(),
            model: "llm".into(),
            api_key: None,
            ..Default::default()
        };
        let search = SearchService::new(
            QdrantClient::new("http://127.0.0.1:1"),
            Embedder::new(&cfg, "nomic-embed-text"),
        );
        let state = AppState::new(Arc::new(search))
            .with_lang(rustmad_core::i18n::Lang::En)
            .with_services(vec![target]);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let (_, html) = get(&format!("http://{addr}/ui/settings"), None).await;
        assert!(html.contains("<legend>Search index</legend>"), "{html}");
        assert!(html.contains(want), "{want}\n{html}");
        assert!(html.contains("--index=disk"), "{html}");
        // The shell is public: no addresses or paths.
        for secret in ["/var/db/rustmad/index", "q.home", "pw@"] {
            assert!(!html.contains(secret), "{secret} leaked\n{html}");
        }
    }
}

/// ZIM catalog: the Library tab has the "Add books" panel; every text is localized.
#[tokio::test]
async fn library_tab_has_the_zim_panel() {
    let app = spawn().await;
    let (s, html) = get(&format!("{app}/ui/library"), None).await;
    assert_eq!(s, 200);
    for id in [
        "zim-add",
        "zim-panel",
        "zim-close",
        "zim-source",
        "zim-mirror",
        "zim-refresh",
        "zim-filter",
        "zim-lang",
        "zim-category",
        "zim-flavour",
        "zim-note",
        "zim-list",
        "zim-summary",
        "zim-index",
        "zim-download",
        "zim-queue",
        "zim-add-source",
        "zim-source-form",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "no #{id}");
    }
    assert!(html.contains("id=\"zim-panel\" class=\"zim-panel\" hidden"));
    assert!(!html.contains("@@"), "unlocalized marker left");
    let (s, js) = get(&format!("{app}/static/ops.js"), None).await;
    assert_eq!(s, 200);
    assert!(js.contains("/ops/zim/catalog") && js.contains("/ops/zim/download"));
    assert!(!js.contains("@@"), "unlocalized marker left in ops.js");
}
