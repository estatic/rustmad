//! Меню на лету: пункты компонентов (план компонентов, задача 5; спека §7).

use rustmad_core::components::bus::Components;
use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;

const T: &str = "component-secret-token-0123456789abcdef";

fn manifest(id: &str, base: &str, menu: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "contract": 1, "id": id, "name": id, "version": "0.1.0",
        "base_url": base, "health": "/health", "menu": menu
    }))
    .unwrap()
}

/// `maps` — online, клавиша `o` (занята ядром), order 70;
/// `hello` — offline, клавиша `k`, order 5, путь `/hi`;
/// `ghost` — статус неизвестен, клавиша `k` (занята `hello`), order 80.
async fn spawn(name: &str, with_components: bool) -> String {
    let d = std::env::temp_dir().join(format!("rustmad-menu-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    let mut toml = String::new();
    for (id, port) in [("maps", 1), ("hello", 2), ("ghost", 3)] {
        toml.push_str(&format!(
            "[[component]]\nid = \"{id}\"\nbase_url = \"http://127.0.0.1:{port}\"\ntoken = \"{T}\"\n"
        ));
    }
    std::fs::write(&f, toml).unwrap();
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    r.accept_manifest(
        "maps",
        &manifest(
            "maps",
            "http://127.0.0.1:1",
            json!([{"label": "Карты", "path": "/", "key": "o", "order": 70}]),
        ),
    )
    .unwrap();
    r.accept_manifest(
        "hello",
        &manifest(
            "hello",
            "http://127.0.0.1:2",
            json!([{"label": "Привет <b>", "path": "/hi", "key": "k", "order": 5}]),
        ),
    )
    .unwrap();
    r.accept_manifest(
        "ghost",
        &manifest(
            "ghost",
            "http://127.0.0.1:3",
            json!([{"label": "Призрак", "path": "/", "key": "K", "order": 80}]),
        ),
    )
    .unwrap();
    r.set_status("maps", Status::Online);
    r.set_status("hello", Status::Offline);

    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let mut state = AppState::new(Arc::new(search)).with_lang(rustmad_core::i18n::Lang::Ru);
    if with_components {
        state = state.with_components(Arc::new(Components::new(r)));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn page(app: &str, path: &str) -> String {
    let r = reqwest::get(format!("{app}{path}")).await.unwrap();
    assert_eq!(r.status(), 200);
    r.text().await.unwrap()
}

/// Открывающий тег `<a …>` пункта меню с данным `href`.
fn tag<'a>(html: &'a str, href: &str) -> &'a str {
    let at = html
        .find(&format!("<a href=\"{href}\""))
        .unwrap_or_else(|| panic!("нет пункта {href}: {html}"));
    &html[at..at + html[at..].find('>').unwrap()]
}

#[tokio::test]
async fn online_component_in_menu() {
    let app = spawn("online", true).await;
    for path in ["/", "/ui/status", "/ui/catalog"] {
        let html = page(&app, path).await;
        let maps = tag(&html, "/c/maps/");
        assert!(!maps.contains("menu-off"), "{maps}");
        // После пунктов ядра, по order: hello (5), maps (70), ghost (80).
        let status = html.find("href=\"/ui/status\"").unwrap();
        let hello = html.find("href=\"/c/hello/hi\"").unwrap();
        let m = html.find("href=\"/c/maps/\"").unwrap();
        let ghost = html.find("href=\"/c/ghost/\"").unwrap();
        assert!(status < hello && hello < m && m < ghost, "{path}: порядок");
        assert!(html.contains(">Карты</a>"), "{html}");
        assert!(html.contains("Привет &lt;b&gt;"), "label escaped: {html}");
    }
}

#[tokio::test]
async fn offline_component_marked() {
    let app = spawn("offline", true).await;
    let html = page(&app, "/").await;
    for href in ["/c/hello/hi", "/c/ghost/"] {
        let t = tag(&html, href);
        assert!(t.contains("class=\"menu-off\""), "{t}");
        assert!(t.contains("title=\"недоступно\""), "{t}");
    }
    assert!(!tag(&html, "/c/maps/").contains("title="));
}

#[tokio::test]
async fn key_conflict_drops_accesskey() {
    let app = spawn("keys", true).await;
    let html = page(&app, "/").await;
    assert!(
        tag(&html, "/ui/ops").contains("accesskey=\"o\""),
        "ядро держит o"
    );
    assert!(
        !tag(&html, "/c/maps/").contains("accesskey"),
        "o занята ядром"
    );
    assert!(
        tag(&html, "/c/hello/hi").contains("accesskey=\"k\""),
        "первый получает k"
    );
    assert!(
        !tag(&html, "/c/ghost/").contains("accesskey"),
        "K = k занята hello"
    );
}

#[tokio::test]
async fn no_components_menu_unchanged() {
    let app = spawn("none", false).await;
    let html = page(&app, "/").await;
    assert!(!html.contains("/c/"), "{html}");
}

#[test]
fn component_page_marks_current_item() {
    let html = rustmad_core::ui::component_page(
        &[rustmad_core::ui::ComponentItem {
            href: "/c/maps/".into(),
            label: "Карты".into(),
            key: None,
            online: true,
        }],
        "Карты",
        "/c/maps/",
        "<p>x</p>",
    );
    assert!(tag(&html, "/c/maps/").contains("aria-current=\"page\""));
}
