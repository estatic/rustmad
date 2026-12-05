#![allow(clippy::result_large_err)]

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::ingest::{chunk_point_id, IngestCause, IngestOptions, IngestProgress, Ingestor};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::store::Store;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ARTICLES: usize = 66;
const SERIES: &str = "kiwix.wikibooks_be_all";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wikibooks_be_all_nopic_2017-02.zim")
}

fn opts(batch_articles: usize, embed_batch: usize) -> IngestOptions {
    IngestOptions {
        max_chars: 400,
        overlap: 50,
        batch_articles,
        embed_batch,
        dim: DIM as u64,
        ..IngestOptions::default()
    }
}

/// Мок-провайдер эмбеддингов и Qdrant в памяти.
async fn servers() -> (MockServer, FakeQdrant) {
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(FakeEmbeddings)
        .mount(&embed)
        .await;
    (embed, FakeQdrant::start().await)
}

fn embedder(url: &str) -> Embedder {
    let cfg = ProviderCfg {
        base_url: url.to_string(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    Embedder::new(&cfg, "nomic-embed-text").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    })
}

/// Точки коллекции `books`: (id, payload).
fn stored(qdrant: &FakeQdrant) -> Vec<(Value, Value)> {
    qdrant.points("books")
}

fn titles(points: &[(Value, Value)]) -> BTreeSet<String> {
    points
        .iter()
        .flat_map(|(_, p)| p["sources"].as_array().unwrap().clone())
        .map(|s| s["title"].as_str().unwrap().to_string())
        .collect()
}

async fn run_at(
    embed: &MockServer,
    qdrant_url: &str,
    o: IngestOptions,
    offset: usize,
    seen: &mut Vec<IngestProgress>,
) -> Result<IngestProgress, rustmad_core::ingest::IngestError> {
    let q = Store::from(QdrantClient::new(qdrant_url));
    let e = embedder(&embed.uri());
    Ingestor::new(&q, &e, o)
        .ingest_zim(&fixture(), "books", offset, |p| seen.push(p.clone()))
        .await
}

async fn run(
    embed: &MockServer,
    qdrant: &FakeQdrant,
    o: IngestOptions,
    offset: usize,
    seen: &mut Vec<IngestProgress>,
) -> Result<IngestProgress, rustmad_core::ingest::IngestError> {
    run_at(embed, &qdrant.uri(), o, offset, seen).await
}

#[tokio::test]
async fn ingest_small_zim_populates_qdrant() {
    let (embed, qdrant) = servers().await;
    let mut seen = Vec::new();

    let progress = run(&embed, &qdrant, opts(10, 8), 0, &mut seen)
        .await
        .unwrap();

    let points = stored(&qdrant);
    assert_eq!(progress.articles_total, ARTICLES);
    assert_eq!(progress.articles_done, ARTICLES);
    assert_eq!(progress.chunks_embedded as usize, points.len());
    assert_eq!(qdrant.upserted(), points.len(), "each point embedded once");
    assert_eq!(titles(&points).len(), ARTICLES);
    assert!(titles(&points).contains("Індыйская кухня"));

    for (id, pl) in &points {
        assert_eq!(pl["type"], "zim");
        let hash = pl["content_hash"].as_str().unwrap();
        assert_eq!(hash.len(), 64);
        assert_eq!(
            id,
            &json!(chunk_point_id(hash)),
            "id = UUIDv5(content_hash)"
        );
        for src in pl["sources"].as_array().unwrap() {
            assert_eq!(src["series"], SERIES);
            assert!(!src["zim_uuid"].as_str().unwrap().is_empty());
            assert!(!src["url"].as_str().unwrap().is_empty());
        }
        let text = pl["text"].as_str().unwrap();
        assert!(!text.is_empty() && text.chars().count() <= 400);
    }

    let done: Vec<usize> = seen.iter().map(|p| p.articles_done).collect();
    assert_eq!(done, vec![10, 20, 30, 40, 50, 60, 66]);
}

#[tokio::test]
async fn resume_from_offset_processes_only_remaining_articles() {
    let (embed, qdrant) = servers().await;
    let mut seen = Vec::new();

    let progress = run(&embed, &qdrant, opts(10, 8), 60, &mut seen)
        .await
        .unwrap();

    assert_eq!(progress.articles_done, ARTICLES);
    assert_eq!(titles(&stored(&qdrant)).len(), ARTICLES - 60);
    assert_eq!(seen.len(), 1);
}

#[tokio::test]
async fn failure_reports_resume_offset_and_keeps_progress() {
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(FakeEmbeddings)
        .up_to_n_times(1)
        .mount(&embed)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&embed)
        .await;
    let (_unused, qdrant) = servers().await;
    let mut seen = Vec::new();

    let err = run(&embed, &qdrant, opts(10, 10_000), 0, &mut seen)
        .await
        .unwrap_err();

    assert_eq!(err.resume_offset, 10);
    assert_eq!(err.progress.articles_done, 10);
    assert_eq!(
        seen.iter().map(|p| p.articles_done).collect::<Vec<_>>(),
        vec![10]
    );
    assert!(err.to_string().contains("10"), "got: {err}");
}

#[tokio::test]
async fn point_ids_are_stable_across_runs() {
    let ids = |points: Vec<(Value, Value)>| -> BTreeSet<String> {
        points.iter().map(|(id, _)| id.to_string()).collect()
    };
    let (e1, q1) = servers().await;
    let (e2, q2) = servers().await;

    run(&e1, &q1, opts(10, 8), 0, &mut Vec::new())
        .await
        .unwrap();
    run(&e2, &q2, opts(25, 3), 0, &mut Vec::new())
        .await
        .unwrap();

    assert_eq!(ids(stored(&q1)), ids(stored(&q2)));
}

#[tokio::test]
async fn offset_past_end_does_nothing() {
    let (embed, qdrant) = servers().await;

    let progress = run(&embed, &qdrant, opts(10, 8), 1000, &mut Vec::new())
        .await
        .unwrap();

    assert_eq!(progress.articles_done, ARTICLES);
    assert_eq!(qdrant.upserted(), 0);
}

#[tokio::test]
async fn invalid_options_fail_before_any_request() {
    let (embed, _) = servers().await;
    let bad = IngestOptions {
        max_chars: 100,
        overlap: 100,
        ..opts(10, 8)
    };

    // Недоступный Qdrant: любой запрос к нему дал бы ошибку Qdrant, а не Chunk.
    let err = run_at(&embed, "http://127.0.0.1:1", bad, 0, &mut Vec::new())
        .await
        .unwrap_err();

    assert_eq!(err.resume_offset, 0);
    assert!(matches!(err.cause, IngestCause::Chunk(_)), "got: {err}");
    assert!(embed.received_requests().await.unwrap().is_empty());
}

/// Живые Qdrant + провайдер:
/// `RUSTMAD_TEST_QDRANT_URL=http://10.10.0.119:6333 RUSTMAD_TEST_EMBED_URL=http://10.10.0.143:11434 cargo test -- --ignored`
#[tokio::test]
#[ignore = "needs live Qdrant and embedding provider"]
async fn live_ingest_then_search_finds_article() {
    let q = Store::from(QdrantClient::new(
        &std::env::var("RUSTMAD_TEST_QDRANT_URL").unwrap(),
    ));
    let cfg = ProviderCfg {
        base_url: std::env::var("RUSTMAD_TEST_EMBED_URL").unwrap(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let e = Embedder::new(&cfg, "nomic-embed-text");
    let name = format!("rustmad_test_ingest_{}", std::process::id());
    let o = IngestOptions {
        dim: 768,
        ..IngestOptions::default()
    };

    let progress = Ingestor::new(&q, &e, o)
        .ingest_zim(&fixture(), &name, 0, |_| {})
        .await;
    let query = e
        .embed_query("Індыйская кухня: стравы паўвострава Індастан")
        .await;
    let hits = match (&progress, query) {
        (Ok(_), Ok(v)) => q.search(&name, v, 3).await,
        _ => Ok(vec![]),
    };
    q.delete_collection(&name).await.unwrap();

    assert_eq!(progress.unwrap().articles_done, ARTICLES);
    let hits = hits.unwrap();
    let top: Vec<&str> = hits
        .iter()
        .map(|h| h.payload["sources"][0]["title"].as_str().unwrap())
        .collect();
    assert!(top.contains(&"Індыйская кухня"), "top-3: {top:?}");
}

/// B.6: новая коллекция гибридная — у каждой точки смысловой и BM25-вектор.
/// BM25 включает слова заголовка статьи.
#[tokio::test]
async fn new_collection_gets_hybrid_points_with_title_terms() {
    let (embed, qdrant) = servers().await;
    run(&embed, &qdrant, opts(10, 8), 0, &mut Vec::new())
        .await
        .unwrap();
    let points = stored(&qdrant);
    let vectors = qdrant.vectors("books");
    assert_eq!(vectors.len(), points.len());
    for ((_, v), (_, pl)) in vectors.iter().zip(&points) {
        assert_eq!(v["dense"].as_array().unwrap().len(), DIM);
        let idx: Vec<u64> = v["bm25"]["indices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect();
        let title = pl["sources"][0]["title"].as_str().unwrap();
        for t in rustmad_core::lexical::tokens(title) {
            let id = u64::from(rustmad_core::lexical::term_id(&t));
            assert!(idx.contains(&id), "title term {t:?} of {title:?} in bm25");
        }
    }
}

/// Старая коллекция (один вектор) пополняется в своей схеме — без BM25.
#[tokio::test]
async fn existing_dense_collection_keeps_plain_vectors() {
    let (embed, qdrant) = servers().await;
    qdrant.create_dense("books", DIM as u64);
    run(&embed, &qdrant, opts(10, 8), 0, &mut Vec::new())
        .await
        .unwrap();
    let vectors = qdrant.vectors("books");
    assert!(!vectors.is_empty());
    assert!(vectors.iter().all(|(_, v)| v.is_array()));
}
