//! Дисковый индекс: запись, чтение, dense-поиск, восстановление после сбоя.

use rustmad_core::index::lists::Lists;
use rustmad_core::index::{quant, DiskIndex};
use rustmad_core::qdrant::{Point, PointId, QdrantError};
use serde_json::{json, Value};
use std::path::PathBuf;

pub fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-idx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn e(i: usize) -> Vec<f32> {
    let mut v = vec![0.0; 4];
    v[i] = 1.0;
    v
}

fn pt(id: u64, v: Vec<f32>, payload: Value) -> Point {
    Point {
        id: PointId::Num(id),
        vector: v,
        payload,
        sparse: None,
    }
}

fn src(series: &str) -> Value {
    json!({"type": "chunk", "text": "t", "sources": [{"series": series, "title": "t"}]})
}

fn cos(a: &[f32], b: &[f32]) -> f32 {
    let mut a = a.to_vec();
    let mut b = b.to_vec();
    quant::normalize(&mut a);
    quant::normalize(&mut b);
    a.iter().zip(&b).map(|(x, y)| x * y).sum()
}

#[tokio::test]
async fn disk_reupsert_after_delete_single_hit() -> Result<(), QdrantError> {
    let d = tmp("reupsert");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    idx.ensure_collection("c", 4).await?;
    let a = PointId::Num(7);
    idx.upsert("c", vec![pt(7, e(0), src("s"))]).await?;
    idx.delete_points("c", std::slice::from_ref(&a)).await?;
    idx.upsert("c", vec![pt(7, e(0), src("s"))]).await?;
    let hits = idx.search_dense("c", e(0), 5).await?;
    assert_eq!(hits.iter().filter(|h| h.id == a).count(), 1, "{hits:?}");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_truncates_orphan_tail_on_open() -> Result<(), QdrantError> {
    let d = tmp("orphan");
    {
        let idx = DiskIndex::open(d.clone(), Some(16))?;
        idx.ensure_collection("c", 4).await?;
        idx.upsert("c", vec![pt(1, e(0), src("s")), pt(2, e(1), src("s"))])
            .await?;
    }
    // Сбой: запись в файле группы есть, коммита redb нет.
    let lists = Lists::open(&d.join("c").join("lists"), 4).unwrap();
    let mut orphan = [0u8; 16];
    orphan[15] = 99;
    lists.append(0, &[(orphan, quant::encode(&e(2)))]).unwrap();

    let idx = DiskIndex::open(d.clone(), Some(16))?;
    let hits = idx.search_dense("c", e(2), 10).await?;
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert!(hits.iter().all(|h| h.id != PointId::Num(99)));

    idx.upsert("c", vec![pt(3, e(3), src("s"))]).await?;
    let hits = idx.search_dense("c", e(3), 10).await?;
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].id, PointId::Num(3));
    let v = idx.get_vectors("c", &[PointId::Num(3)], None).await?;
    assert!(cos(&v[0].1, &e(3)) > 0.99);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_upsert_existing_keeps_vector() -> Result<(), QdrantError> {
    let d = tmp("existing");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    idx.ensure_collection("c", 4).await?;
    idx.upsert("c", vec![pt(1, e(0), json!({"p": 1}))]).await?;
    idx.upsert("c", vec![pt(1, e(1), json!({"p": 2}))]).await?;
    let got = idx.get_points("c", &[PointId::Num(1)]).await?;
    assert_eq!(got[0].payload, json!({"p": 2}));
    let v = idx.get_vectors("c", &[PointId::Num(1)], None).await?;
    assert!(cos(&v[0].1, &e(0)) > 0.99);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_set_payloads_updates_series() -> Result<(), QdrantError> {
    let d = tmp("series");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    idx.ensure_collection("c", 4).await?;
    let a = PointId::Num(1);
    idx.upsert("c", vec![pt(1, e(0), src("s1"))]).await?;
    idx.set_payloads(
        "c",
        vec![(a.clone(), json!({"sources": [{"series": "s2"}]}))],
    )
    .await?;
    let (p1, _) = idx.scroll_series("c", "s1", 10, None, &["sources"]).await?;
    assert!(p1.is_empty());
    let (p2, _) = idx.scroll_series("c", "s2", 10, None, &["sources"]).await?;
    assert_eq!(p2.iter().map(|p| p.id.clone()).collect::<Vec<_>>(), vec![a]);
    assert_eq!(p2[0].payload, json!({"sources": [{"series": "s2"}]}));
    let full = idx.get_points("c", &[PointId::Num(1)]).await?;
    assert_eq!(full[0].payload["text"], "t");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_scroll_series_pages() -> Result<(), QdrantError> {
    let d = tmp("pages");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    idx.ensure_collection("c", 4).await?;
    let pts = (1..=5).map(|i| pt(i, e(0), src("s"))).collect();
    idx.upsert("c", pts).await?;
    let mut seen = Vec::new();
    let mut offset = None;
    let mut sizes = Vec::new();
    loop {
        let (page, next) = idx.scroll_series("c", "s", 2, offset, &[]).await?;
        sizes.push(page.len());
        seen.extend(page.into_iter().map(|p| p.id));
        match next {
            Some(n) => offset = Some(n),
            None => break,
        }
    }
    assert_eq!(sizes, vec![2, 2, 1]);
    assert_eq!(seen, (1..=5).map(PointId::Num).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_dim_mismatch() -> Result<(), QdrantError> {
    let d = tmp("dim");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    idx.ensure_collection("c", 4).await?;
    let err = idx.ensure_collection("c", 8).await.unwrap_err();
    assert!(matches!(err, QdrantError::DimMismatch { .. }), "{err}");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_missing_collection_is_404() -> Result<(), QdrantError> {
    let d = tmp("missing");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    let err = idx.search_dense("nope", e(0), 3).await.unwrap_err();
    assert!(
        matches!(err, QdrantError::Status { status: 404, .. }),
        "{err}"
    );
    let err = idx.search_dense("../x", e(0), 3).await.unwrap_err();
    assert!(matches!(err, QdrantError::InvalidName(_)), "{err}");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// 3 облака по `per` точек вокруг осей e0/e1/e2 (dim 8).
fn clouds(per: u64) -> Vec<Point> {
    let mut s = 3u64;
    let mut out = Vec::new();
    for c in 0..3u64 {
        for i in 0..per {
            let v: Vec<f32> = (0..8)
                .map(|j| {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    let noise = (s % 100) as f32 / 1000.0;
                    if j == c as usize {
                        1.0
                    } else {
                        noise
                    }
                })
                .collect();
            out.push(pt(c * per + i + 1, v, src("s")));
        }
    }
    out
}

#[test]
fn disk_rebuild_keeps_all_points() {
    use rustmad_core::index::collection::Collection;
    let d = tmp("rebuild");
    let c = Collection::create(&d, 8).unwrap();
    let pts = clouds(300);
    c.upsert(pts.clone()).unwrap();
    assert_eq!(c.nlist(), 1);
    c.rebuild_with_k(3, 10).unwrap();
    assert_eq!(c.nlist(), 3);
    // Точки облака почти одинаковы: проверяем, что каждая находится в своей
    // группе (nprobe 1), а не что она первая.
    let found = |c: &Collection, p: &Point| {
        c.search_dense(&p.vector, 300, 1)
            .unwrap()
            .iter()
            .any(|h| h.id == p.id)
    };
    for p in &pts {
        assert!(found(&c, p), "{:?}", p.id);
    }
    assert_eq!(c.len().unwrap(), 900);
    // После переоткрытия — те же группы.
    drop(c);
    let c = Collection::open(&d).unwrap();
    assert_eq!(c.nlist(), 3);
    assert!(found(&c, &pts[5]));
    assert!(found(&c, &pts[899]));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn disk_compaction_after_deletes() {
    use rustmad_core::index::collection::Collection;
    let d = tmp("compact");
    let c = Collection::create(&d, 4).unwrap();
    let pts: Vec<Point> = (1..=10)
        .map(|i| pt(i, e((i % 4) as usize), src("s")))
        .collect();
    c.upsert(pts).unwrap();
    c.delete_points(&[PointId::Num(1), PointId::Num(2), PointId::Num(3)])
        .unwrap();
    let rec = quant::record_len(4) as u64;
    assert_eq!(
        std::fs::metadata(d.join("lists/0.i8")).unwrap().len(),
        7 * rec
    );
    for i in 4..=10u64 {
        let hits = c.search_dense(&e((i % 4) as usize), 10, 1).unwrap();
        assert!(hits.iter().any(|h| h.id == PointId::Num(i)), "{i}");
        let v = c.get_vectors(&[PointId::Num(i)]).unwrap();
        assert!(cos(&v[0].1, &e((i % 4) as usize)) > 0.99);
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn disk_auto_train_threshold() {
    use rustmad_core::index::collection::Collection;
    let d = tmp("autotrain");
    let c = Collection::create(&d, 8).unwrap().with_auto_train_at(20);
    c.upsert(clouds(3)).unwrap();
    assert_eq!(c.nlist(), 1);
    c.upsert(clouds(10)).unwrap();
    assert!(c.nlist() > 1, "{}", c.nlist());
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test]
async fn disk_index_rebuild_by_name() -> Result<(), QdrantError> {
    let d = tmp("rebuild-name");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    idx.ensure_collection("c", 8).await?;
    idx.upsert("c", clouds(50)).await?;
    idx.rebuild("c").await?;
    for p in clouds(50).iter().step_by(17) {
        let hits = idx.search_dense("c", p.vector.clone(), 50).await?;
        assert!(hits.iter().any(|h| h.id == p.id), "{:?}", p.id);
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn disk_open_drops_uncommitted_new_files() {
    use rustmad_core::index::collection::Collection;
    let d = tmp("stray-new");
    {
        let c = Collection::create(&d, 4).unwrap();
        c.upsert(vec![pt(1, e(0), src("s"))]).unwrap();
    }
    // Сбой до коммита перестройки и сжатия: `.new` без метки в redb.
    std::fs::create_dir_all(d.join("lists.new")).unwrap();
    std::fs::write(d.join("lists.new/0.i8"), b"junk").unwrap();
    std::fs::write(d.join("lists/0.i8.new"), b"junk").unwrap();
    std::fs::write(d.join("centroids.new"), b"junk").unwrap();
    let c = Collection::open(&d).unwrap();
    assert!(!d.join("lists.new").exists());
    assert!(!d.join("lists/0.i8.new").exists());
    assert!(!d.join("centroids.new").exists());
    assert_eq!(c.search_dense(&e(0), 5, 1).unwrap()[0].id, PointId::Num(1));
    let _ = std::fs::remove_dir_all(&d);
}

/// Пиковый RSS процесса, КБ (`getrusage`; на Linux и FreeBSD — в КБ).
fn max_rss_kb() -> i64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_maxrss
}

/// Замер памяти: 200 000 точек dim 768, 1000 поисков. Запуск:
/// `cargo test --release -p rustmad-core --test index_disk -- --ignored disk_rss_bench --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn disk_rss_bench() -> Result<(), QdrantError> {
    let d = tmp("rss");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    let dim = 768;
    idx.ensure_collection("c", dim as u64).await?;
    let mut s = 11u64;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % 2000) as f32 / 1000.0 - 1.0
    };
    let t = std::time::Instant::now();
    for b in 0..200u64 {
        let pts: Vec<Point> = (0..1000u64)
            .map(|i| Point {
                id: PointId::Num(b * 1000 + i + 1),
                vector: (0..dim).map(|_| next()).collect(),
                payload: json!({"type": "chunk", "text": format!("текст номер {i} пачка {b}"),
                    "sources": [{"series": "s", "title": "t"}]}),
                sparse: None,
            })
            .collect();
        idx.upsert("c", pts).await?;
    }
    println!(
        "upsert 200k: {:?}, maxrss {} MB",
        t.elapsed(),
        max_rss_kb() / 1024
    );
    let q = || {
        (0..dim)
            .map(|j| ((j * 7) % 13) as f32 - 6.0)
            .collect::<Vec<f32>>()
    };
    for _ in 0..100 {
        idx.search_hybrid("c", q(), "текст пачка", 10, 40).await?;
    }
    let after100 = max_rss_kb();
    let t = std::time::Instant::now();
    for _ in 0..900 {
        idx.search_hybrid("c", q(), "текст пачка", 10, 40).await?;
    }
    let after1000 = max_rss_kb();
    println!(
        "search: {:?} per query; maxrss after 100: {} MB, after 1000: {} MB",
        t.elapsed() / 900,
        after100 / 1024,
        after1000 / 1024
    );
    assert!(
        after1000 - after100 < 50 * 1024,
        "RSS grew by {} KB",
        after1000 - after100
    );
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn auto_nprobe_scales_with_groups() {
    use rustmad_core::index::auto_nprobe;
    assert_eq!(auto_nprobe(0), 16);
    assert_eq!(auto_nprobe(24), 16);
    assert_eq!(auto_nprobe(4096), 128);
    assert_eq!(auto_nprobe(8192), 256);
}
