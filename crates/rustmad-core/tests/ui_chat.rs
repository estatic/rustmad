//! Задача B.3: чат на главном экране — форма, лента ответов, `chat.js`.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::sync::Arc;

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
        .with_ui(std::env::temp_dir(), "terminal".to_string())
        .with_api_token(Some("secret".into()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn main_page_has_chat_form_log_and_script() {
    let app = spawn().await;
    let html = reqwest::get(format!("{app}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert!(html.contains("id=\"chat-form\""), "{html}");
    assert!(html.contains("id=\"chat-log\""), "{html}");
    assert!(html.contains("aria-live=\"polite\""), "{html}");
    assert!(html.contains("name=\"message\""), "{html}");
    assert!(html.contains("maxlength=\"4000\""), "{html}");
    assert!(html.contains("/static/chat.js"), "{html}");
    // Поиск v1 остаётся инструментом на той же странице.
    assert!(html.contains("role=\"search\""), "{html}");
    // Чат идёт первым: главный экран — чат.
    assert!(html.find("id=\"chat-form\"").unwrap() < html.find("role=\"search\"").unwrap());
}

#[tokio::test]
async fn chat_js_is_served_publicly() {
    let app = spawn().await;
    let resp = reqwest::get(format!("{app}/static/chat.js")).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let ctype = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ctype.contains("javascript"), "ctype {ctype}");
    let js = resp.text().await.unwrap();
    for needle in [
        "chat-form",
        "chat-log",
        "fetch(",
        "/chat",
        "data-reader",
        "session",
        "textContent",
    ] {
        assert!(js.contains(needle), "chat.js lacks {needle:?}");
    }
    // Ответ модели не вставляется как HTML.
    assert!(!js.contains("innerHTML"), "chat.js must not use innerHTML");
}

/// Поиск v1 не убран, а свёрнут: раскрыт, только когда задан `q`.
#[tokio::test]
async fn search_is_collapsed_until_query_given() {
    let app = spawn().await;
    let html = reqwest::get(format!("{app}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let det = &html[html
        .find("<details class=\"search-tool\"")
        .expect("details")..];
    let tag = &det[..det.find('>').unwrap()];
    assert!(!tag.contains("open"), "{tag}");
    assert!(det.find("role=\"search\"").unwrap() < det.find("</details>").unwrap());

    let html = reqwest::get(format!("{app}/?q=%D1%82%D0%BE%D0%BA"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let det = &html[html
        .find("<details class=\"search-tool\"")
        .expect("details")..];
    assert!(det[..det.find('>').unwrap()].contains("open"), "{html}");
}

/// B.4: ввод как командная строка — приглашение перед полем, скрыто от читалок экрана.
#[tokio::test]
async fn chat_input_has_terminal_prompt() {
    let app = spawn().await;
    let html = reqwest::get(format!("{app}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let form = &html[html.find("id=\"chat-form\"").unwrap()..];
    let form = &form[..form.find("</form>").unwrap()];
    let prompt = form
        .find("class=\"prompt\" aria-hidden=\"true\"")
        .expect("prompt span");
    let input = form.find("name=\"message\"").unwrap();
    assert!(prompt < input, "prompt before input: {form}");
    assert!(form.contains("aria-label=\"Вопрос ассистенту\""), "{form}");
    assert!(form.contains("class=\"term-input\""), "{form}");
}

/// B.4: в ленте реплика пользователя идёт с приглашением, ожидание — мигающий курсор.
#[tokio::test]
async fn chat_js_echoes_prompt_and_cursor() {
    let app = spawn().await;
    let js = reqwest::get(format!("{app}/static/chat.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(js.contains("chat-prompt"), "user line carries prompt class");
    assert!(js.contains("term-cursor"), "waiting line shows cursor");
}

/// Источники ответа (`sources`) выводятся ссылками читалки.
#[tokio::test]
async fn chat_js_renders_sources() {
    let app = spawn().await;
    let js = reqwest::get(format!("{app}/static/chat.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(js.contains("j.sources"), "chat.js reads sources");
    assert!(js.contains("chat-sources"), "sources block class");
}

async fn main_html(app: &str) -> String {
    reqwest::get(format!("{app}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

/// B.5: экран из двух половин. Слева чат, справа панель результатов с поиском.
#[tokio::test]
async fn main_page_splits_chat_and_results() {
    let app = spawn().await;
    let html = main_html(&app).await;
    let split = html.find("class=\"split\"").expect("split container");
    let aside = html
        .find("<aside class=\"results-pane\"")
        .expect("results pane");
    let aside_end = html.find("</aside>").expect("aside end");
    let form = html.find("id=\"chat-form\"").unwrap();
    assert!(
        split < form && form < aside,
        "chat left, results right: {html}"
    );
    let pane = &html[aside..aside_end];
    assert!(pane.contains("id=\"sources-log\""), "{pane}");
    assert!(pane.contains("aria-live=\"polite\""), "{pane}");
    // Поиск без ассистента живёт в правой панели, свёрнутый.
    assert!(pane.contains("<details class=\"search-tool\">"), "{pane}");
    assert!(pane.contains("role=\"search\""), "{pane}");
}

/// Maps 3c: the chat form has the "Assistant / Navigator" switch; chat.js sends `agent`
/// and keeps the mode per session.
#[tokio::test]
async fn chat_has_agent_switch() {
    let app = spawn().await;
    let html = main_html(&app).await;
    let form = &html[html.find("<form id=\"chat-form\"").unwrap()..];
    let form = &form[..form.find("</form>").unwrap()];
    assert!(form.contains("<select id=\"chat-agent\""), "{form}");
    assert!(form.contains("<option value=\"assistant\""), "{form}");
    assert!(form.contains("<option value=\"navigator\""), "{form}");
    assert!(!form.contains("@@"), "translated: {form}");
    let js = reqwest::get(format!("{app}/static/chat.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        js.contains("agent: s.agent"),
        "request sends the session agent"
    );
    assert!(js.contains("chat-agent"), "switch is wired");
}

/// B.5: в левой колонке — список сессий и кнопка новой сессии.
#[tokio::test]
async fn main_page_has_session_controls() {
    let app = spawn().await;
    let html = main_html(&app).await;
    let chat = &html[html.find("<section class=\"chat\"").unwrap()..];
    let chat = &chat[..chat.find("</section>").unwrap()];
    assert!(chat.contains("id=\"session-list\""), "{chat}");
    assert!(chat.contains("id=\"session-new\""), "{chat}");
    assert!(chat.contains("type=\"button\""), "{chat}");
}

/// B.5: chat.js хранит сессии в localStorage и пишет источники в правую панель.
#[tokio::test]
async fn chat_js_keeps_sessions_and_fills_results_pane() {
    let app = spawn().await;
    let js = reqwest::get(format!("{app}/static/chat.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for needle in [
        "localStorage",
        "rustmad-chat-sessions",
        "session-list",
        "session-new",
        "sources-log",
    ] {
        assert!(js.contains(needle), "chat.js lacks {needle:?}");
    }
    assert!(!js.contains("innerHTML"), "chat.js must not use innerHTML");
}

/// B.5: тема делит экран пополам; на узком экране колонки идут друг под другом.
#[test]
fn terminal_theme_has_split_layout() {
    let css = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../themes/terminal/theme.css"
    ))
    .unwrap();
    assert!(css.contains(".split"), "split rule");
    assert!(css.contains("grid-template-columns: 1fr 1fr"), "two halves");
    assert!(
        css.contains("@media (max-width: 80ch)"),
        "narrow screen stacks"
    );
    assert!(css.contains(".sources-log"), "results pane log");
}

/// Markdown ответа: md.js отдаётся и подключён до chat.js.
#[tokio::test]
async fn md_js_served_and_loaded_before_chat() {
    let app = spawn().await;
    let resp = reqwest::get(format!("{app}/static/md.js")).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let js = resp.text().await.unwrap();
    assert!(!js.contains("innerHTML"), "md.js must not use innerHTML");
    let html = main_html(&app).await;
    let md = html.find("/static/md.js").expect("md.js script");
    assert!(md < html.find("/static/chat.js").unwrap(), "{html}");
    let chat = reqwest::get(format!("{app}/static/chat.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(chat.contains("rustmadMd"), "chat.js renders via md.js");
}

#[tokio::test]
async fn weak_sources_go_to_collapsed_block() {
    let app = spawn().await;
    let js = reqwest::get(format!("{app}/static/chat.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    // Источники ниже порога не скрыты: они в свёрнутом <details> (без `open`).
    assert!(js.contains("LOW_SCORE = 0.3"), "нет порога");
    assert!(js.contains("createElement(\"details\")"), "нет блока");
    assert!(js.contains("chat-sources-weak"), "нет класса блока");
    assert!(
        !js.contains("details.open = true"),
        "блок должен быть свёрнут"
    );
}

#[tokio::test]
async fn main_page_marks_open_ops_and_loads_web_import() {
    let app = spawn().await;
    let html = reqwest::get(format!("{app}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    // Операции UI закрыты: метки нет, импорт — только с токеном операций.
    assert!(!html.contains("data-ops-open"), "{html}");
    let open = spawn_open().await;
    let html_open = reqwest::get(format!("{open}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html_open.contains("data-ops-open=\"1\""), "{html_open}");
    assert!(html.contains("/static/web-import.js"), "{html}");
    assert!(
        html.find("/static/web-import.js").unwrap() < html.find("/static/chat.js").unwrap(),
        "web-import.js before chat.js"
    );
}

#[tokio::test]
async fn web_import_js_is_served() {
    let app = spawn().await;
    let resp = reqwest::get(format!("{app}/static/web-import.js"))
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let ctype = resp.headers()["content-type"].to_str().unwrap().to_string();
    assert!(ctype.starts_with("application/javascript"), "{ctype}");
    assert!(resp.text().await.unwrap().contains("checkboxLabel"));
}

async fn spawn_open() -> String {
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
        .with_ui(std::env::temp_dir(), "terminal".to_string())
        .with_open_ops(true);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}
