use rustmad_fetch::config::Config;
use rustmad_fetch::queue::Queue;
use rustmad_fetch::runner::{Bus, Service};
use rustmad_fetch::task::{Request, State};
use rustmad_fetch::AppState;
use std::sync::Arc;

const TOKEN: &str = "fetch-secret-token-0123456789abcdef";

struct NoBus;
impl Bus for NoBus {
    fn task_state(&self, _: &str, _: &str, _: Option<serde_json::Value>) {}
    fn event(&self, _: &str, _: serde_json::Value) {}
}

async fn serve() -> (String, Arc<Service>, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::parse("").unwrap();
    cfg.token = TOKEN.into();
    cfg.root = d.path().join("data");
    cfg.state_dir = d.path().join("state");
    let cfg = Arc::new(cfg);
    let q = Queue::open(&cfg.state_dir).unwrap();
    // No runner: tasks stay queued.
    let svc = Service::new(cfg.clone(), q, Arc::new(NoBus));
    let state = Arc::new(AppState {
        cfg,
        svc: svc.clone(),
        presence: None,
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    let app = rustmad_fetch::http::router(state);
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{a}"), svc, d)
}

#[tokio::test]
async fn http_queue_and_cancel() {
    let (base, svc, _d) = serve().await;
    let c = reqwest::Client::new();
    assert_eq!(
        c.get(format!("{base}/api/queue"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        c.get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    svc.handle(
        "maps",
        Request::Download {
            r#ref: "a".into(),
            url: "https://user:pw@h/a".into(),
            dest: "a".into(),
            label: None,
        },
    );
    let r = c
        .get(format!("{base}/api/queue"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    assert!(!text.contains("pw"), "no login in the queue answer: {text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let id = v[0]["id"].as_u64().unwrap();
    assert_eq!(v[0]["url"], "https://h/a");
    let del = |id: u64| {
        c.delete(format!("{base}/api/tasks/{id}"))
            .bearer_auth(TOKEN)
            .send()
    };
    assert_eq!(del(id).await.unwrap().status(), 204);
    assert_eq!(svc.snapshot()[0].state, State::Cancelled);
    assert_eq!(del(id).await.unwrap().status(), 404);
    assert_eq!(del(999).await.unwrap().status(), 404);
}

#[tokio::test]
async fn fragment_no_inline_script() {
    let (base, _svc, _d) = serve().await;
    let html = reqwest::Client::new()
        .get(format!("{base}/ui/"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("id=\"fetch-queue\""), "{html}");
    for part in html.split("<script").skip(1) {
        let tag = part.split('>').next().unwrap();
        assert!(tag.contains("src=\"/c/fetch/"), "{tag}");
        assert!(part[tag.len() + 1..].trim_start().starts_with("</script>"));
    }
}

#[test]
fn catalogs_have_the_same_keys() {
    let en: std::collections::BTreeMap<String, String> =
        toml::from_str(include_str!("../locales/en.toml")).unwrap();
    let ru: std::collections::BTreeMap<String, String> =
        toml::from_str(include_str!("../locales/ru.toml")).unwrap();
    assert_eq!(en.keys().collect::<Vec<_>>(), ru.keys().collect::<Vec<_>>());
}

#[test]
fn manifest_is_valid() {
    let m = rustmad_fetch::manifest::manifest("http://127.0.0.1:8097");
    let raw = serde_json::to_vec(&m).unwrap();
    let back = rustmad_component::manifest::parse(&raw).unwrap();
    assert_eq!(back.id, "fetch");
    assert_eq!(back.menu[0].key, Some('d'));
}
