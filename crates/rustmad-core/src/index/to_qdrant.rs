//! Disk index → Qdrant without re-embedding: the int8 vectors are dequantized,
//! BM25 sparse vectors are rebuilt from the stored text and titles. Then the points
//! that Qdrant has and the disk index has not are deleted (an old collection left
//! from before a `--from-qdrant` migration). Gate: recall@10 of the Qdrant search
//! against the exact top-10 over the copied vectors.

use crate::embed::Embedder;
use crate::index::collection::io;
use crate::index::migrate::{
    dotf, embed_queries, push_top, MigrateOptions, MigrateReport, CORE_COLLECTIONS, RECALL_GATE,
    TOP,
};
use crate::index::{quant, DiskIndex};
use crate::qdrant::{Point, PointId, QdrantClient, QdrantError, Schema, DENSE};
use crate::store::MIGRATING_FILE;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Write;

const STATE_KEY: &str = "to_qdrant_state";

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// Next page of disk ids to copy (`after`).
    next_disk: Option<PointId>,
    copied: bool,
    /// Next page of Qdrant ids to check for extra points.
    next_qdrant: Option<PointId>,
    done: bool,
    added: u64,
    removed: u64,
    truth: Vec<Vec<(PointId, f32)>>,
}

/// BM25 sparse vector of a stored payload, as `ingest` builds it.
fn sparse_of(payload: &Value) -> crate::lexical::SparseVector {
    let text = payload["text"].as_str().unwrap_or_default();
    let titles: Vec<&str> = payload["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["title"].as_str())
        .collect();
    crate::lexical::doc_vector(text, &titles)
}

/// Copies the disk collections (`only`, else the core collections present on disk)
/// into Qdrant. A gate failure removes the `MIGRATING` flag (no switch).
pub async fn to_qdrant(
    disk: &DiskIndex,
    qdrant: &QdrantClient,
    queries: &[String],
    embedder: &Embedder,
    only: Option<&str>,
    opts: &MigrateOptions,
    report: &mut dyn Write,
) -> Result<Vec<MigrateReport>, QdrantError> {
    let flag = disk.dir().join(MIGRATING_FILE);
    std::fs::write(&flag, b"").map_err(io)?;
    let names = match only {
        Some(n) => vec![n.to_string()],
        None => {
            let have = disk.list_collections()?;
            CORE_COLLECTIONS
                .iter()
                .filter(|n| have.iter().any(|h| h == *n))
                .map(|n| n.to_string())
                .collect()
        }
    };
    let qvecs = embed_queries(embedder, queries).await?;
    let mut out = Vec::new();
    for name in names {
        out.push(one(disk, qdrant, &name, &qvecs, opts, report).await?);
    }
    if out.iter().any(|r| !r.passed) {
        std::fs::remove_file(&flag).map_err(io)?;
        let _ = writeln!(
            report,
            "migrate-index: порог не пройден — переключения нет, записи в дисковый индекс разрешены"
        );
    } else {
        let _ = writeln!(
            report,
            "migrate-index: все коллекции прошли порог; переключение: [index] backend = \"qdrant\" и перезапуск"
        );
    }
    Ok(out)
}

async fn one(
    disk: &DiskIndex,
    qdrant: &QdrantClient,
    name: &str,
    qvecs: &[Vec<f32>],
    opts: &MigrateOptions,
    report: &mut dyn Write,
) -> Result<MigrateReport, QdrantError> {
    let col = disk.col(name)?;
    let schema = qdrant.ensure_collection(name, col.dim() as u64).await?;
    let mut st: State = match col.get_meta(STATE_KEY)? {
        Some(b) if !b.is_empty() => {
            serde_json::from_slice(&b).map_err(|e| QdrantError::Decode(e.to_string()))?
        }
        _ => State::default(),
    };
    if st.done {
        st = State::default(); // a new run copies again
    }
    st.truth.resize_with(qvecs.len(), Vec::new);
    let _ = writeln!(
        report,
        "migrate-index: {name}: {} точек на диске → Qdrant",
        disk.count(name).await?
    );
    let save = |st: &State| {
        let b = serde_json::to_vec(st).map_err(io);
        let c = col.clone();
        async move {
            let b = b?;
            tokio::task::spawn_blocking(move || c.set_meta(&[(STATE_KEY, &b)]))
                .await
                .map_err(io)?
        }
    };
    let mut batches = 0usize;
    let hook = |batches: usize| -> Result<(), QdrantError> {
        if opts.fail_after_batches.is_some_and(|n| batches >= n) {
            return Err(QdrantError::Io(format!(
                "test hook: stop after {batches} batches"
            )));
        }
        Ok(())
    };
    while !st.copied {
        let (ids, next) = disk
            .scroll_ids(name, st.next_disk.clone(), opts.batch as usize)
            .await?;
        let got = disk.get_vectors(name, &ids, None).await?;
        let mut pts = Vec::with_capacity(got.len());
        for (id, v, payload) in got {
            let mut n = v.clone();
            quant::normalize(&mut n);
            for (qi, q) in qvecs.iter().enumerate() {
                push_top(&mut st.truth[qi], &id, dotf(q, &n));
            }
            pts.push(Point {
                id,
                vector: v,
                sparse: (schema == Schema::Hybrid).then(|| sparse_of(&payload)),
                payload,
            });
        }
        st.added += pts.len() as u64;
        qdrant.upsert(name, pts).await?;
        st.copied = next.is_none();
        st.next_disk = next;
        save(&st).await?;
        batches += 1;
        if !st.copied {
            hook(batches)?;
        }
    }
    while !st.done {
        let (ids, next) = qdrant
            .scroll_ids(name, opts.batch, st.next_qdrant.clone())
            .await?;
        let have = disk.contains(name, &ids).await?;
        let extra: Vec<PointId> = ids
            .into_iter()
            .zip(have)
            .filter(|(_, h)| !h)
            .map(|(id, _)| id)
            .collect();
        qdrant.delete_points(name, &extra).await?;
        st.removed += extra.len() as u64;
        st.done = next.is_none();
        st.next_qdrant = next;
        save(&st).await?;
        batches += 1;
        if !st.done {
            hook(batches)?;
        }
    }

    let using = (schema == Schema::Hybrid).then_some(DENSE);
    let mut recall_sum = 0.0f32;
    for (qi, q) in qvecs.iter().enumerate() {
        let truth: HashSet<&PointId> = st.truth[qi].iter().map(|(id, _)| id).collect();
        let hits = qdrant
            .search_using(name, q.clone(), using, TOP as u64, true)
            .await?;
        let found = hits.iter().filter(|h| truth.contains(&h.id)).count();
        recall_sum += if truth.is_empty() {
            1.0
        } else {
            found as f32 / truth.len() as f32
        };
    }
    let recall = if qvecs.is_empty() {
        1.0
    } else {
        recall_sum / qvecs.len() as f32
    };
    let points = qdrant.collection_info(name).await?.2;
    let passed = recall >= RECALL_GATE;
    let _ = writeln!(
        report,
        "migrate-index: {name} → Qdrant: точек {points}, удалено лишних {}, recall@10 {recall:.3} (порог {RECALL_GATE}) — {}",
        st.removed,
        if passed { "пройдено" } else { "НЕ пройдено" }
    );
    Ok(MigrateReport {
        collection: name.to_string(),
        points,
        recall_at_10: recall,
        hybrid_overlap_at_10: 0.0,
        passed,
        added: st.added,
        removed: st.removed,
    })
}
