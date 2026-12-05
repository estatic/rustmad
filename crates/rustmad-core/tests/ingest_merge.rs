//! Задача 1.8: слияние знаний, уровень 1 — точные дубли и инкрементальное обновление серии.

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::ingest::{
    ArticleSource, CleanupStatus, IngestError, IngestOptions, IngestProgress, Ingestor, Resume,
    MAX_SOURCES,
};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::store::Store;
use rustmad_core::zim_reader::{Article, ZimError};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

const C: &str = "books";

/// Источник статей в памяти: серия, версия, дата и список (url, title, text).
#[derive(Clone)]
struct MemSource {
    series: String,
    version: String,
    date: Option<String>,
    /// Статья с этим индексом не читается (`ZimError::Read`).
    fail_at: Option<usize>,
    /// С этого индекса чтение — фатальная ошибка (задача останавливается, как при сбое).
    stop_at: Option<usize>,
    articles: Vec<(String, String, String)>,
}

/// Дата архива = строка версии: в тестах `v1` < `v2`, как даты `YYYY-MM-DD`.
fn src(series: &str, version: &str, articles: &[(&str, &str)]) -> MemSource {
    MemSource {
        series: series.into(),
        version: version.into(),
        date: Some(version.into()),
        fail_at: None,
        stop_at: None,
        articles: articles
            .iter()
            .map(|(url, text)| (url.to_string(), url.to_uppercase(), text.to_string()))
            .collect(),
    }
}

impl ArticleSource for MemSource {
    fn series(&self) -> &str {
        &self.series
    }
    fn version(&self) -> &str {
        &self.version
    }
    fn date(&self) -> Option<&str> {
        self.date.as_deref()
    }
    fn len(&self) -> usize {
        self.articles.len()
    }
    fn article(&self, index: usize) -> Result<Article, ZimError> {
        if self.stop_at.is_some_and(|s| index >= s) {
            return Err(ZimError::Open {
                path: "mem.zim".into(),
                msg: "gone".into(),
            });
        }
        if self.fail_at == Some(index) {
            return Err(ZimError::Read {
                path: "mem.zim".into(),
                msg: "corrupt cluster".into(),
            });
        }
        let (url, title, text) = self.articles[index].clone();
        Ok(Article {
            id: index as u32,
            title,
            url,
            text,
        })
    }
}

struct Env {
    embed: MockServer,
    qdrant: FakeQdrant,
}

impl Env {
    async fn new() -> Self {
        let embed = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/embeddings"))
            .respond_with(FakeEmbeddings)
            .mount(&embed)
            .await;
        Env {
            embed,
            qdrant: FakeQdrant::start().await,
        }
    }

    async fn ingest(&self, s: &MemSource) -> IngestProgress {
        self.ingest_at(s, 0).await
    }

    async fn ingest_at(&self, s: &MemSource, offset: usize) -> IngestProgress {
        let (q, e, o) = self.parts();
        Ingestor::new(&q, &e, o)
            .ingest_source(Arc::new(s.clone()), C, offset, |_| {})
            .await
            .unwrap()
    }

    // Тот же тип ошибки, что у `Ingestor`.
    #[allow(clippy::result_large_err)]
    async fn ingest_resume(
        &self,
        s: &MemSource,
        r: &Resume,
    ) -> Result<IngestProgress, IngestError> {
        let (q, e, o) = self.parts();
        Ingestor::new(&q, &e, o)
            .ingest_source_resume(Arc::new(s.clone()), C, r, |_| {})
            .await
    }

    fn parts(&self) -> (Store, Embedder, IngestOptions) {
        let q = Store::from(QdrantClient::new(&self.qdrant.uri()));
        let cfg = ProviderCfg {
            base_url: self.embed.uri(),
            model: "llm".into(),
            api_key: None,
            ..Default::default()
        };
        let e = Embedder::new(&cfg, "nomic-embed-text").with_retry(RetryPolicy {
            max_attempts: 1,
            base_delay: Duration::from_millis(1),
        });
        let o = IngestOptions {
            max_chars: 1000,
            overlap: 100,
            batch_articles: 2,
            embed_batch: 8,
            dim: DIM as u64,
            ..IngestOptions::default()
        };
        (q, e, o)
    }

    /// Сколько текстов ушло в провайдер эмбеддингов за всё время.
    async fn embedded(&self) -> usize {
        self.embed
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| {
                let b: Value = serde_json::from_slice(&r.body).unwrap();
                b["input"].as_array().unwrap().len()
            })
            .sum()
    }

    /// Payload точки с этим текстом.
    fn point(&self, text: &str) -> Option<Value> {
        self.qdrant
            .points(C)
            .into_iter()
            .map(|(_, p)| p)
            .find(|p| p["text"] == text)
    }

    fn texts(&self) -> Vec<String> {
        let mut t: Vec<String> = self
            .qdrant
            .points(C)
            .iter()
            .map(|(_, p)| p["text"].as_str().unwrap().to_string())
            .collect();
        t.sort();
        t
    }
}

fn source(series: &str, version: &str, url: &str) -> Value {
    json!({"series": series, "zim_uuid": version, "date": version, "url": url, "title": url.to_uppercase()})
}

#[tokio::test]
async fn same_text_from_two_sources_is_one_point_with_two_sources() {
    let env = Env::new().await;
    env.ingest(&src("a", "a1", &[("x.html", "Shared paragraph.")]))
        .await;

    let p = env
        .ingest(&src("b", "b1", &[("y.html", "Shared   paragraph.")]))
        .await;

    assert_eq!(
        env.embedded().await,
        1,
        "second source must not be embedded"
    );
    assert_eq!(p.chunks_embedded, 0);
    assert_eq!(p.chunks_updated, 1);
    let points = env.qdrant.points(C);
    assert_eq!(points.len(), 1);
    let payload = &points[0].1;
    assert_eq!(payload["type"], "zim");
    assert_eq!(payload["text"], "Shared paragraph.");
    assert_eq!(payload["content_hash"].as_str().unwrap().len(), 64);
    assert_eq!(
        payload["sources"],
        json!([source("a", "a1", "x.html"), source("b", "b1", "y.html")])
    );
}

#[tokio::test]
async fn reimport_same_zim_embeds_nothing() {
    let s = src(
        "a",
        "a1",
        &[
            ("x.html", "Alpha."),
            ("y.html", "Beta."),
            ("z.html", "Gamma."),
        ],
    );
    let env = Env::new().await;
    env.ingest(&s).await;
    let (embedded, upserted, updates) = (
        env.embedded().await,
        env.qdrant.upserted(),
        env.qdrant.payload_updates(),
    );

    let p = env.ingest(&s).await;

    assert_eq!(env.embedded().await, embedded);
    assert_eq!(env.qdrant.upserted(), upserted);
    assert_eq!(env.qdrant.payload_updates(), updates, "nothing to write");
    assert_eq!(
        (
            p.chunks_embedded,
            p.chunks_updated,
            p.chunks_skipped,
            p.chunks_removed
        ),
        (0, 0, 3, 0)
    );
    assert_eq!(p.cleanup, CleanupStatus::Done);
}

#[tokio::test]
async fn new_zim_version_reindexes_only_changed_articles() {
    let env = Env::new().await;
    env.ingest(&src(
        "s",
        "v1",
        &[("a.html", "Alpha text."), ("b.html", "Beta text.")],
    ))
    .await;
    let before = env.embedded().await;

    env.ingest(&src(
        "s",
        "v2",
        &[
            ("a.html", "Alpha text."),
            ("b.html", "Beta text changed."),
            ("c.html", "Gamma text."),
        ],
    ))
    .await;

    assert_eq!(
        env.embedded().await - before,
        2,
        "only changed and new articles"
    );
    assert_eq!(
        env.texts(),
        vec!["Alpha text.", "Beta text changed.", "Gamma text."]
    );
    assert_eq!(
        env.point("Alpha text.").unwrap()["sources"],
        json!([source("s", "v2", "a.html")])
    );
}

#[tokio::test]
async fn article_removed_in_new_version_drops_its_source() {
    let env = Env::new().await;
    env.ingest(&src(
        "s",
        "v1",
        &[
            ("a.html", "Alpha."),
            ("b.html", "Shared."),
            ("c.html", "Beta only."),
        ],
    ))
    .await;
    env.ingest(&src("o", "o1", &[("z.html", "Shared.")])).await;

    env.ingest(&src("s", "v2", &[("a.html", "Alpha.")])).await;

    assert_eq!(env.texts(), vec!["Alpha.", "Shared."]);
    assert_eq!(
        env.point("Shared.").unwrap()["sources"],
        json!([source("o", "o1", "z.html")]),
        "point with another source stays, without the removed one"
    );
}

#[tokio::test]
async fn ingest_report_counts_new_updated_skipped_removed() {
    let env = Env::new().await;
    let first = env
        .ingest(&src(
            "s",
            "v1",
            &[
                ("a.html", "Alpha."),
                ("b.html", "Beta."),
                ("c.html", "Gone."),
            ],
        ))
        .await;
    assert_eq!(
        (
            first.chunks_embedded,
            first.chunks_updated,
            first.chunks_skipped,
            first.chunks_removed
        ),
        (3, 0, 0, 0)
    );

    let second = env
        .ingest(&src(
            "s",
            "v2",
            &[
                ("a.html", "Alpha."),
                ("b.html", "Beta two."),
                ("d.html", "Delta."),
                ("e.html", "Alpha."),
            ],
        ))
        .await;

    // Alpha (a) — без изменений; Beta two, Delta — новые; Alpha (e) — новый источник
    // существующей точки; точки Beta и Gone потеряли последний источник.
    assert_eq!(
        (
            second.chunks_embedded,
            second.chunks_updated,
            second.chunks_skipped,
            second.chunks_removed
        ),
        (2, 1, 1, 2)
    );
    assert_eq!(
        env.point("Alpha.").unwrap()["sources"],
        json!([source("s", "v2", "a.html"), source("s", "v2", "e.html")])
    );
    assert_eq!(env.texts(), vec!["Alpha.", "Beta two.", "Delta."]);
}

#[tokio::test]
async fn partial_pass_from_offset_does_not_drop_sources() {
    let env = Env::new().await;
    env.ingest(&src(
        "s",
        "v1",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma.")],
    ))
    .await;

    // Новая версия, но проход начат с офсета 2: статьи a и b этим проходом не прочитаны.
    let p = env
        .ingest_at(
            &src(
                "s",
                "v2",
                &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma two.")],
            ),
            2,
        )
        .await;

    assert_eq!(p.chunks_removed, 0);
    assert_eq!(
        p.cleanup,
        CleanupStatus::SkippedPartialPass,
        "operator must see it"
    );
    assert_eq!(env.texts(), vec!["Alpha.", "Beta.", "Gamma two.", "Gamma."]);
    assert_eq!(
        env.point("Alpha.").unwrap()["sources"],
        json!([source("s", "v1", "a")])
    );
}

/// Цепочка «проход с 0 → сбой → продолжение» тем же архивом (UUID) прочитала все статьи:
/// в конце очистка старой версии выполняется.
#[tokio::test]
async fn resumed_chain_of_same_archive_cleans_up() {
    let env = Env::new().await;
    env.ingest(&src(
        "s",
        "v1",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma.")],
    ))
    .await;
    let v2 = src(
        "s",
        "v2",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma two.")],
    );
    let mut stopping = v2.clone();
    stopping.stop_at = Some(2);
    let err = env
        .ingest_resume(&stopping, &Resume::default())
        .await
        .unwrap_err();
    assert_eq!(err.resume_offset, 2);
    assert_eq!(
        err.progress.zim_uuid.as_deref(),
        Some("v2"),
        "цепочка начата с 0"
    );

    let p = env
        .ingest_resume(
            &v2,
            &Resume {
                offset: err.resume_offset,
                zim_uuid: err.progress.zim_uuid.clone(),
                articles_failed: err.progress.articles_failed,
            },
        )
        .await
        .unwrap();
    assert_eq!(p.cleanup, CleanupStatus::Done);
    assert_eq!(env.texts(), vec!["Alpha.", "Beta.", "Gamma two."]);
    assert_eq!(
        env.point("Alpha.").unwrap()["sources"],
        json!([source("s", "v2", "a")])
    );
}

/// Офсет от другого архива (файл подменили под тем же именем) — проход с 0.
#[tokio::test]
async fn resume_of_other_archive_restarts_from_zero() {
    let env = Env::new().await;
    let v2 = src(
        "s",
        "v2",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma.")],
    );
    let r = Resume {
        offset: 2,
        zim_uuid: Some("v1".into()),
        articles_failed: 0,
    };
    let p = env.ingest_resume(&v2, &r).await.unwrap();
    assert_eq!(env.texts(), vec!["Alpha.", "Beta.", "Gamma."], "все статьи");
    assert_eq!(p.cleanup, CleanupStatus::Done);
}

/// Офсет без UUID (запись прежних версий) — продолжение без очистки, как раньше.
#[tokio::test]
async fn legacy_resume_without_uuid_skips_cleanup() {
    let env = Env::new().await;
    let v2 = src(
        "s",
        "v2",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma.")],
    );
    let r = Resume {
        offset: 2,
        zim_uuid: None,
        articles_failed: 0,
    };
    let p = env.ingest_resume(&v2, &r).await.unwrap();
    assert_eq!(p.cleanup, CleanupStatus::SkippedPartialPass);
    assert_eq!(p.zim_uuid, None, "цепочка не доказана — UUID не сохранять");
    assert_eq!(env.texts(), vec!["Gamma."]);
}

/// Ошибки чтения прежних частей цепочки учитываются: очистка не идёт.
#[tokio::test]
async fn read_errors_of_earlier_chain_parts_block_cleanup() {
    let env = Env::new().await;
    let v2 = src(
        "s",
        "v2",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma.")],
    );
    let r = Resume {
        offset: 2,
        zim_uuid: Some("v2".into()),
        articles_failed: 1,
    };
    let p = env.ingest_resume(&v2, &r).await.unwrap();
    assert_eq!(p.articles_failed, 1);
    assert_eq!(p.cleanup, CleanupStatus::SkippedReadErrors);
}

#[tokio::test]
async fn unreadable_article_is_skipped_counted_and_blocks_cleanup() {
    let env = Env::new().await;
    env.ingest(&src(
        "s",
        "v1",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma.")],
    ))
    .await;
    let mut broken = src(
        "s",
        "v2",
        &[("a", "Alpha."), ("b", "Beta."), ("c", "Gamma two.")],
    );
    broken.fail_at = Some(1);

    let p = env.ingest(&broken).await;

    assert_eq!(p.articles_done, 3, "the job goes past the bad article");
    assert_eq!(p.articles_failed, 1);
    assert_eq!(p.cleanup, CleanupStatus::SkippedReadErrors);
    assert_eq!(env.texts(), vec!["Alpha.", "Beta.", "Gamma two.", "Gamma."]);
}

/// `n` статей серии с одинаковым текстом (шаблон, стаб): url `p<i>`.
fn boilerplate(version: &str, urls: std::ops::Range<usize>) -> MemSource {
    let owned: Vec<(String, &str)> = urls.map(|i| (format!("p{i}"), "Same text.")).collect();
    let refs: Vec<(&str, &str)> = owned.iter().map(|(u, t)| (u.as_str(), *t)).collect();
    src("s", version, &refs)
}

#[tokio::test]
async fn shared_boilerplate_keeps_bounded_sources_and_survives_new_versions() {
    let env = Env::new().await;

    let first = env.ingest(&boilerplate("v1", 0..100)).await;
    let p = env.point("Same text.").unwrap();
    assert_eq!(first.chunks_embedded, 1);
    assert_eq!(p["sources"].as_array().unwrap().len(), MAX_SOURCES);
    assert_eq!(p["sources_truncated"], true);

    // Новая версия, но с другими url: записи v1 вытесняются, точка остаётся.
    env.ingest(&boilerplate("v2", 64..100)).await;
    let p = env.point("Same text.").expect("text still present in v2");
    let sources = p["sources"].as_array().unwrap();
    assert!(!sources.is_empty() && sources.len() <= MAX_SOURCES);
    assert!(sources.iter().all(|s| s["zim_uuid"] == "v2"), "{sources:?}");

    // В v3 текста нет: точка удаляется.
    env.ingest(&src("s", "v3", &[("q", "Other.")])).await;
    assert_eq!(env.texts(), vec!["Other."]);
}

#[tokio::test]
async fn older_version_does_not_drop_newer_sources() {
    let env = Env::new().await;
    env.ingest(&src("s", "v2", &[("a", "Alpha two.")])).await;

    let p = env.ingest(&src("s", "v1", &[("a", "Alpha one.")])).await;

    assert_eq!(p.chunks_removed, 0);
    assert_eq!(env.texts(), vec!["Alpha one.", "Alpha two."]);
    assert_eq!(
        env.point("Alpha two.").unwrap()["sources"],
        json!([source("s", "v2", "a")])
    );
}

#[tokio::test]
async fn undated_version_drops_nothing() {
    let env = Env::new().await;
    env.ingest(&src("s", "v1", &[("a", "Alpha.")])).await;
    let mut undated = src("s", "v2", &[("b", "Beta.")]);
    undated.date = None;

    let p = env.ingest(&undated).await;
    assert_eq!(p.cleanup, CleanupStatus::SkippedUndated);

    assert_eq!(p.chunks_removed, 0);
    assert_eq!(env.texts(), vec!["Alpha.", "Beta."]);
}

/// Источник, чьё чтение статьи блокирует поток (как разбор большой статьи ZIM).
struct SlowSource(MemSource);

impl ArticleSource for SlowSource {
    fn series(&self) -> &str {
        self.0.series()
    }
    fn version(&self) -> &str {
        self.0.version()
    }
    fn date(&self) -> Option<&str> {
        self.0.date()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn article(&self, index: usize) -> Result<Article, ZimError> {
        std::thread::sleep(Duration::from_millis(200));
        self.0.article(index)
    }
}

/// Тест на однопоточном рантайме: блокирующее чтение статей не должно останавливать другие задачи.
#[tokio::test(flavor = "current_thread")]
async fn slow_article_reads_do_not_block_the_runtime() {
    let env = Env::new().await;
    let slow = Arc::new(SlowSource(src(
        "s",
        "v1",
        &[("a", "A."), ("b", "B."), ("c", "C."), ("d", "D.")],
    )));
    let q = Store::from(QdrantClient::new(&env.qdrant.uri()));
    let cfg = ProviderCfg {
        base_url: env.embed.uri(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let e = Embedder::new(&cfg, "nomic-embed-text");
    let o = IngestOptions {
        max_chars: 1000,
        overlap: 100,
        batch_articles: 4,
        dim: DIM as u64,
        ..IngestOptions::default()
    };

    let ticker = tokio::spawn(async {
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(20)).await;
        start.elapsed()
    });
    Ingestor::new(&q, &e, o)
        .ingest_source(slow, C, 0, |_| {})
        .await
        .unwrap();

    let waited = ticker.await.unwrap();
    assert!(
        waited < Duration::from_millis(400),
        "a 20 ms timer waited {waited:?}: article reads block the runtime"
    );
}

/// Живые Qdrant + провайдер:
/// `RUSTMAD_TEST_QDRANT_URL=http://10.10.0.119:6333 RUSTMAD_TEST_EMBED_URL=http://10.10.0.143:11434 cargo test -- --ignored`
#[tokio::test]
#[ignore = "needs live Qdrant and embedding provider"]
async fn live_reimport_embeds_nothing_and_new_version_cleans_up() {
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
    let name = format!("rustmad_test_merge_{}", std::process::id());
    let o = IngestOptions {
        dim: 768,
        ..IngestOptions::default()
    };
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/wikibooks_be_all_nopic_2017-02.zim");
    let ing = Ingestor::new(&q, &e, o);

    let result = async {
        let first = ing.ingest_zim(&fixture, &name, 0, |_| {}).await?;
        let second = ing.ingest_zim(&fixture, &name, 0, |_| {}).await?;
        ing.ingest_source(
            Arc::new(src("s", "v1", &[("a", "Alpha one."), ("b", "Beta one.")])),
            &name,
            0,
            |_| {},
        )
        .await?;
        let third = ing
            .ingest_source(
                Arc::new(src("s", "v2", &[("a", "Alpha one.")])),
                &name,
                0,
                |_| {},
            )
            .await?;
        Ok::<_, rustmad_core::ingest::IngestError>((first, second, third))
    }
    .await;
    let leftover = q.scroll_series(&name, "s", 10, None, &["sources"]).await;
    q.delete_collection(&name).await.unwrap();

    let (first, second, third) = result.unwrap();
    assert!(first.chunks_embedded > 0);
    assert_eq!(second.chunks_embedded, 0, "second import must not embed");
    assert_eq!(second.chunks_updated, 0);
    assert_eq!(second.chunks_removed, 0);
    assert_eq!(
        second.chunks_skipped,
        first.chunks_embedded + first.chunks_updated + first.chunks_skipped
    );
    assert_eq!(
        (
            third.chunks_embedded,
            third.chunks_skipped,
            third.chunks_removed
        ),
        (0, 1, 1)
    );
    let (points, _) = leftover.unwrap();
    assert_eq!(points.len(), 1, "Beta one. removed with its only source");
    assert_eq!(
        points[0].payload["sources"],
        json!([source("s", "v2", "a")])
    );
}
