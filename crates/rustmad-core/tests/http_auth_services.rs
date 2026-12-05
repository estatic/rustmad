use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::services::ServiceTarget;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn(state: AppState) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

fn base_state() -> AppState {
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
    AppState::new(Arc::new(search)).with_lang(rustmad_core::i18n::Lang::Ru)
}

async fn get(url: &str, auth: Option<&str>) -> (u16, Value) {
    let mut req = reqwest::Client::new().get(url);
    if let Some(a) = auth {
        req = req.header("authorization", a);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn token_set_requires_matching_bearer() {
    let app = spawn(base_state().with_api_token(Some("t0ken".into()))).await;

    for auth in [
        None,
        Some("Bearer wrong"),
        Some("Bearer t0ken2"),
        Some("Basic dDBrZW4="),
        Some("t0ken"),
    ] {
        let (status, body) = get(&format!("{app}/search?q="), auth).await;
        assert_eq!(status, 401, "auth {auth:?}");
        assert_eq!(body, json!({"error": "unauthorized"}));
    }
    let (status, _) = get(&format!("{app}/search?q="), Some("Bearer t0ken")).await;
    assert_eq!(
        status, 400,
        "correct token passes auth and reaches validation"
    );
}

#[tokio::test]
async fn services_endpoint_is_protected_too() {
    let app = spawn(base_state().with_api_token(Some("t0ken".into()))).await;

    let (status, _) = get(&format!("{app}/services"), None).await;

    assert_eq!(status, 401);
}

#[tokio::test]
async fn no_token_means_open_api() {
    let app = spawn(base_state()).await;

    let (status, _) = get(&format!("{app}/services"), None).await;

    assert_eq!(status, 200);
}

#[tokio::test]
async fn services_reports_up_down() {
    let qdrant = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/healthz"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&qdrant)
        .await;
    let provider = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&provider)
        .await;
    let broken = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&broken)
        .await;

    let targets = vec![
        ServiceTarget::new("qdrant", &qdrant.uri(), "/healthz"),
        ServiceTarget::new("provider", &provider.uri(), "/v1/models"),
        ServiceTarget::new("kiwix", "http://127.0.0.1:1", "/"),
        ServiceTarget::new("wiki", "", "/"),
        ServiceTarget::new("broken", &broken.uri(), "/"),
    ];
    let app = spawn(base_state().with_services(targets)).await;

    let (status, body) = get(&format!("{app}/services"), None).await;

    assert_eq!(status, 200);
    let got: Vec<(String, String)> = body["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_string(),
                s["status"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let expect = [
        ("qdrant", "up"),
        ("provider", "up"),
        ("kiwix", "down"),
        ("wiki", "not_configured"),
        ("broken", "down"),
    ];
    assert_eq!(
        got,
        expect.map(|(a, b)| (a.to_string(), b.to_string())).to_vec()
    );
    assert_eq!(body["services"][4]["detail"], "HTTP 503");
    assert_eq!(body["services"][2]["detail"], "unreachable");
}

#[test]
fn targets_from_config_cover_all_components() {
    let cfg = rustmad_core::config::Config::from_toml_str(
        r#"
        qdrant_url = "http://q:6333/"
        embed_model = "e"
        [provider]
        base_url = "http://p:11434/v1"
        model = "m"
        "#,
        |_| None,
    )
    .unwrap();

    let targets = rustmad_core::services::targets_from_config(&cfg);

    let urls: Vec<String> = targets
        .iter()
        .map(|t| format!("{}={}", t.name, t.probe_url()))
        .collect();
    assert_eq!(
        urls,
        vec![
            "qdrant=http://q:6333/healthz",
            "kiwix=",
            "wiki=",
            "provider=http://p:11434/v1/models"
        ]
    );
}

#[tokio::test]
async fn disk_index_replaces_qdrant_in_status() {
    let d = std::env::temp_dir().join(format!("rustmad-svc-idx-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let cfg = rustmad_core::config::Config::from_toml_str(
        &format!(
            "qdrant_url = \"http://q:6333/\"\nembed_model = \"e\"\n[provider]\nbase_url = \"http://p\"\nmodel = \"m\"\n[index]\nbackend = \"disk\"\ndir = \"{}\"\n",
            d.display()
        ),
        |_| None,
    )
    .unwrap();
    let targets = rustmad_core::services::targets_from_config(&cfg);
    assert!(targets.iter().all(|t| t.name != "qdrant"));
    let idx: Vec<_> = targets
        .iter()
        .filter(|t| t.name == "index")
        .cloned()
        .collect();
    assert_eq!(idx.len(), 1);
    let st = rustmad_core::services::check_all(&reqwest::Client::new(), &idx).await;
    assert_eq!(st[0].status, "up");
    assert_eq!(
        st[0].detail.as_deref(),
        Some("@@srv.t034@@"),
        "localized by the page layer"
    );
    let _ = std::fs::remove_dir_all(&d);
}
