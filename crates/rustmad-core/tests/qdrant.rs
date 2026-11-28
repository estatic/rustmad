use rustmad_core::lexical::SparseVector;
use rustmad_core::qdrant::{Point, PointId, QdrantClient, QdrantError, Schema};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn collection_info(size: u64) -> serde_json::Value {
    json!({
        "result": {"status": "green", "config": {"params": {"vectors": {"size": size, "distance": "Cosine"}}}},
        "status": "ok", "time": 0.0
    })
}

#[tokio::test]
async fn ensure_collection_creates() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/collections/docs"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"status": {"error": "Not found"}})),
        )
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/collections/docs"))
        .and(body_json(
            // Память (2026-11-25, 8,4 млн точек: 6,7 → 2,4 ГБ): векторы и индекс bm25
            // на диске, в RAM — только бинарное квантование (2 бита).
            json!({"vectors": {"dense": {"size": 768, "distance": "Cosine", "on_disk": true}},
                   "sparse_vectors": {"bm25": {"modifier": "idf", "index": {"on_disk": true}}},
                   "quantization_config": {"binary": {"encoding": "two_bits", "always_ram": true}},
                   "optimizers_config": {"max_segment_size": 2000000}}),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": true, "status": "ok"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let schema = QdrantClient::new(&server.uri())
        .ensure_collection("docs", 768)
        .await
        .unwrap();
    assert_eq!(schema, Schema::Hybrid);
}

#[tokio::test]
async fn ensure_collection_keeps_existing_collection_with_same_dim() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/collections/docs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(collection_info(768)))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    let schema = QdrantClient::new(&server.uri())
        .ensure_collection("docs", 768)
        .await
        .unwrap();
    assert_eq!(schema, Schema::Dense);
}

#[tokio::test]
async fn ensure_collection_rejects_existing_collection_with_other_dim() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/collections/docs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(collection_info(384)))
        .mount(&server)
        .await;

    let err = QdrantClient::new(&server.uri())
        .ensure_collection("docs", 768)
        .await
        .unwrap_err();

    assert!(
        matches!(
            err,
            QdrantError::DimMismatch {
                expected: 768,
                actual: 384,
                ..
            }
        ),
        "got: {err}"
    );
}

#[tokio::test]
async fn upsert_sends_points_and_waits() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/collections/docs/points"))
        .and(query_param("wait", "true"))
        .and(body_json(json!({"points": [
            {"id": 7, "vector": [0.5, 0.25], "payload": {"title": "Water"}},
            {"id": "0b9e5f3c-1c84-4b5e-9a6e-2f2d6f6b1a11", "vector": [1.0, 0.0], "payload": {}}
        ]})))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"result": {"status": "completed"}, "status": "ok"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let points = vec![
        Point {
            id: PointId::Num(7),
            vector: vec![0.5, 0.25],
            payload: json!({"title": "Water"}),
            sparse: None,
        },
        Point {
            id: PointId::Uuid("0b9e5f3c-1c84-4b5e-9a6e-2f2d6f6b1a11".into()),
            vector: vec![1.0, 0.0],
            payload: json!({}),
            sparse: None,
        },
    ];
    QdrantClient::new(&server.uri())
        .upsert("docs", points)
        .await
        .unwrap();
}

#[tokio::test]
async fn search_returns_hits_with_payload() {
    let server = MockServer::start().await;
    let filter = json!({"must": [{"key": "source", "match": {"value": "wiki"}}]});
    Mock::given(method("POST"))
        .and(path("/collections/docs/points/query"))
        .and(body_json(json!({"query": [0.5, 0.25], "limit": 2, "with_payload": true, "filter": filter})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "result": {"points": [
                {"id": 7, "version": 1, "score": 0.93, "payload": {"title": "Water"}},
                {"id": "0b9e5f3c-1c84-4b5e-9a6e-2f2d6f6b1a11", "version": 1, "score": 0.5, "payload": {"title": "Ice"}}
            ]},
            "status": "ok"
        })))
        .mount(&server)
        .await;

    let hits = QdrantClient::new(&server.uri())
        .search("docs", vec![0.5, 0.25], 2, Some(filter.clone()))
        .await
        .unwrap();

    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].id, PointId::Num(7));
    assert!((hits[0].score - 0.93).abs() < 1e-6);
    assert_eq!(hits[0].payload["title"], "Water");
    assert_eq!(
        hits[1].id,
        PointId::Uuid("0b9e5f3c-1c84-4b5e-9a6e-2f2d6f6b1a11".into())
    );
}

#[tokio::test]
async fn search_without_filter_omits_filter_field() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/docs/points/query"))
        .and(body_json(
            json!({"query": [0.5], "limit": 5, "with_payload": true}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"result": {"points": []}, "status": "ok"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let hits = QdrantClient::new(&server.uri())
        .search("docs", vec![0.5], 5, None)
        .await
        .unwrap();

    assert!(hits.is_empty());
}

#[tokio::test]
async fn server_error_status_is_reported_with_body() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/collections/docs/points"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;

    let err = QdrantClient::new(&server.uri())
        .upsert("docs", vec![])
        .await
        .unwrap_err();

    match err {
        QdrantError::Status { status, body } => {
            assert_eq!(status, 500);
            assert!(body.contains("boom"));
        }
        other => panic!("expected Status, got: {other}"),
    }
}

#[tokio::test]
async fn unreachable_qdrant_is_unavailable_error_naming_url() {
    let err = QdrantClient::new("http://127.0.0.1:1")
        .ensure_collection("docs", 768)
        .await
        .unwrap_err();

    assert!(matches!(err, QdrantError::Unavailable { .. }), "got: {err}");
    assert!(err.to_string().contains("127.0.0.1:1"), "got: {err}");
}

/// Живой Qdrant: `RUSTMAD_TEST_QDRANT_URL=http://10.10.0.119:6333 cargo test -- --ignored`
#[tokio::test]
#[ignore = "needs live Qdrant (RUSTMAD_TEST_QDRANT_URL)"]
async fn upsert_then_search_returns_hit() {
    let url = std::env::var("RUSTMAD_TEST_QDRANT_URL").expect("set RUSTMAD_TEST_QDRANT_URL");
    let client = QdrantClient::new(&url);
    let name = format!("rustmad_test_{}", std::process::id());

    client.ensure_collection(&name, 4).await.unwrap();
    client.ensure_collection(&name, 4).await.unwrap();
    client
        .upsert(
            &name,
            vec![
                Point {
                    id: PointId::Num(1),
                    vector: vec![1.0, 0.0, 0.0, 0.0],
                    payload: json!({"title": "A"}),
                    sparse: Some(rustmad_core::lexical::doc_vector("уран", &[])),
                },
                Point {
                    id: PointId::Num(2),
                    vector: vec![0.0, 1.0, 0.0, 0.0],
                    payload: json!({"title": "B"}),
                    sparse: Some(rustmad_core::lexical::doc_vector("реактор", &[])),
                },
            ],
        )
        .await
        .unwrap();
    let hits = client
        .search_hybrid(
            &name,
            vec![0.0, 0.9, 0.1, 0.0],
            rustmad_core::lexical::query_vector("реактор"),
            1,
            10,
        )
        .await;
    let schema = client.collection_schema(&name).await;
    client.delete_collection(&name).await.unwrap();
    assert_eq!(schema.unwrap(), Schema::Hybrid);

    let hits = hits.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, PointId::Num(2));
    assert_eq!(hits[0].payload["title"], "B");
}

#[tokio::test]
async fn unsafe_collection_name_is_rejected_without_request() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let client = QdrantClient::new(&server.uri());

    for bad in [
        "../collections",
        "docs/points",
        "a?wait=false",
        "a#b",
        "",
        "with space",
        "x%2F",
    ] {
        let err = client.ensure_collection(bad, 4).await.unwrap_err();
        assert!(
            matches!(err, QdrantError::InvalidName(_)),
            "{bad:?} → {err}"
        );
        let err = client.search(bad, vec![0.5], 1, None).await.unwrap_err();
        assert!(
            matches!(err, QdrantError::InvalidName(_)),
            "{bad:?} → {err}"
        );
        let err = client.upsert(bad, vec![]).await.unwrap_err();
        assert!(
            matches!(err, QdrantError::InvalidName(_)),
            "{bad:?} → {err}"
        );
        let err = client.delete_collection(bad).await.unwrap_err();
        assert!(
            matches!(err, QdrantError::InvalidName(_)),
            "{bad:?} → {err}"
        );
    }
    let too_long = "a".repeat(256);
    assert!(matches!(
        client.ensure_collection(&too_long, 4).await.unwrap_err(),
        QdrantError::InvalidName(_)
    ));
}

fn uid(s: &str) -> PointId {
    PointId::Uuid(s.to_string())
}

#[tokio::test]
async fn get_points_returns_payloads_without_vectors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/docs/points"))
        .and(body_json(
            json!({"ids": ["a", "b"], "with_payload": true, "with_vector": false}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "result": [{"id": "a", "payload": {"k": 1}}], "status": "ok", "time": 0.0
        })))
        .expect(1)
        .mount(&server)
        .await;

    let found = QdrantClient::new(&server.uri())
        .get_points("docs", &[uid("a"), uid("b")])
        .await
        .unwrap();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, uid("a"));
    assert_eq!(found[0].payload, json!({"k": 1}));
}

#[tokio::test]
async fn get_points_with_no_ids_sends_nothing() {
    let server = MockServer::start().await;
    let found = QdrantClient::new(&server.uri())
        .get_points("docs", &[])
        .await
        .unwrap();
    assert!(found.is_empty());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn set_payloads_sends_one_batch_with_wait() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/docs/points/batch"))
        .and(query_param("wait", "true"))
        .and(body_json(json!({"operations": [
            {"set_payload": {"payload": {"sources": [1]}, "points": ["a"]}},
            {"set_payload": {"payload": {"sources": [2]}, "points": ["b"]}}
        ]})))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": [], "status": "ok"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    QdrantClient::new(&server.uri())
        .set_payloads(
            "docs",
            vec![
                (uid("a"), json!({"sources": [1]})),
                (uid("b"), json!({"sources": [2]})),
            ],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn delete_points_by_ids_with_wait() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/docs/points/delete"))
        .and(query_param("wait", "true"))
        .and(body_json(json!({"points": ["a", 7]})))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": {}, "status": "ok"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    QdrantClient::new(&server.uri())
        .delete_points("docs", &[uid("a"), PointId::Num(7)])
        .await
        .unwrap();
}

#[tokio::test]
async fn scroll_pages_with_filter_and_payload_keys() {
    let server = MockServer::start().await;
    let filter = json!({"must": [{"key": "sources[].series", "match": {"value": "s"}}]});
    Mock::given(method("POST"))
        .and(path("/collections/docs/points/scroll"))
        .and(body_json(json!({
            "filter": filter, "limit": 2, "offset": "b",
            "with_payload": ["sources"], "with_vector": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "result": {"points": [{"id": "b", "payload": {"sources": []}}], "next_page_offset": null},
            "status": "ok"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let (points, next) = QdrantClient::new(&server.uri())
        .scroll("docs", filter.clone(), 2, Some(uid("b")), &["sources"])
        .await
        .unwrap();

    assert_eq!(points.len(), 1);
    assert_eq!(points[0].id, uid("b"));
    assert_eq!(next, None);
}

#[tokio::test]
async fn transient_errors_are_retried() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/collections/docs/points"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/collections/docs/points"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": {}})))
        .expect(1)
        .mount(&server)
        .await;

    QdrantClient::new(&server.uri())
        .with_retry(rustmad_core::embed::RetryPolicy {
            max_attempts: 3,
            base_delay: std::time::Duration::from_millis(1),
        })
        .upsert("docs", vec![])
        .await
        .unwrap();
}

#[tokio::test]
async fn client_errors_are_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/collections/docs/points"))
        .respond_with(ResponseTemplate::new(400).set_body_string("bad vector"))
        .expect(1)
        .mount(&server)
        .await;

    let err = QdrantClient::new(&server.uri())
        .upsert("docs", vec![])
        .await
        .unwrap_err();

    assert!(
        matches!(err, QdrantError::Status { status: 400, .. }),
        "{err}"
    );
}

fn hybrid_info(size: u64) -> serde_json::Value {
    json!({
        "result": {"status": "green", "config": {"params": {
            "vectors": {"dense": {"size": size, "distance": "Cosine"}},
            "sparse_vectors": {"bm25": {"modifier": "idf"}}
        }}},
        "status": "ok"
    })
}

/// B.6: коллекция с именованными векторами — гибридная; размер проверяется у `dense`.
#[tokio::test]
async fn ensure_collection_recognizes_hybrid_and_checks_dense_dim() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/collections/docs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(hybrid_info(768)))
        .mount(&server)
        .await;
    let client = QdrantClient::new(&server.uri());
    assert_eq!(
        client.ensure_collection("docs", 768).await.unwrap(),
        Schema::Hybrid
    );
    assert_eq!(
        client.collection_schema("docs").await.unwrap(),
        Schema::Hybrid
    );
    let err = client.ensure_collection("docs", 384).await.unwrap_err();
    assert!(
        matches!(
            err,
            QdrantError::DimMismatch {
                expected: 384,
                actual: 768,
                ..
            }
        ),
        "{err}"
    );
}

#[tokio::test]
async fn collection_schema_of_plain_collection_is_dense() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/collections/docs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(collection_info(768)))
        .mount(&server)
        .await;
    let client = QdrantClient::new(&server.uri());
    assert_eq!(
        client.collection_schema("docs").await.unwrap(),
        Schema::Dense
    );
}

/// B.6: точка с разреженным вектором уходит с именованными векторами.
#[tokio::test]
async fn upsert_sends_named_vectors_for_hybrid_point() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/collections/docs/points"))
        .and(body_json(json!({"points": [
            {"id": 7, "vector": {"dense": [0.5, 0.25], "bm25": {"indices": [3, 9], "values": [1.0, 2.0]}},
             "payload": {}}
        ]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": {}, "status": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    QdrantClient::new(&server.uri())
        .upsert(
            "docs",
            vec![Point {
                id: PointId::Num(7),
                vector: vec![0.5, 0.25],
                payload: json!({}),
                sparse: Some(SparseVector {
                    indices: vec![3, 9],
                    values: vec![1.0, 2.0],
                }),
            }],
        )
        .await
        .unwrap();
}

/// B.6: гибридный запрос — два prefetch (dense, bm25) и слияние RRF.
/// Смысловой prefetch идёт по квантованию с пересчётом: oversampling 2 (recall@10 0,82 → 0,94).
#[tokio::test]
async fn search_hybrid_sends_prefetch_and_rrf() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/docs/points/query"))
        .and(body_json(json!({
            "prefetch": [
                {"query": [0.5, 0.25], "using": "dense", "limit": 20, "params": {"quantization": {"rescore": true, "oversampling": 2.0}}},
                {"query": {"indices": [3], "values": [1.0]}, "using": "bm25", "limit": 20}
            ],
            "query": {"fusion": "rrf"},
            "limit": 5,
            "with_payload": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "result": {"points": [{"id": 1, "score": 0.5, "payload": {"t": 1}}]}, "status": "ok"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let hits = QdrantClient::new(&server.uri())
        .search_hybrid(
            "docs",
            vec![0.5, 0.25],
            SparseVector {
                indices: vec![3],
                values: vec![1.0],
            },
            5,
            20,
        )
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
}

/// Запрос без значимых слов: только смысловой prefetch.
#[tokio::test]
async fn search_hybrid_without_terms_uses_dense_only() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/docs/points/query"))
        .and(body_json(json!({
            "prefetch": [{"query": [1.0], "using": "dense", "limit": 10, "params": {"quantization": {"rescore": true, "oversampling": 2.0}}}],
            "query": {"fusion": "rrf"},
            "limit": 3,
            "with_payload": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "result": {"points": []}, "status": "ok"
        })))
        .expect(1)
        .mount(&server)
        .await;
    QdrantClient::new(&server.uri())
        .search_hybrid(
            "docs",
            vec![1.0],
            SparseVector {
                indices: vec![],
                values: vec![],
            },
            3,
            10,
        )
        .await
        .unwrap();
}
