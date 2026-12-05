use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn_app(embed_url: &str, qdrant_url: &str) -> String {
    let cfg = ProviderCfg {
        base_url: embed_url.to_string(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "nomic-embed-text").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let search = SearchService::new(QdrantClient::new(qdrant_url), embedder);
    let state = AppState::new(Arc::new(search)).with_lang(rustmad_core::i18n::Lang::Ru);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn embed_server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": [{"index": 0, "embedding": [0.5, 0.25]}]})),
        )
        .mount(&s)
        .await;
    s
}

/// Точка в формате 1.8: заголовок, серия и URL — в первом источнике.
fn point(score: f32, title: &str, text: &str) -> Value {
    json!({"id": 1, "version": 0, "score": score, "payload": {
    "type": "zim", "content_hash": "h", "text": text,
    "sources": [
        {"series": "books.zim", "zim_uuid": "u", "url": format!("{title}.html"), "title": title},
        {"series": "other", "zim_uuid": "o", "url": "x.html", "title": "X"}
    ]}})
}

async fn qdrant_with(collection: &str, points: Vec<Value>) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/collections/{collection}/points/query")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": {"points": points}})),
        )
        .mount(&s)
        .await;
    s
}

async fn get(url: &str) -> (u16, Value) {
    let resp = reqwest::get(url).await.unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap())
}

#[tokio::test]
async fn search_endpoint_returns_hits() {
    let embed = embed_server().await;
    let qdrant = qdrant_with(
        "books",
        vec![
            point(0.9, "Water", "Water boils."),
            point(0.5, "Ice", "Ice melts."),
        ],
    )
    .await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;

    let (status, body) = get(&format!("{app}/search?q=water&top_k=2&collection=books")).await;

    assert_eq!(status, 200);
    assert_eq!(
        body,
        json!({"hits": [
            {"score": 0.9, "title": "Water", "source": "books.zim", "url": "Water.html", "snippet": "Water boils."},
            {"score": 0.5, "title": "Ice", "source": "books.zim", "url": "Ice.html", "snippet": "Ice melts."}
        ]})
    );
    // Первым идёт чтение схемы (GET); запрос поиска — POST.
    let reqs = qdrant.received_requests().await.unwrap();
    let q = reqs.iter().find(|r| r.method.as_str() == "POST").unwrap();
    let sent: Value = serde_json::from_slice(&q.body).unwrap();
    assert_eq!(sent["limit"], 2);
    assert_eq!(sent["query"], json!([0.5, 0.25]));
    let e: Value =
        serde_json::from_slice(&embed.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(e["input"], json!(["search_query: water"]));
}

#[tokio::test]
async fn defaults_top_k_and_collection() {
    let embed = embed_server().await;
    let qdrant = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/library/points/query"))
        .and(body_partial_json(json!({"limit": 5})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": {"points": []}})))
        .expect(1)
        .mount(&qdrant)
        .await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;

    let (status, body) = get(&format!("{app}/search?q=water")).await;

    assert_eq!(status, 200);
    assert_eq!(body, json!({"hits": []}));
}

#[tokio::test]
async fn snippet_is_cut_on_char_boundary() {
    let embed = embed_server().await;
    let long = "Вада ".repeat(200);
    let qdrant = qdrant_with("library", vec![point(0.7, "Вада", &long)]).await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;

    let (_, body) = get(&format!("{app}/search?q=x")).await;

    let snippet = body["hits"][0]["snippet"].as_str().unwrap();
    assert!(snippet.ends_with('…'));
    assert!(
        snippet.chars().count() <= 301,
        "len {}",
        snippet.chars().count()
    );
}

#[tokio::test]
async fn bad_params_are_400_without_upstream_calls() {
    let embed = embed_server().await;
    let qdrant = qdrant_with("library", vec![]).await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;

    for query in [
        "q=",
        "q=%20%20",
        "q=x&top_k=0",
        "q=x&top_k=51",
        "q=x&collection=..%2Fetc",
        "q=x&top_k=abc",
        "",
    ] {
        let (status, body) = get(&format!("{app}/search?{query}")).await;
        assert_eq!(status, 400, "query {query:?} → {body}");
        assert!(body["error"].is_string(), "query {query:?} → {body}");
    }
    assert!(embed.received_requests().await.unwrap().is_empty());
    assert!(qdrant.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn embedding_provider_down_is_502() {
    let qdrant = qdrant_with("library", vec![]).await;
    let app = spawn_app("http://127.0.0.1:1", &qdrant.uri()).await;

    let (status, body) = get(&format!("{app}/search?q=x")).await;

    assert_eq!(status, 502);
    assert!(
        body["error"].as_str().unwrap().contains("embedding"),
        "{body}"
    );
}

#[tokio::test]
async fn qdrant_down_is_502() {
    let embed = embed_server().await;
    let app = spawn_app(&embed.uri(), "http://127.0.0.1:1").await;

    let (status, body) = get(&format!("{app}/search?q=x")).await;

    assert_eq!(status, 502);
    assert!(
        body["error"].as_str().unwrap().contains("vector store"),
        "{body}"
    );
}

#[tokio::test]
async fn missing_collection_is_404() {
    let embed = embed_server().await;
    let qdrant = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(404).set_body_json(
            json!({"status": {"error": "Not found: Collection `nope` doesn't exist!"}}),
        ))
        .mount(&qdrant)
        .await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;

    let (status, body) = get(&format!("{app}/search?q=x&collection=nope")).await;

    assert_eq!(status, 404);
    assert!(body["error"].as_str().unwrap().contains("nope"), "{body}");
}

#[tokio::test]
async fn upstream_errors_do_not_leak_internal_details() {
    let qdrant = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(500).set_body_string("panic at /var/db/qdrant/secret-path"),
        )
        .mount(&qdrant)
        .await;
    let embed = embed_server().await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;
    let (status, body) = get(&format!("{app}/search?q=x")).await;
    assert_eq!(status, 502);
    let msg = body["error"].as_str().unwrap();
    assert!(
        !msg.contains("secret-path") && !msg.contains(&qdrant.uri()),
        "leaks upstream detail: {msg}"
    );

    let app = spawn_app("http://127.0.0.1:1", &qdrant.uri()).await;
    let (_, body) = get(&format!("{app}/search?q=x")).await;
    let msg = body["error"].as_str().unwrap();
    assert!(!msg.contains("127.0.0.1:1"), "leaks provider URL: {msg}");
}

#[tokio::test]
async fn search_embeds_query_with_nomic_prefix() {
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(body_partial_json(json!({"input": ["search_query: water"]})))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": [{"index": 0, "embedding": [0.5, 0.25]}]})),
        )
        .mount(&embed)
        .await;
    let qdrant = qdrant_with("books", vec![point(0.9, "Water", "Water boils.")]).await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;

    let (status, _) = get(&format!("{app}/search?q=water&collection=books")).await;

    assert_eq!(status, 200, "query must be sent as `search_query: water`");
}

/// Qdrant с гибридной коллекцией: схема по GET и ответ на запрос с RRF.
async fn hybrid_qdrant(collection: &str, prefetches: usize, points: Vec<Value>) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/collections/{collection}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"result": {"config": {"params": {
                "vectors": {"dense": {"size": 2, "distance": "Cosine"}},
                "sparse_vectors": {"bm25": {"modifier": "idf"}}
            }}}}),
        ))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/collections/{collection}/points/query")))
        .and(body_partial_json(json!({"query": {"fusion": "rrf"}})))
        .and(move |r: &wiremock::Request| {
            let b: Value = serde_json::from_slice(&r.body).unwrap();
            b["prefetch"].as_array().map(|a| a.len()) == Some(prefetches)
        })
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": {"points": points}})),
        )
        .mount(&s)
        .await;
    s
}

/// B.6: гибридная коллекция ищется по смыслу и словам; счёт RRF уже в 0..1.
/// Схема запоминается: второй запрос не читает её снова (`expect(1)`).
#[tokio::test]
async fn hybrid_collection_uses_rrf_of_dense_and_bm25() {
    let embed = embed_server().await;
    let qdrant = hybrid_qdrant("books", 2, vec![point(0.5, "Реактор", "Ядерный реактор.")]).await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;
    for _ in 0..2 {
        let (status, body) = get(&format!(
            "{app}/search?q=%D1%80%D0%B5%D0%B0%D0%BA%D1%82%D0%BE%D1%80&collection=books"
        ))
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["hits"][0]["title"], "Реактор");
        assert_eq!(body["hits"][0]["score"], json!(0.5));
    }
}

/// Запрос из одних служебных слов: только смысловой список; счёт приводится к 0..1.
#[tokio::test]
async fn hybrid_query_without_terms_scales_single_list_score() {
    let embed = embed_server().await;
    let qdrant = hybrid_qdrant("books", 1, vec![point(0.5, "Реактор", "т")]).await;
    let app = spawn_app(&embed.uri(), &qdrant.uri()).await;
    let (status, body) = get(&format!(
        "{app}/search?q=%D1%87%D1%82%D0%BE&collection=books"
    ))
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["hits"][0]["score"], json!(1.0));
}
