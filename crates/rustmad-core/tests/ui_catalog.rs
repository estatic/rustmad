//! Задача D.2: каталог курированных тем в UI. Источник данных — манифест `curated.json`.
//! Тема открывается в читалке; ссылки-источники ведут к статьям ZIM (тоже читалка).

use rustmad_core::config::ProviderCfg;
use rustmad_core::curate::Curator;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::wiki::WikiReader;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn provider() -> ProviderCfg {
    ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    }
}

fn manifest(name: &str, topics: serde_json::Value) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustmad-catalog-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("curated.json");
    if !topics.is_null() {
        std::fs::write(&p, json!({"version": 1, "topics": topics}).to_string()).unwrap();
    }
    p
}

fn topic(name: &str, section: &str, slug: &str, status: &str) -> serde_json::Value {
    json!({
        "topic": name, "section": section, "slug": slug, "lang": "ru", "model": "m",
        "updated": "2026-11-17T10:00:00Z", "revision": 1, "status": status, "error": null,
        "refs": [{"zim_uuid": "u", "book": "phys_2026-10", "path": "Закон_Ома", "title": "Закон Ома", "hash": "h"}]
    })
}

async fn spawn(manifest: Option<PathBuf>, wiki: Option<&str>) -> String {
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&provider(), "e"),
    );
    let mut state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_ui(std::env::temp_dir(), "terminal".to_string());
    let wiki_url = wiki.unwrap_or("http://127.0.0.1:1");
    if let Some(m) = manifest {
        state = state.with_curator(Arc::new(Curator::new(&provider(), wiki_url, m)));
    }
    if let Some(w) = wiki {
        state = state.with_wiki_reader(Arc::new(WikiReader::new(w)));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn get(url: &str) -> (u16, String) {
    let r = reqwest::get(url).await.unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

#[tokio::test]
async fn catalog_groups_done_topics_by_section() {
    let m = manifest(
        "groups",
        json!([
            topic("Закон Ома", "Физика / Электричество", "zakon-oma", "done"),
            topic("Ток <script>", "Физика / Электричество", "tok", "done"),
            topic("Борщ", "", "borshch", "done"),
            topic("Сломано", "Физика / Электричество", "", "failed"),
        ]),
    );
    let app = spawn(Some(m), None).await;
    let (s, html) = get(&format!("{app}/ui/catalog")).await;
    assert_eq!(s, 200, "каталог публичен: {html}");
    assert!(html.contains("<h2>Физика / Электричество</h2>"), "{html}");
    assert!(html.contains("<h2>Без раздела</h2>"), "{html}");
    // Тема — в читалке (модалка), источники — статьи ZIM в читалке.
    assert!(
        html.contains("href=\"/reader/wiki?page=zakon-oma\" data-reader>Закон Ома</a>"),
        "{html}"
    );
    assert!(
        html.contains("href=\"/reader?book=phys_2026-10&amp;path=%D0%97%D0%B0%D0%BA%D0%BE%D0%BD_%D0%9E%D0%BC%D0%B0\" data-reader"),
        "{html}"
    );
    // Имя темы экранируется; несобранная тема не показывается.
    assert!(
        html.contains("Ток &lt;script&gt;") && !html.contains("<script>T"),
        "{html}"
    );
    assert!(!html.contains("Сломано"), "{html}");
    // Раздел «Без раздела» — после именованных.
    assert!(html.find("Без раздела").unwrap() > html.find("Физика").unwrap());
}

#[tokio::test]
async fn catalog_empty_or_unconfigured_says_so() {
    let app = spawn(Some(manifest("empty", serde_json::Value::Null)), None).await;
    let (s, html) = get(&format!("{app}/ui/catalog")).await;
    assert_eq!(s, 200);
    assert!(html.contains("Каталог пуст"), "{html}");

    let app = spawn(None, None).await;
    let (s, html) = get(&format!("{app}/ui/catalog")).await;
    assert_eq!(s, 200);
    assert!(html.contains("не настроено"), "{html}");
}

#[tokio::test]
async fn catalog_is_in_menu() {
    let app = spawn(None, None).await;
    let (_, html) = get(&format!("{app}/")).await;
    assert!(
        html.contains("<a href=\"/ui/catalog\" accesskey=\"w\">Вики</a>"),
        "{html}"
    );
}

/// Читалка вики теряет ссылки разметки. Для курированной страницы она добавляет
/// источники из манифеста — ссылки на статьи ZIM в читалке.
#[tokio::test]
async fn wiki_reader_adds_sources_for_curated_page() {
    let wiki = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/zakon-oma"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "<div class=rendered><h1>Закон Ома</h1><article><p>Текст [1].</p></article></div>",
        ))
        .mount(&wiki)
        .await;
    Mock::given(method("GET"))
        .and(path("/plain"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                "<div class=rendered><h1>Plain</h1><article><p>x</p></article></div>",
            ),
        )
        .mount(&wiki)
        .await;
    let m = manifest(
        "reader",
        json!([topic("Закон Ома", "Физика", "zakon-oma", "done")]),
    );
    let app = spawn(Some(m), Some(&wiki.uri())).await;
    let (s, html) = get(&format!("{app}/reader/wiki?page=zakon-oma")).await;
    assert_eq!(s, 200, "{html}");
    assert!(html.contains("Источники"), "{html}");
    assert!(
        html.contains("href=\"/reader?book=phys_2026-10&amp;path=%D0%97%D0%B0%D0%BA%D0%BE%D0%BD_%D0%9E%D0%BC%D0%B0\""),
        "{html}"
    );
    // Обычная страница вики — без блока источников.
    let (_, plain) = get(&format!("{app}/reader/wiki?page=plain")).await;
    assert!(!plain.contains("reader-refs"), "{plain}");
}
