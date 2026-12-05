//! Задача E.1: перевод статьи или страницы по запросу (мок LLM).
//! Перевод хранится в кэше переводов, помечен языком и индексируется отдельной серией.

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::ingest::{IngestOptions, Ingestor};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::store::Store;
use rustmad_core::translate::{self, Translator};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "zim:phys_2026-10/Закон_Ома";

fn provider(url: &str) -> ProviderCfg {
    ProviderCfg {
        base_url: url.into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    }
}

fn cache_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustmad-translate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn reply(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"role": "assistant", "content": text}}]
    }))
}

async fn llm(expect: u64) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply("<think>план</think>\n# Ohm's law\n\nOhm's law."))
        .expect(expect)
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn translate_caches() {
    // Короткий текст: один вызов (заголовок — первой строкой). Второй перевод
    // той же версии текста — из кэша, без вызовов модели; кэш переживает перезапуск.
    let s = llm(2).await;
    let dir = cache_dir("caches");
    let t = Translator::new(&provider(&s.uri()), dir.clone());
    let text = "Закон Ома — физический закон.";

    let (a, cached) = t.translate(KEY, "Закон Ома", text, "en").await.unwrap();
    assert!(!cached);
    assert_eq!(a.text, "Ohm's law.", "рассуждение модели вырезано");
    assert_eq!(a.title, "Ohm's law");

    let (b, cached) = t.translate(KEY, "Закон Ома", text, "en").await.unwrap();
    assert!(cached);
    assert_eq!(a, b);

    let restarted = Translator::new(&provider(&s.uri()), dir.clone());
    let (_, cached) = restarted
        .translate(KEY, "Закон Ома", text, "en")
        .await
        .unwrap();
    assert!(cached, "кэш на диске");

    // Источник изменился (новый ZIM) — перевод устарел, модель вызывается снова.
    let (_, cached) = t
        .translate(KEY, "Закон Ома", "Закон Ома — новый текст.", "en")
        .await
        .unwrap();
    assert!(!cached);
}

#[tokio::test]
async fn translate_marks_language() {
    let s = llm(1).await;
    let t = Translator::new(&provider(&s.uri()), cache_dir("marks"));
    let (tr, _) = t
        .translate(KEY, "Закон Ома", "Закон Ома — физический закон.", "en")
        .await
        .unwrap();
    assert_eq!(tr.lang, "en");
    assert_eq!(tr.source, KEY);
    assert_eq!(t.cached("en", &tr.key).as_ref(), Some(&tr));
    assert_eq!(
        t.cached("de", &tr.key),
        None,
        "другой язык — другой перевод"
    );

    // Модель получает целевой язык в промпте.
    let reqs = s.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert!(body.to_string().contains("en"), "{body}");

    // Индекс: отдельная серия перевода, язык в payload, адрес — читалка перевода.
    let (e, q) = (MockServer::start().await, FakeQdrant::start().await);
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(FakeEmbeddings)
        .mount(&e)
        .await;
    let qc = Store::from(QdrantClient::new(&q.uri()));
    let em = Embedder::new(&provider(&e.uri()), "emb").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let opts = IngestOptions {
        dim: DIM as u64,
        ..IngestOptions::default()
    };
    Ingestor::new(&qc, &em, opts)
        .ingest_source(Arc::new(translate::articles(&tr)), "library", 0, |_| {})
        .await
        .unwrap();
    let points = q.points("library");
    assert_eq!(points.len(), 1, "{points:?}");
    let src = &points[0].1["sources"][0];
    assert_eq!(src["lang"], "en", "{src}");
    // Серия своя у статьи: очистка серии не трогает другие переводы.
    assert_eq!(src["series"], format!("translation:en:{}", tr.key), "{src}");
    assert_eq!(src["title"], "Ohm's law", "{src}");
    assert_eq!(
        src["url"],
        format!("/reader/translation?lang=en&key={}", tr.key),
        "{src}"
    );
}

/// Короткий заголовок отдельно модель принимает за вопрос (live: llama3.1 ответила
/// фразой на смеси языков). Заголовок идёт первой строкой `# …` вместе с текстом.
/// Модель потеряла строку заголовка — заголовок остаётся исходным.
#[tokio::test]
async fn translate_title_rides_with_text() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply("Text only."))
        .expect(1)
        .mount(&s)
        .await;
    let t = Translator::new(&provider(&s.uri()), cache_dir("title"));
    let (tr, _) = t
        .translate(KEY, "Закон Ома", "Закон Ома — физический закон.", "en")
        .await
        .unwrap();
    assert_eq!(
        (tr.title.as_str(), tr.text.as_str()),
        ("Закон Ома", "Text only.")
    );
    let reqs = s.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    let user = body["messages"][1]["content"].as_str().unwrap();
    assert!(user.starts_with("# Закон Ома\n"), "{user}");
}

/// M4 (ревью v2): код языка без учёта регистра — один перевод на язык.
#[tokio::test]
async fn lang_code_case_insensitive() {
    let s = llm(1).await;
    let t = Translator::new(&provider(&s.uri()), cache_dir("case"));
    let (a, _) = t.translate(KEY, "Закон Ома", "Текст.", "EN").await.unwrap();
    assert_eq!(a.lang, "en");
    let (_, cached) = t.translate(KEY, "Закон Ома", "Текст.", "en").await.unwrap();
    assert!(cached, "EN и en — один кэш");
    assert!(t.cached("En", &a.key).is_some());
}

fn heading_translation() -> translate::Translation {
    translate::Translation {
        key: translate::cache_key("zim:b/A/X"),
        source: "zim:b/A/X".into(),
        lang: "en".into(),
        title: "Law".into(),
        text: "Intro.\n\n## History <b>\n\nText.\n\n### Details\n\nMore.".into(),
        model: "m".into(),
        source_hash: "h".into(),
    }
}

/// phase-m M3: читалка перевода показывает заголовки разделов, текст экранирован.
#[test]
fn translation_reader_renders_headings() {
    let html = rustmad_core::reader::render_translation(&heading_translation());
    assert!(html.contains("<h2>History &lt;b&gt;</h2>"), "{html}");
    assert!(html.contains("<h3>Details</h3>"), "{html}");
    assert!(html.contains("<p>Intro.</p>"), "{html}");
    assert!(!html.contains("##"), "{html}");
}

/// phase-m M3: в индекс перевод идёт без значков заголовков.
#[test]
fn translation_index_text_has_no_heading_marks() {
    use rustmad_core::ingest::ArticleSource;
    let a = translate::articles(&heading_translation())
        .article(0)
        .unwrap();
    assert_eq!(a.text, "Intro.\n\nHistory <b>\n\nText.\n\nDetails\n\nMore.");
}
