//! Переезд коллекций из Qdrant в дисковый индекс.

mod common;

use common::fake_qdrant::FakeQdrant;
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::index::migrate::{migrate, MigrateOptions};
use rustmad_core::index::DiskIndex;
use rustmad_core::lexical;
use rustmad_core::qdrant::{Point, PointId, QdrantClient, QdrantError};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const DIM: usize = 4;
const N: u64 = 500;

/// Вектор из хеша текста: разные запросы — разные векторы.
fn hash_vec(text: &str) -> Vec<f32> {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    rand_vec(h)
}

fn rand_vec(mut s: u64) -> Vec<f32> {
    (0..DIM)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % 2000) as f32 / 1000.0 - 1.0
        })
        .collect()
}

struct HashEmbeddings;

impl Respond for HashEmbeddings {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let data: Vec<Value> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, t)| json!({"index": i, "embedding": hash_vec(t.as_str().unwrap())}))
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
    }
}

struct Env {
    q: FakeQdrant,
    _embed: MockServer,
    embedder: Embedder,
    queries: Vec<String>,
}

async fn env() -> Env {
    let q = FakeQdrant::start().await;
    let client = QdrantClient::new(&q.uri());
    for (c, seed) in [("library", 1u64), ("wiki", 7_000)] {
        client.ensure_collection(c, DIM as u64).await.unwrap();
        let pts: Vec<Point> = (0..N)
            .map(|i| {
                let text = format!("{c} текст {i}");
                Point {
                    id: PointId::Num(i + 1),
                    vector: rand_vec(seed + i * 7919 + 1),
                    payload: json!({"type": "chunk", "text": text,
                        "sources": [{"series": format!("s{}", i % 3), "title": format!("T{i}")}]}),
                    sparse: Some(lexical::doc_vector(&text, &[])),
                }
            })
            .collect();
        client.upsert(c, pts).await.unwrap();
    }
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(HashEmbeddings)
        .mount(&embed)
        .await;
    let cfg = ProviderCfg {
        base_url: embed.uri(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "e").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let queries = (0..50).map(|i| format!("запрос {i}")).collect();
    Env {
        q,
        _embed: embed,
        embedder,
        queries,
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-mig-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[tokio::test]
async fn migrate_copies_all_points_and_payload() -> Result<(), QdrantError> {
    let e = env().await;
    let d = tmp("copy");
    let disk = DiskIndex::open(d.clone(), Some(16))?;
    let opts = MigrateOptions {
        batch: 100,
        ..MigrateOptions::default()
    };
    let mut out = Vec::new();
    let reports = migrate(
        &QdrantClient::new(&e.q.uri()),
        &disk,
        &e.embedder,
        &e.queries,
        None,
        &opts,
        &mut out,
    )
    .await?;
    assert_eq!(
        reports
            .iter()
            .map(|r| r.collection.as_str())
            .collect::<Vec<_>>(),
        vec!["library", "wiki"]
    );
    assert!(
        reports.iter().all(|r| r.passed && r.points == N),
        "{reports:?}"
    );
    for c in ["library", "wiki"] {
        let want = e.q.points(c);
        let ids: Vec<PointId> = want
            .iter()
            .map(|(id, _)| serde_json::from_value(id.clone()).unwrap())
            .collect();
        let got = disk.get_points(c, &ids).await?;
        assert_eq!(got.len(), want.len());
        for (g, (_, p)) in got.iter().zip(&want) {
            assert_eq!(&g.payload, p);
        }
        assert_eq!(disk.count(c).await?, N);
    }
    // Прошли все — флаг остаётся до старта ядра с backend = "disk".
    assert!(d.join("MIGRATING").exists());
    assert!(String::from_utf8(out).unwrap().contains("recall@10"));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn migrate_resumes_from_offset() -> Result<(), QdrantError> {
    let e = env().await;
    let qc = QdrantClient::new(&e.q.uri());
    let base = MigrateOptions {
        batch: 100,
        k: Some(10),
        ..MigrateOptions::default()
    };
    // Эталон: прогон без сбоя.
    let clean_dir = tmp("clean");
    let clean = DiskIndex::open(clean_dir.clone(), Some(2))?;
    let want = migrate(
        &qc,
        &clean,
        &e.embedder,
        &e.queries,
        Some("library"),
        &base,
        &mut Vec::new(),
    )
    .await?;

    let d = tmp("resume");
    let disk = DiskIndex::open(d.clone(), Some(2))?;
    let failing = MigrateOptions {
        fail_after_batches: Some(2),
        ..base.clone()
    };
    let err = migrate(
        &qc,
        &disk,
        &e.embedder,
        &e.queries,
        Some("library"),
        &failing,
        &mut Vec::new(),
    )
    .await;
    assert!(err.is_err());
    assert_eq!(disk.count("library").await?, 200);
    let got = migrate(
        &qc,
        &disk,
        &e.embedder,
        &e.queries,
        Some("library"),
        &base,
        &mut Vec::new(),
    )
    .await?;
    assert_eq!(disk.count("library").await?, N);
    assert_eq!(got[0].points, N);
    assert_eq!(got[0].recall_at_10, want[0].recall_at_10);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&clean_dir);
    Ok(())
}

#[tokio::test]
async fn migrate_gate_fails_below_threshold() -> Result<(), QdrantError> {
    let e = env().await;
    let d = tmp("gate");
    let disk = DiskIndex::open(d.clone(), Some(1))?;
    let opts = MigrateOptions {
        batch: 100,
        k: Some(10),
        ..MigrateOptions::default()
    };
    let reports = migrate(
        &QdrantClient::new(&e.q.uri()),
        &disk,
        &e.embedder,
        &e.queries,
        Some("library"),
        &opts,
        &mut Vec::new(),
    )
    .await?;
    assert!(reports[0].recall_at_10 < 0.9, "{reports:?}");
    assert!(!reports[0].passed);
    assert!(!d.join("MIGRATING").exists());
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Qdrant may be shared with other programs; without `--collection` only the
/// core's own collections move, under the names the core uses (a Qdrant alias
/// such as `library` → `library_h` resolves on read).
#[tokio::test]
async fn migrate_default_moves_only_core_collections() -> Result<(), QdrantError> {
    let e = env().await;
    let client = QdrantClient::new(&e.q.uri());
    client.ensure_collection("other-app", DIM as u64).await?;
    client
        .upsert(
            "other-app",
            vec![Point {
                id: PointId::Num(1),
                vector: rand_vec(99),
                payload: json!({"text": "foreign"}),
                sparse: Some(lexical::doc_vector("foreign", &[])),
            }],
        )
        .await?;
    let d = tmp("own");
    let disk = DiskIndex::open(d.clone(), Some(16))?;
    let opts = MigrateOptions {
        batch: 100,
        ..MigrateOptions::default()
    };
    let reports = migrate(
        &client,
        &disk,
        &e.embedder,
        &e.queries,
        None,
        &opts,
        &mut Vec::new(),
    )
    .await?;
    let names: Vec<&str> = reports.iter().map(|r| r.collection.as_str()).collect();
    assert_eq!(names, vec!["library", "wiki"]);
    assert!(!d.join("other-app").exists());
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn migrate_writes_progress_file_and_percent_lines() -> Result<(), QdrantError> {
    let e = env().await;
    let d = tmp("progress");
    let disk = DiskIndex::open(d.clone(), Some(16))?;
    let opts = MigrateOptions {
        batch: 10,
        ..MigrateOptions::default()
    };
    let mut out = Vec::new();
    migrate(
        &QdrantClient::new(&e.q.uri()),
        &disk,
        &e.embedder,
        &e.queries,
        Some("library"),
        &opts,
        &mut out,
    )
    .await?;
    let p: Value =
        serde_json::from_slice(&std::fs::read(d.join("migrate.progress.json")).unwrap()).unwrap();
    assert_eq!(p["collection"], "library");
    assert_eq!(p["done"], N);
    assert_eq!(p["total"], N);
    assert_eq!(p["finished"], true);
    let text = String::from_utf8(out).unwrap();
    // 500 points in batches of 10: a line at every whole percent step of at least 1 %.
    let lines = text
        .lines()
        .filter(|l| l.contains("% (") && l.contains("library"))
        .count();
    assert!(
        (40..=101).contains(&lines),
        "{lines} progress lines:\n{text}"
    );
    assert!(text.contains("100% ("), "{text}");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn check_index_reports_recall_per_nprobe() -> Result<(), QdrantError> {
    use rustmad_core::index::migrate::check;
    let e = env().await;
    let d = tmp("check");
    let disk = DiskIndex::open(d.clone(), Some(1))?;
    let opts = MigrateOptions {
        batch: 100,
        k: Some(10),
        ..MigrateOptions::default()
    };
    migrate(
        &QdrantClient::new(&e.q.uri()),
        &disk,
        &e.embedder,
        &e.queries,
        Some("library"),
        &opts,
        &mut Vec::new(),
    )
    .await?;
    let flag_before = d.join("MIGRATING").exists();
    let mut out = Vec::new();
    let rows = check(
        &disk,
        &e.embedder,
        &e.queries,
        "library",
        &[1, 10],
        &mut out,
    )
    .await?;
    assert_eq!(
        rows.iter().map(|r| r.nprobe).collect::<Vec<_>>(),
        vec![1, 10]
    );
    // All 10 groups: only int8 rounding can miss a point.
    assert!(rows[1].recall_at_10 >= 0.95, "{rows:?}");
    assert!(rows[0].recall_at_10 <= rows[1].recall_at_10, "{rows:?}");
    assert!(
        rows[0].recall_at_10 < 0.9,
        "one of 10 groups must miss points: {rows:?}"
    );
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("nprobe 10") && text.contains("ms/"), "{text}");
    // A check does not change the migration flag.
    assert_eq!(d.join("MIGRATING").exists(), flag_before);
    // No migration state: an error, not a recall of 1.0.
    assert!(check(
        &disk,
        &e.embedder,
        &e.queries,
        "wiki",
        &[1],
        &mut Vec::new()
    )
    .await
    .is_err());
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// After a migration: 30 new points in Qdrant (ids N+1..=N+30), points 1..=20 deleted.
async fn change_source(client: &QdrantClient) -> Result<(), QdrantError> {
    let pts: Vec<Point> = (1..=30u64)
        .map(|i| {
            let text = format!("new {i}");
            Point {
                id: PointId::Num(N + i),
                vector: rand_vec(90_000 + i * 7919),
                payload: json!({"type": "chunk", "text": text, "sources": []}),
                sparse: Some(lexical::doc_vector(&text, &[])),
            }
        })
        .collect();
    client.upsert("library", pts).await?;
    let gone: Vec<PointId> = (1..=20u64).map(PointId::Num).collect();
    client.delete_points("library", &gone).await
}

async fn assert_caught_up(disk: &DiskIndex) -> Result<(), QdrantError> {
    assert_eq!(disk.count("library").await?, N + 10);
    let new_ids: Vec<PointId> = (1..=30u64).map(|i| PointId::Num(N + i)).collect();
    let got = disk.get_points("library", &new_ids).await?;
    assert_eq!(got.len(), 30);
    for (i, p) in got.iter().enumerate() {
        assert_eq!(p.payload["text"], format!("new {}", i + 1));
    }
    let gone: Vec<PointId> = (1..=20u64).map(PointId::Num).collect();
    assert!(disk.get_points("library", &gone).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn migrate_catch_up_adds_and_removes() -> Result<(), QdrantError> {
    let e = env().await;
    let d = tmp("catchup");
    let disk = DiskIndex::open(d.clone(), Some(16))?;
    let client = QdrantClient::new(&e.q.uri());
    let opts = MigrateOptions {
        batch: 100,
        ..MigrateOptions::default()
    };
    let lib = Some("library");
    migrate(
        &client,
        &disk,
        &e.embedder,
        &e.queries,
        lib,
        &opts,
        &mut Vec::new(),
    )
    .await?;
    change_source(&client).await?;
    let mut out = Vec::new();
    let r = migrate(
        &client,
        &disk,
        &e.embedder,
        &e.queries,
        lib,
        &opts,
        &mut out,
    )
    .await?;
    assert_eq!((r[0].added, r[0].removed), (30, 20), "{r:?}");
    assert!(r[0].passed, "{r:?}");
    assert_caught_up(&disk).await?;
    assert!(String::from_utf8(out).unwrap().contains("+30"));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn migrate_catch_up_resumes() -> Result<(), QdrantError> {
    let e = env().await;
    let d = tmp("catchup-resume");
    let disk = DiskIndex::open(d.clone(), Some(16))?;
    let client = QdrantClient::new(&e.q.uri());
    let lib = Some("library");
    let opts = MigrateOptions {
        batch: 100,
        ..MigrateOptions::default()
    };
    migrate(
        &client,
        &disk,
        &e.embedder,
        &e.queries,
        lib,
        &opts,
        &mut Vec::new(),
    )
    .await?;
    change_source(&client).await?;
    let stop = MigrateOptions {
        batch: 10,
        fail_after_batches: Some(1),
        ..MigrateOptions::default()
    };
    let err = migrate(
        &client,
        &disk,
        &e.embedder,
        &e.queries,
        lib,
        &stop,
        &mut Vec::new(),
    )
    .await;
    assert!(err.is_err());
    let small = MigrateOptions {
        batch: 10,
        ..MigrateOptions::default()
    };
    let r = migrate(
        &client,
        &disk,
        &e.embedder,
        &e.queries,
        lib,
        &small,
        &mut Vec::new(),
    )
    .await?;
    assert!(r[0].passed, "{r:?}");
    assert_caught_up(&disk).await?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Disk index `library` with 500 points, ids 51..=550, payload text "disk {i}".
async fn disk_source(name: &str) -> Result<(PathBuf, DiskIndex), QdrantError> {
    let d = tmp(name);
    let disk = DiskIndex::open(d.clone(), Some(16))?;
    disk.ensure_collection("library", DIM as u64).await?;
    let pts: Vec<Point> = (51..=550u64)
        .map(|i| Point {
            id: PointId::Num(i),
            vector: rand_vec(40_000 + i * 7919),
            payload: json!({"type": "chunk", "text": format!("disk {i}"),
                "sources": [{"series": "s", "title": format!("T{i}")}]}),
            sparse: None,
        })
        .collect();
    disk.upsert("library", pts).await?;
    Ok((d, disk))
}

async fn assert_qdrant_equals_disk(q: &FakeQdrant, disk: &DiskIndex) -> Result<(), QdrantError> {
    let got = q.points("library");
    let ids: Vec<PointId> = got
        .iter()
        .map(|(id, _)| serde_json::from_value(id.clone()).unwrap())
        .collect();
    let mut want: Vec<u64> = (51..=550).collect();
    let mut have: Vec<u64> = ids
        .iter()
        .map(|i| match i {
            PointId::Num(n) => *n,
            _ => panic!("uuid"),
        })
        .collect();
    have.sort();
    want.sort();
    assert_eq!(have, want);
    let on_disk = disk.get_points("library", &ids).await?;
    for ((_, p), d) in got.iter().zip(&on_disk) {
        assert_eq!(p, &d.payload);
    }
    for (id, v) in q.vectors("library") {
        let n = id.as_u64().unwrap();
        let text = format!("disk {n}");
        let title = format!("T{n}");
        let want = serde_json::to_value(lexical::doc_vector(&text, &[&title])).unwrap();
        assert_eq!(v["bm25"], want, "sparse of {n}");
    }
    Ok(())
}

#[tokio::test]
async fn to_qdrant_copies_points_and_passes_gate() -> Result<(), QdrantError> {
    use rustmad_core::index::to_qdrant::to_qdrant;
    let e = env().await;
    let q = FakeQdrant::start().await;
    q.rank_by_vector();
    let (d, disk) = disk_source("toq").await?;
    let opts = MigrateOptions {
        batch: 100,
        ..MigrateOptions::default()
    };
    let r = to_qdrant(
        &disk,
        &QdrantClient::new(&q.uri()),
        &e.queries,
        &e.embedder,
        None,
        &opts,
        &mut Vec::new(),
    )
    .await?;
    assert_eq!(r.len(), 1, "only collections that exist on disk: {r:?}");
    assert!(r[0].passed && r[0].points == 500, "{r:?}");
    assert_qdrant_equals_disk(&q, &disk).await?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn to_qdrant_overwrites_stale_collection() -> Result<(), QdrantError> {
    use rustmad_core::index::to_qdrant::to_qdrant;
    let e = env().await; // Qdrant already has library ids 1..=500 with other payloads
    e.q.rank_by_vector();
    let (d, disk) = disk_source("toq-stale").await?;
    let opts = MigrateOptions {
        batch: 100,
        ..MigrateOptions::default()
    };
    let r = to_qdrant(
        &disk,
        &QdrantClient::new(&e.q.uri()),
        &e.queries,
        &e.embedder,
        Some("library"),
        &opts,
        &mut Vec::new(),
    )
    .await?;
    assert!(r[0].passed, "{r:?}");
    assert_eq!(r[0].removed, 50, "{r:?}");
    assert_qdrant_equals_disk(&e.q, &disk).await?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn to_qdrant_resumes() -> Result<(), QdrantError> {
    use rustmad_core::index::to_qdrant::to_qdrant;
    let e = env().await;
    let q = FakeQdrant::start().await;
    q.rank_by_vector();
    let client = QdrantClient::new(&q.uri());
    let (d, disk) = disk_source("toq-resume").await?;
    let stop = MigrateOptions {
        batch: 50,
        fail_after_batches: Some(2),
        ..MigrateOptions::default()
    };
    let err = to_qdrant(
        &disk,
        &client,
        &e.queries,
        &e.embedder,
        None,
        &stop,
        &mut Vec::new(),
    )
    .await;
    assert!(err.is_err());
    assert!(d.join("MIGRATING").exists(), "a crash keeps the flag");
    let opts = MigrateOptions {
        batch: 50,
        ..MigrateOptions::default()
    };
    let r = to_qdrant(
        &disk,
        &client,
        &e.queries,
        &e.embedder,
        None,
        &opts,
        &mut Vec::new(),
    )
    .await?;
    assert!(r[0].passed, "{r:?}");
    assert_qdrant_equals_disk(&q, &disk).await?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A config file for `run_migrate`: the fake Qdrant, the embedding mock, `index_dir`.
fn write_cfg(e: &Env, index_dir: &std::path::Path, extra: &str) -> PathBuf {
    let p = index_dir.with_extension("toml");
    std::fs::write(
        &p,
        format!(
            "qdrant_url = \"{}\"\nembed_model = \"e\"\n[provider]\nbase_url = \"{}\"\nmodel = \"m\"\n\
             [index]\nbackend = \"qdrant\"\ndir = \"{}\"\n{extra}",
            e.q.uri(),
            e._embed.uri(),
            index_dir.display()
        ),
    )
    .unwrap();
    p
}

#[tokio::test]
async fn switch_not_written_when_gate_fails() -> Result<(), QdrantError> {
    use rustmad_core::cli::Direction;
    use rustmad_core::index::migrate::run_migrate;
    let e = env().await;
    let d = tmp("switch-fail");
    let cfg = write_cfg(&e, &d, "nprobe = 1\n");
    let before = std::fs::read(&cfg).unwrap();
    let opts = MigrateOptions {
        batch: 100,
        k: Some(10),
        ..MigrateOptions::default()
    };
    let ok = run_migrate(
        &cfg,
        Direction::FromQdrant,
        Some("library"),
        true,
        &opts,
        &mut Vec::new(),
    )
    .await?;
    assert!(!ok);
    assert_eq!(std::fs::read(&cfg).unwrap(), before);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_file(&cfg);
    Ok(())
}

#[tokio::test]
async fn switch_written_when_gate_passes() -> Result<(), QdrantError> {
    use rustmad_core::cli::Direction;
    use rustmad_core::config::{Backend, Config};
    use rustmad_core::index::migrate::run_migrate;
    let e = env().await;
    let d = tmp("switch-ok");
    let cfg = write_cfg(&e, &d, "");
    let opts = MigrateOptions {
        batch: 100,
        ..MigrateOptions::default()
    };
    let mut out = Vec::new();
    let ok = run_migrate(
        &cfg,
        Direction::FromQdrant,
        Some("library"),
        true,
        &opts,
        &mut out,
    )
    .await?;
    assert!(ok, "{}", String::from_utf8_lossy(&out));
    assert_eq!(Config::load(&cfg).unwrap().index.backend, Backend::Disk);
    // Without --switch the config stays.
    let ok = run_migrate(
        &cfg,
        Direction::FromQdrant,
        Some("library"),
        false,
        &opts,
        &mut Vec::new(),
    )
    .await?;
    assert!(ok);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_file(&cfg);
    Ok(())
}
