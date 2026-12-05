//! Задача 2.3: страницы Sausagewiki → фрагменты → эмбеддинги → Qdrant (коллекция `wiki`).

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::ingest::{CleanupStatus, IngestOptions, Ingestor};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::store::Store;
use rustmad_core::wiki::WikiReader;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SITEMAP: &str = r#"<html><body><ul class="dense"
    ><li><a href="alpha">Альфа</a></li
    ><li><a href="beta-page">Beta page</a></li
></ul>
<footer><ul class="dense"
    ><li><a href=".">Home</a></li
    ><li><a href="_new">Create article</a></li
    ><li><a href="_sitemap">Sitemap</a></li
    ><li><a href="_changes">Recent changes</a></li
></ul></footer></body></html>"#;

fn page(body: &str) -> String {
    format!(
        r#"<html><body><form><input type=hidden name=base_revision value="3">
<textarea autocomplete=off name=body placeholder="Article goes here">{body}</textarea>
<textarea autocomplete=off class="shadow-control"></textarea></form></body></html>"#
    )
}

async fn wiki(alpha: &str) -> MockServer {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_sitemap"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(SITEMAP, "text/html"))
        .mount(&w)
        .await;
    Mock::given(method("GET"))
        .and(path("/alpha"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page(alpha), "text/html"))
        .mount(&w)
        .await;
    Mock::given(method("GET"))
        .and(path("/beta-page"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(page("Бета &amp; гамма &lt;b&gt;."), "text/html"),
        )
        .mount(&w)
        .await;
    w
}

async fn embed() -> MockServer {
    let e = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(FakeEmbeddings)
        .mount(&e)
        .await;
    e
}

fn embedder(url: &str) -> Embedder {
    let cfg = ProviderCfg {
        base_url: url.into(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    Embedder::new(&cfg, "nomic-embed-text").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    })
}

fn opts() -> IngestOptions {
    IngestOptions {
        dim: DIM as u64,
        ..IngestOptions::default()
    }
}

#[tokio::test]
async fn ingest_wiki_pages_searchable() {
    let (w, e, q) = (
        wiki("Альфа — первая статья.").await,
        embed().await,
        FakeQdrant::start().await,
    );
    let qc = Store::from(QdrantClient::new(&q.uri()));
    let em = embedder(&e.uri());

    let p = Ingestor::new(&qc, &em, opts())
        .ingest_wiki(&WikiReader::new(&w.uri()), "wiki", |_| {})
        .await
        .unwrap();

    assert_eq!(
        (p.articles_total, p.articles_done, p.chunks_embedded),
        (2, 2, 2)
    );
    assert_eq!(p.cleanup, CleanupStatus::Done);
    let texts: Vec<String> = q
        .points("wiki")
        .iter()
        .map(|(_, p)| p["text"].as_str().unwrap().to_string())
        .collect();
    assert!(
        texts.contains(&"Бета & гамма <b>.".to_string()),
        "{texts:?}"
    );

    let hits = SearchService::new(QdrantClient::new(&q.uri()), embedder(&e.uri()))
        .search("альфа", 5, "wiki")
        .await
        .unwrap();
    let alpha = hits
        .iter()
        .find(|h| h.title == "Альфа")
        .expect("alpha is searchable");
    assert_eq!(alpha.url, "/wiki/alpha");
    assert_eq!(alpha.source, "wiki");
}

#[tokio::test]
async fn edited_page_replaces_its_old_chunks() {
    let (e, q) = (embed().await, FakeQdrant::start().await);
    let qc = Store::from(QdrantClient::new(&q.uri()));
    let em = embedder(&e.uri());
    let ing = Ingestor::new(&qc, &em, opts());

    let w1 = wiki("Старый текст.").await;
    ing.ingest_wiki(&WikiReader::new(&w1.uri()), "wiki", |_| {})
        .await
        .unwrap();
    let w2 = wiki("Новый текст.").await;
    let p = ing
        .ingest_wiki(&WikiReader::new(&w2.uri()), "wiki", |_| {})
        .await
        .unwrap();

    assert_eq!((p.chunks_embedded, p.chunks_removed), (1, 1));
    let texts: Vec<String> = q
        .points("wiki")
        .iter()
        .map(|(_, p)| p["text"].as_str().unwrap().to_string())
        .collect();
    assert!(texts.contains(&"Новый текст.".to_string()));
    assert!(!texts.contains(&"Старый текст.".to_string()), "{texts:?}");
}

#[tokio::test]
async fn wiki_down_is_an_error_before_any_write() {
    let (e, q) = (embed().await, FakeQdrant::start().await);
    let qc = Store::from(QdrantClient::new(&q.uri()));
    let em = embedder(&e.uri());

    let err = Ingestor::new(&qc, &em, opts())
        .ingest_wiki(&WikiReader::new("http://127.0.0.1:1"), "wiki", |_| {})
        .await
        .unwrap_err();

    assert_eq!(err.resume_offset, 0);
    assert_eq!(q.upserted(), 0);
}

/// Живые Sausagewiki + Qdrant + провайдер:
/// `RUSTMAD_TEST_WIKI_URL=http://10.10.0.226:8080 RUSTMAD_TEST_QDRANT_URL=http://10.10.0.119:6333 RUSTMAD_TEST_EMBED_URL=http://10.10.0.143:11434 cargo test -- --ignored`
#[tokio::test]
#[ignore = "needs live Sausagewiki, Qdrant and embedding provider"]
async fn live_wiki_ingest_then_search() {
    let q = Store::from(QdrantClient::new(
        &std::env::var("RUSTMAD_TEST_QDRANT_URL").unwrap(),
    ));
    let em = embedder(&std::env::var("RUSTMAD_TEST_EMBED_URL").unwrap());
    let reader = WikiReader::new(&std::env::var("RUSTMAD_TEST_WIKI_URL").unwrap());
    let name = format!("rustmad_test_wiki_{}", std::process::id());
    let o = IngestOptions::default();

    let progress = Ingestor::new(&q, &em, o)
        .ingest_wiki(&reader, &name, |_| {})
        .await;
    let hits = SearchService::new(
        QdrantClient::new(&std::env::var("RUSTMAD_TEST_QDRANT_URL").unwrap()),
        embedder(&std::env::var("RUSTMAD_TEST_EMBED_URL").unwrap()),
    )
    .search("вторая версия", 3, &name)
    .await;
    q.delete_collection(&name).await.unwrap();

    let progress = progress.unwrap();
    assert!(progress.articles_total >= 1);
    let hits = hits.unwrap();
    assert!(
        hits.iter().any(|h| h.url == "/wiki/rustmad-test"),
        "{:?}",
        hits.iter().map(|h| (&h.title, &h.url)).collect::<Vec<_>>()
    );
}

/// Индекс после успешного импорта: число точек в коллекции `wiki`.
async fn indexed(q: &FakeQdrant, e: &MockServer) -> usize {
    let qc = Store::from(QdrantClient::new(&q.uri()));
    let em = embedder(&e.uri());
    let w = wiki("Альфа.").await;
    Ingestor::new(&qc, &em, opts())
        .ingest_wiki(&WikiReader::new(&w.uri()), "wiki", |_| {})
        .await
        .unwrap();
    q.points("wiki").len()
}

async fn ingest_from(server: &MockServer, q: &FakeQdrant, e: &MockServer) -> bool {
    let qc = Store::from(QdrantClient::new(&q.uri()));
    let em = embedder(&e.uri());
    Ingestor::new(&qc, &em, opts())
        .ingest_wiki(&WikiReader::new(&server.uri()), "wiki", |_| {})
        .await
        .is_err()
}

#[tokio::test]
async fn unexpected_markup_is_an_error_and_keeps_the_index() {
    let (e, q) = (embed().await, FakeQdrant::start().await);
    let before = indexed(&q, &e).await;
    assert!(before > 0);

    // Вёрстка списка изменилась: нет ul.dense.
    let no_list = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_sitemap"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("<html><p>login</p></html>", "text/html"),
        )
        .mount(&no_list)
        .await;
    assert!(
        ingest_from(&no_list, &q, &e).await,
        "missing list must be an error"
    );

    // Страница без textarea[name=body].
    let no_body = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_sitemap"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(SITEMAP, "text/html"))
        .mount(&no_body)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<html><p>x</p></html>", "text/html"))
        .mount(&no_body)
        .await;
    assert!(
        ingest_from(&no_body, &q, &e).await,
        "missing body must be an error"
    );

    // Пустой список статей.
    let empty = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_sitemap"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(r#"<ul class="dense"></ul>"#, "text/html"),
        )
        .mount(&empty)
        .await;
    assert!(
        ingest_from(&empty, &q, &e).await,
        "empty snapshot must not wipe the index"
    );

    assert_eq!(q.points("wiki").len(), before, "nothing deleted");
}

#[tokio::test]
async fn hostile_sitemap_links_are_skipped() {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_sitemap"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"<ul class="dense"><li><a href="alpha">A</a></li><li><a href="%2E%2E">x</a></li><li><a href="a%2Fb">x</a></li><li><a href="p?x=1">x</a></li><li><a href="p#f">x</a></li></ul>"#,
            "text/html",
        ))
        .mount(&w)
        .await;
    Mock::given(method("GET"))
        .and(path("/alpha"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(page("A."), "text/html"))
        .mount(&w)
        .await;

    let pages = WikiReader::new(&w.uri()).pages().await.unwrap();

    assert_eq!(
        pages.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>(),
        vec!["alpha"]
    );
    assert_eq!(
        w.received_requests().await.unwrap().len(),
        2,
        "sitemap + alpha only"
    );
}

#[tokio::test]
async fn wiki_reader_does_not_follow_redirects() {
    let other = MockServer::start().await;
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_sitemap"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"<ul class="dense"><li><a href="moved">M</a></li></ul>"#,
            "text/html",
        ))
        .mount(&w)
        .await;
    Mock::given(method("GET"))
        .and(path("/moved"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{}/steal", other.uri())),
        )
        .mount(&w)
        .await;

    assert!(WikiReader::new(&w.uri()).pages().await.is_err());
    assert!(
        other.received_requests().await.unwrap().is_empty(),
        "no request to another host"
    );
}
