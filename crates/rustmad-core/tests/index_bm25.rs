//! BM25 (tantivy) и гибрид RRF дискового индекса.

use rustmad_core::index::DiskIndex;
use rustmad_core::qdrant::{Point, PointId, QdrantError};
use serde_json::json;
use std::path::PathBuf;

type R = Result<(), QdrantError>;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-bm25-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn e(i: usize) -> Vec<f32> {
    let mut v = vec![0.0; 4];
    v[i] = 1.0;
    v
}

fn pt(id: u64, v: Vec<f32>, title: &str, text: &str) -> Point {
    Point {
        id: PointId::Num(id),
        vector: v,
        payload: json!({"type": "chunk", "text": text, "sources": [{"series": "s", "title": title}]}),
        sparse: None,
    }
}

async fn index(name: &str, pts: Vec<Point>) -> Result<(DiskIndex, PathBuf), QdrantError> {
    let d = tmp(name);
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    idx.ensure_collection("c", 4).await?;
    idx.upsert("c", pts).await?;
    Ok((idx, d))
}

#[tokio::test]
async fn disk_bm25_finds_by_stem() -> R {
    let (idx, d) = index(
        "stem",
        vec![
            pt(1, e(0), "Звёзды", "звёздная навигация по Полярной"),
            pt(2, e(1), "Кухня", "борщ и пельмени"),
        ],
    )
    .await?;
    let hits = idx.search_bm25("c", "навигации", 5).await?;
    assert_eq!(
        hits.first().map(|h| h.0.clone()),
        Some(PointId::Num(1)),
        "{hits:?}"
    );
    assert!(hits.iter().all(|h| h.0 != PointId::Num(2)));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_bm25_title_counts() -> R {
    let (idx, d) = index(
        "title",
        vec![
            pt(1, e(0), "Секстант", "прибор для измерения углов"),
            pt(2, e(1), "Компас", "прибор для курса"),
        ],
    )
    .await?;
    let hits = idx.search_bm25("c", "секстант", 5).await?;
    assert_eq!(
        hits.iter().map(|h| h.0.clone()).collect::<Vec<_>>(),
        vec![PointId::Num(1)]
    );
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_hybrid_rrf_first_place_half() -> R {
    let (idx, d) = index("rrf", vec![pt(1, e(0), "Секстант", "прибор")]).await?;
    let hits = idx.search_hybrid("c", e(0), "секстант", 5, 20).await?;
    assert_eq!(hits.len(), 1);
    assert!((hits[0].score - 1.0).abs() < 1e-6, "{hits:?}");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_hybrid_empty_sparse_is_dense_only() -> R {
    let (idx, d) = index(
        "empty",
        vec![pt(1, e(0), "А", "альфа"), pt(2, e(1), "Б", "бета")],
    )
    .await?;
    let hits = idx.search_hybrid("c", e(1), "и в на", 5, 20).await?;
    assert_eq!(hits[0].id, PointId::Num(2));
    assert!((hits[0].score - 0.5).abs() < 1e-6, "{hits:?}");
    assert!(hits.iter().all(|h| (0.0..=1.0).contains(&h.score)));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_delete_removes_from_bm25() -> R {
    let (idx, d) = index("delete", vec![pt(1, e(0), "Секстант", "прибор")]).await?;
    idx.delete_points("c", &[PointId::Num(1)]).await?;
    assert!(idx.search_bm25("c", "секстант", 5).await?.is_empty());
    // Документ после повторной записи снова находится.
    idx.upsert("c", vec![pt(1, e(0), "Секстант", "прибор")])
        .await?;
    assert_eq!(idx.search_bm25("c", "секстант", 5).await?.len(), 1);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test]
async fn disk_bm25_survives_reopen() -> R {
    let d = {
        let (_idx, d) = index("reopen", vec![pt(1, e(0), "Секстант", "прибор")]).await?;
        d
    };
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    assert_eq!(idx.search_bm25("c", "секстант", 5).await?.len(), 1);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn disk_search_semaphore_limits_to_4() -> R {
    let d = tmp("sem");
    let idx = DiskIndex::open(d.clone(), Some(16))?;
    let dim = 64;
    idx.ensure_collection("c", dim).await?;
    let mut s = 1u64;
    let pts: Vec<Point> = (0..20_000u64)
        .map(|i| {
            let v = (0..dim)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    (s % 1000) as f32 / 1000.0 - 0.5
                })
                .collect();
            Point {
                id: PointId::Num(i + 1),
                vector: v,
                payload: json!({"text": "x"}),
                sparse: None,
            }
        })
        .collect();
    idx.upsert("c", pts).await?;
    let q: Vec<f32> = (0..dim).map(|i| i as f32).collect();
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let idx = idx.clone();
            let q = q.clone();
            tokio::spawn(async move { idx.search_dense("c", q, 5).await })
        })
        .collect();
    for t in tasks {
        t.await.unwrap()?;
    }
    let peak = idx.peak_searches();
    assert!((1..=4).contains(&peak), "peak {peak}");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
