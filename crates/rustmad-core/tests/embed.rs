use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{EmbedError, Embedder, RetryPolicy};
use serde_json::json;
use std::time::Duration;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn provider(base_url: &str, api_key: Option<&str>) -> ProviderCfg {
    ProviderCfg {
        base_url: base_url.to_string(),
        model: "llama3.1".to_string(),
        api_key: api_key.map(str::to_string),
        ..Default::default()
    }
}

fn fast_retry(max_attempts: u32) -> RetryPolicy {
    RetryPolicy {
        max_attempts,
        base_delay: Duration::from_millis(1),
    }
}

fn embedding_response(vectors: &[(usize, Vec<f32>)]) -> serde_json::Value {
    let data: Vec<_> = vectors
        .iter()
        .map(|(i, v)| json!({"object": "embedding", "index": i, "embedding": v}))
        .collect();
    json!({"object": "list", "model": "nomic-embed-text", "data": data})
}

fn texts(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn embed_returns_vectors_of_dim() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(body_json(
            json!({"model": "nomic-embed-text", "input": ["water", "ice"]}),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(embedding_response(&[
                (0, vec![0.5; 768]),
                (1, vec![0.25; 768]),
            ])),
        )
        .expect(1)
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "nomic-embed-text");
    let vectors = embedder.embed(&texts(&["water", "ice"])).await.unwrap();

    assert_eq!(vectors.len(), 2);
    assert!(vectors.iter().all(|v| v.len() == 768));
    assert_eq!(vectors[0][0], 0.5);
    assert_eq!(vectors[1][0], 0.25);
}

#[tokio::test]
async fn embed_orders_vectors_by_response_index() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(embedding_response(&[(1, vec![2.0]), (0, vec![1.0])])),
        )
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "m");
    let vectors = embedder.embed(&texts(&["a", "b"])).await.unwrap();

    assert_eq!(vectors, vec![vec![1.0], vec![2.0]]);
}

#[tokio::test]
async fn embed_sends_bearer_api_key_when_configured() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(header("authorization", "Bearer sk-test"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(embedding_response(&[(0, vec![1.0])])),
        )
        .expect(1)
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), Some("sk-test")), "m");
    embedder.embed(&texts(&["a"])).await.unwrap();
}

#[tokio::test]
async fn base_url_ending_in_v1_is_not_doubled() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(embedding_response(&[(0, vec![1.0])])),
        )
        .expect(1)
        .mount(&server)
        .await;

    let base = format!("{}/v1/", server.uri());
    let embedder = Embedder::new(&provider(&base, None), "m");
    embedder.embed(&texts(&["a"])).await.unwrap();
}

#[tokio::test]
async fn empty_input_makes_no_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "m");
    let vectors = embedder.embed(&[]).await.unwrap();

    assert!(vectors.is_empty());
}

#[tokio::test]
async fn retries_server_error_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(500).set_body_string("model loading"))
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(embedding_response(&[(0, vec![1.0])])),
        )
        .expect(1)
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "m").with_retry(fast_retry(3));
    let vectors = embedder.embed(&texts(&["a"])).await.unwrap();

    assert_eq!(vectors, vec![vec![1.0]]);
}

#[tokio::test]
async fn gives_up_after_max_attempts_with_last_status() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(503).set_body_string("busy"))
        .expect(3)
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "m").with_retry(fast_retry(3));
    let err = embedder.embed(&texts(&["a"])).await.unwrap_err();

    match err {
        EmbedError::Status {
            status,
            body,
            attempts,
        } => {
            assert_eq!(status, 503);
            assert_eq!(attempts, 3);
            assert!(body.contains("busy"));
        }
        other => panic!("expected Status, got: {other}"),
    }
}

#[tokio::test]
async fn rate_limit_is_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(embedding_response(&[(0, vec![1.0])])),
        )
        .expect(1)
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "m").with_retry(fast_retry(3));
    embedder.embed(&texts(&["a"])).await.unwrap();
}

#[tokio::test]
async fn client_error_is_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(404).set_body_string("model \"nope\" not found"))
        .expect(1)
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "nope").with_retry(fast_retry(3));
    let err = embedder.embed(&texts(&["a"])).await.unwrap_err();

    assert!(
        matches!(
            err,
            EmbedError::Status {
                status: 404,
                attempts: 1,
                ..
            }
        ),
        "got: {err}"
    );
}

#[tokio::test]
async fn vector_count_mismatch_is_decode_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(embedding_response(&[(0, vec![1.0])])),
        )
        .mount(&server)
        .await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "m");
    let err = embedder.embed(&texts(&["a", "b"])).await.unwrap_err();

    assert!(matches!(err, EmbedError::Decode(_)), "got: {err}");
}

#[tokio::test]
async fn unreachable_provider_is_unavailable_after_retries() {
    let embedder =
        Embedder::new(&provider("http://127.0.0.1:1", None), "m").with_retry(fast_retry(2));
    let err = embedder.embed(&texts(&["a"])).await.unwrap_err();

    match &err {
        EmbedError::Unavailable { url, attempts, .. } => {
            assert!(url.contains("127.0.0.1:1"));
            assert_eq!(*attempts, 2);
        }
        other => panic!("expected Unavailable, got: {other}"),
    }
}

/// Живой провайдер: `RUSTMAD_TEST_EMBED_URL=http://10.10.0.143:11434 cargo test -- --ignored`
#[tokio::test]
#[ignore = "needs live provider (RUSTMAD_TEST_EMBED_URL)"]
async fn live_provider_returns_768_dim_vectors() {
    let url = std::env::var("RUSTMAD_TEST_EMBED_URL").expect("set RUSTMAD_TEST_EMBED_URL");
    let embedder = Embedder::new(&provider(&url, None), "nomic-embed-text");

    let vectors = embedder
        .embed(&texts(&["water boils at 100 C", "лёд тает"]))
        .await
        .unwrap();

    assert_eq!(vectors.len(), 2);
    assert!(vectors.iter().all(|v| v.len() == 768));
}

async fn expect_input(server: &MockServer, model: &str, input: Vec<&str>) {
    let data: Vec<(usize, Vec<f32>)> = (0..input.len()).map(|i| (i, vec![0.5; 4])).collect();
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(body_json(json!({"model": model, "input": input})))
        .respond_with(ResponseTemplate::new(200).set_body_json(embedding_response(&data)))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn nomic_documents_and_query_get_task_prefixes() {
    let server = MockServer::start().await;
    expect_input(
        &server,
        "nomic-embed-text",
        vec!["search_document: water", "search_document: ice"],
    )
    .await;
    expect_input(&server, "nomic-embed-text", vec!["search_query: water"]).await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "nomic-embed-text");
    let docs = embedder
        .embed_documents(&texts(&["water", "ice"]))
        .await
        .unwrap();
    let query = embedder.embed_query("water").await.unwrap();

    assert_eq!(docs.len(), 2);
    assert_eq!(query.len(), 4);
}

#[tokio::test]
async fn other_models_get_no_prefix() {
    let server = MockServer::start().await;
    expect_input(&server, "bge-m3", vec!["water"]).await;
    expect_input(&server, "bge-m3", vec!["ice"]).await;

    let embedder = Embedder::new(&provider(&server.uri(), None), "bge-m3");
    embedder.embed_documents(&texts(&["water"])).await.unwrap();
    embedder.embed_query("ice").await.unwrap();
}
