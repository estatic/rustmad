//! Переезд коллекций из Qdrant в дисковый индекс без пересчёта эмбеддингов.
//!
//! Для каждой коллекции: центры IVF на выборке → все точки пачками (с
//! продолжением с места сбоя) → проверка качества: recall@10 поиска по смыслу
//! против точного перебора полных векторов Qdrant по фиксированным запросам.
//! Пока идёт переезд, файл `<dir>/MIGRATING` запрещает записи в Qdrant.

use crate::embed::Embedder;
use crate::index::collection::io;
use crate::index::{kmeans, quant, DiskIndex};
use crate::lexical;
use crate::qdrant::{Point, PointId, QdrantClient, QdrantError, Schema};
use crate::store::MIGRATING_FILE;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;

/// Запросы проверки качества (по одному в строке).
pub const CHECK_QUERIES: &str = include_str!("../../data/index-check-queries.txt");

/// Порог качества: средний recall@10 поиска по смыслу.
pub const RECALL_GATE: f32 = 0.9;

const STATE_KEY: &str = "migrate_state";
const CATCHUP_KEY: &str = "catchup_state";

/// Collections the core uses. Without `--collection` only these move, under these
/// names: Qdrant may be shared with other programs, and an alias (`library` →
/// `library_h`) resolves on read, so the disk collection gets the name the core asks for.
pub const CORE_COLLECTIONS: [&str; 2] = [crate::search::DEFAULT_COLLECTION, "wiki"];
pub(crate) const TOP: usize = 10;

#[derive(Debug, Clone)]
pub struct MigrateOptions {
    /// Точек в пачке `scroll`.
    pub batch: u64,
    /// Предел выборки для k-means.
    pub sample_max: usize,
    /// Число центров; `None` — `kmeans::k_for(число точек)`.
    pub k: Option<usize>,
    /// Для проверок: ошибка после стольких пачек основного прохода.
    pub fail_after_batches: Option<usize>,
}

impl Default for MigrateOptions {
    fn default() -> Self {
        Self {
            batch: 1000,
            sample_max: crate::index::collection::SAMPLE_MAX,
            k: None,
            fail_after_batches: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MigrateReport {
    pub collection: String,
    pub points: u64,
    pub recall_at_10: f32,
    pub hybrid_overlap_at_10: f32,
    pub passed: bool,
    /// Catch-up of a finished migration: points copied / deleted.
    pub added: u64,
    pub removed: u64,
}

/// Ход переезда коллекции: где продолжить и эталон точного перебора.
#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    next: Option<PointId>,
    done: bool,
    /// Для каждого запроса — топ-10 (id, косинус) по полным векторам.
    truth: Vec<Vec<(PointId, f32)>>,
    /// Points moved so far (progress across restarts).
    #[serde(default)]
    moved: u64,
}

/// Progress of the running migration, for the Status page: `<index dir>/migrate.progress.json`.
pub const PROGRESS_FILE: &str = "migrate.progress.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrateProgress {
    pub collection: String,
    pub done: u64,
    pub total: u64,
    pub eta_secs: Option<u64>,
    /// Unix time (s) of the last write.
    pub updated: u64,
    pub finished: bool,
}

fn write_progress(dir: &std::path::Path, p: &MigrateProgress) {
    let tmp = dir.join(format!("{PROGRESS_FILE}.tmp"));
    if let Ok(body) = serde_json::to_vec(p) {
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(PROGRESS_FILE));
        }
    }
}

/// `2 h 05 min`, `15 min`, `40 s`.
pub fn human_secs(s: u64) -> String {
    match s {
        s if s >= 3600 => format!("{} h {:02} min", s / 3600, (s % 3600) / 60),
        s if s >= 60 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// Запросы из `CHECK_QUERIES`: непустые строки без `#`.
pub fn check_queries() -> Vec<String> {
    CHECK_QUERIES
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect()
}

pub(crate) fn dotf(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Вставка в топ-10 без повторов id (повтор пачки после сбоя ничего не меняет).
pub(crate) fn push_top(top: &mut Vec<(PointId, f32)>, id: &PointId, score: f32) {
    if top.iter().any(|(i, _)| i == id) {
        return;
    }
    if top.len() < TOP {
        top.push((id.clone(), score));
    } else if let Some(min) = top
        .iter()
        .enumerate()
        .min_by(|a, b| a.1 .1.total_cmp(&b.1 .1))
        .map(|(i, _)| i)
    {
        if score > top[min].1 {
            top[min] = (id.clone(), score);
        }
    }
}

/// Переносит коллекции (все или `only`). Пишет отчёт в `report`.
/// Не прошла порог хоть одна — флаг `MIGRATING` удаляется (переключения нет).
pub async fn migrate(
    qdrant: &QdrantClient,
    disk: &DiskIndex,
    embedder: &Embedder,
    queries: &[String],
    only: Option<&str>,
    opts: &MigrateOptions,
    report: &mut dyn Write,
) -> Result<Vec<MigrateReport>, QdrantError> {
    let flag = disk.dir().join(MIGRATING_FILE);
    std::fs::write(&flag, b"").map_err(io)?;
    let names = match only {
        Some(n) => vec![n.to_string()],
        None => {
            let mut v = Vec::new();
            for n in CORE_COLLECTIONS {
                match qdrant.collection_info(n).await {
                    Ok(_) => v.push(n.to_string()),
                    Err(QdrantError::Status { status: 404, .. }) => {}
                    Err(e) => return Err(e),
                }
            }
            v
        }
    };
    let qvecs = embed_queries(embedder, queries).await?;
    let mut out = Vec::new();
    for name in names {
        let r = migrate_one(qdrant, disk, &name, queries, &qvecs, opts, report).await?;
        out.push(r);
    }
    if out.iter().any(|r| !r.passed) {
        std::fs::remove_file(&flag).map_err(io)?;
        let _ = writeln!(
            report,
            "migrate-index: порог не пройден — переключения нет, записи в Qdrant разрешены"
        );
    } else {
        let _ = writeln!(
            report,
            "migrate-index: все коллекции прошли порог; переключение: [index] backend = \"disk\" и перезапуск"
        );
    }
    Ok(out)
}

/// Normalized embeddings of the check queries.
pub(crate) async fn embed_queries(
    embedder: &Embedder,
    queries: &[String],
) -> Result<Vec<Vec<f32>>, QdrantError> {
    let mut qvecs = Vec::with_capacity(queries.len());
    for q in queries {
        let mut v = embedder
            .embed_query(q)
            .await
            .map_err(|e| QdrantError::Io(format!("embedding: {e}")))?;
        quant::normalize(&mut v);
        qvecs.push(v);
    }
    Ok(qvecs)
}

async fn migrate_one(
    qdrant: &QdrantClient,
    disk: &DiskIndex,
    name: &str,
    queries: &[String],
    qvecs: &[Vec<f32>],
    opts: &MigrateOptions,
    report: &mut dyn Write,
) -> Result<MigrateReport, QdrantError> {
    let (schema, dim, count) = qdrant.collection_info(name).await?;
    disk.ensure_collection(name, dim).await?;
    let col = disk.col(name)?;
    let saved: Option<State> = match col.get_meta(STATE_KEY)? {
        Some(b) => {
            Some(serde_json::from_slice(&b).map_err(|e| QdrantError::Decode(e.to_string()))?)
        }
        None => None,
    };
    let _ = writeln!(report, "migrate-index: {name}: {count} точек в Qdrant");

    // Центры — до записи точек (только для новой пустой коллекции).
    if saved.is_none() && col.is_empty()? {
        let k = opts.k.unwrap_or_else(|| kmeans::k_for(count));
        if k > 1 {
            let d = dim.max(1) as usize;
            let mut sample: Vec<f32> = Vec::new();
            let mut offset = None;
            loop {
                let (page, next) = qdrant.scroll_vectors(name, opts.batch, offset).await?;
                for (_, v, _) in page {
                    if sample.len() / d >= opts.sample_max {
                        break;
                    }
                    sample.extend(v);
                }
                match next {
                    Some(n) if sample.len() / d < opts.sample_max => offset = Some(n),
                    _ => break,
                }
            }
            let _ = writeln!(
                report,
                "migrate-index: {name}: обучение {k} центров на {} точках",
                sample.len() / dim as usize
            );
            let d = dim as usize;
            let cents = tokio::task::spawn_blocking(move || {
                kmeans::train(&sample, d, k, crate::index::collection::TRAIN_ITERS, 0x5eed)
            })
            .await
            .map_err(io)?;
            let c = col.clone();
            tokio::task::spawn_blocking(move || c.install_centroids(cents))
                .await
                .map_err(io)??;
        }
    }

    let mut state = saved.unwrap_or_default();
    state.truth.resize_with(qvecs.len(), Vec::new);
    let mut batches = 0usize;
    let started = std::time::Instant::now();
    let start_moved = state.moved;
    let pct = |m: u64| {
        (m.min(count) * 100)
            .checked_div(count)
            .map_or(100, |p| p as u32)
    };
    let mut last_pct = pct(state.moved);
    let mut cu = CatchUp::default();
    if state.done {
        cu = catch_up(qdrant, disk, &col, name, schema, qvecs, &mut state, opts).await?;
        let _ = writeln!(
            report,
            "migrate-index: {name}: догнано +{}, −{}",
            cu.added, cu.removed
        );
    }
    while !state.done {
        let (page, next) = qdrant
            .scroll_vectors(name, opts.batch, state.next.clone())
            .await?;
        let mut pts = Vec::with_capacity(page.len());
        for (id, v, payload) in page {
            let mut n = v.clone();
            quant::normalize(&mut n);
            for (qi, q) in qvecs.iter().enumerate() {
                push_top(&mut state.truth[qi], &id, dotf(q, &n));
            }
            pts.push(Point {
                id,
                vector: v,
                payload,
                sparse: None,
            });
        }
        let n = pts.len() as u64;
        disk.upsert(name, pts).await?;
        state.done = next.is_none();
        state.next = next;
        state.moved += n;
        let bytes = serde_json::to_vec(&state).map_err(io)?;
        let c = col.clone();
        tokio::task::spawn_blocking(move || c.set_meta(&[(STATE_KEY, &bytes)]))
            .await
            .map_err(io)??;
        let fresh = state.moved.saturating_sub(start_moved);
        let left = count.saturating_sub(state.moved);
        let eta = (fresh > 0).then(|| started.elapsed().as_secs() * left / fresh);
        write_progress(
            disk.dir(),
            &MigrateProgress {
                collection: name.to_string(),
                done: state.moved.min(count),
                total: count,
                eta_secs: eta,
                updated: crate::jobs::unix_now(),
                finished: false,
            },
        );
        let p = pct(state.moved);
        if p > last_pct {
            last_pct = p;
            let tail = match eta {
                Some(e) if p < 100 => format!(", about {} left", human_secs(e)),
                _ => String::new(),
            };
            let _ = writeln!(
                report,
                "migrate-index: {name}: {p}% ({}/{count}){tail}",
                state.moved.min(count)
            );
        }
        batches += 1;
        if opts.fail_after_batches.is_some_and(|n| batches >= n) && !state.done {
            return Err(QdrantError::Io(format!(
                "test hook: stop after {batches} batches"
            )));
        }
    }

    // Качество: recall@10 по смыслу и (для сведения) совпадение гибридного топа.
    let mut recall_sum = 0.0f32;
    let mut overlap_sum = 0.0f32;
    for (qi, q) in qvecs.iter().enumerate() {
        let truth: HashSet<&PointId> = state.truth[qi].iter().map(|(id, _)| id).collect();
        let hits = disk.search_dense(name, q.clone(), TOP as u64).await?;
        let found = hits.iter().filter(|h| truth.contains(&h.id)).count();
        recall_sum += if truth.is_empty() {
            1.0
        } else {
            found as f32 / truth.len() as f32
        };
        let theirs = match schema {
            Schema::Hybrid => {
                qdrant
                    .search_hybrid(
                        name,
                        q.clone(),
                        lexical::query_vector(&queries[qi]),
                        TOP as u64,
                        (TOP * 4) as u64,
                    )
                    .await
            }
            Schema::Dense => qdrant.search(name, q.clone(), TOP as u64, None).await,
        };
        let ours = disk
            .search_hybrid(name, q.clone(), &queries[qi], TOP as u64, (TOP * 4) as u64)
            .await?;
        if let Ok(theirs) = theirs {
            let theirs: HashSet<PointId> = theirs.into_iter().map(|h| h.id).collect();
            let common = ours.iter().filter(|h| theirs.contains(&h.id)).count();
            overlap_sum += common as f32 / theirs.len().max(1) as f32;
        }
    }
    let nq = qvecs.len().max(1) as f32;
    let recall = if qvecs.is_empty() {
        1.0
    } else {
        recall_sum / nq
    };
    let overlap = overlap_sum / nq;
    let points = disk.count(name).await?;
    let passed = recall >= RECALL_GATE;
    write_progress(
        disk.dir(),
        &MigrateProgress {
            collection: name.to_string(),
            done: points,
            total: count.max(points),
            eta_secs: Some(0),
            updated: crate::jobs::unix_now(),
            finished: true,
        },
    );
    let _ = writeln!(
        report,
        "migrate-index: {name}: точек {points}, recall@10 {recall:.3} (порог {RECALL_GATE}), \
         совпадение гибридного топ-10 с Qdrant {overlap:.3} — {}",
        if passed {
            "пройдено"
        } else {
            "НЕ пройдено"
        }
    );
    Ok(MigrateReport {
        collection: name.to_string(),
        points,
        recall_at_10: recall,
        hybrid_overlap_at_10: overlap,
        passed,
        added: cu.added,
        removed: cu.removed,
    })
}

/// One row of `check-index`: recall and search time at one `nprobe`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckRow {
    pub nprobe: usize,
    pub recall_at_10: f32,
    pub ms_per_query: f64,
}

/// Recall@10 of the dense search of a migrated collection at each `nprobe`, against
/// the exact top-10 saved by `migrate-index`. Reads only: no Qdrant, no flag change.
pub async fn check(
    disk: &DiskIndex,
    embedder: &Embedder,
    queries: &[String],
    name: &str,
    nprobes: &[usize],
    report: &mut dyn Write,
) -> Result<Vec<CheckRow>, QdrantError> {
    let col = disk.col(name)?;
    let state: State = match col.get_meta(STATE_KEY)? {
        Some(b) => serde_json::from_slice(&b).map_err(|e| QdrantError::Decode(e.to_string()))?,
        None => State::default(),
    };
    if !state.done || state.truth.len() != queries.len() {
        return Err(QdrantError::Io(format!(
            "{name}: no finished migration with these check queries; run migrate-index first"
        )));
    }
    let mut qvecs = Vec::with_capacity(queries.len());
    for q in queries {
        let mut v = embedder
            .embed_query(q)
            .await
            .map_err(|e| QdrantError::Io(format!("embedding: {e}")))?;
        quant::normalize(&mut v);
        qvecs.push(v);
    }
    let truth: Vec<HashSet<PointId>> = state
        .truth
        .iter()
        .map(|t| t.iter().map(|(id, _)| id.clone()).collect())
        .collect();
    let truth = std::sync::Arc::new(truth);
    let qvecs = std::sync::Arc::new(qvecs);
    let mut rows = Vec::new();
    for &np in nprobes {
        let (c, t, qv) = (col.clone(), truth.clone(), qvecs.clone());
        let (recall, ms) = tokio::task::spawn_blocking(move || {
            let start = std::time::Instant::now();
            let mut sum = 0.0f32;
            for (q, want) in qv.iter().zip(t.iter()) {
                let hits = c.search_dense(q, TOP, np)?;
                let found = hits.iter().filter(|h| want.contains(&h.id)).count();
                sum += if want.is_empty() {
                    1.0
                } else {
                    found as f32 / want.len() as f32
                };
            }
            let n = qv.len().max(1);
            Ok::<_, QdrantError>((
                sum / n as f32,
                start.elapsed().as_secs_f64() * 1000.0 / n as f64,
            ))
        })
        .await
        .map_err(io)??;
        let _ = writeln!(
            report,
            "check-index: {name}: nprobe {np}, recall@10 {recall:.3} (порог {RECALL_GATE}), {ms:.0} ms/запрос"
        );
        rows.push(CheckRow {
            nprobe: np,
            recall_at_10: recall,
            ms_per_query: ms,
        });
    }
    Ok(rows)
}

/// Progress of a catch-up pass (meta key `catchup_state`; empty — none).
#[derive(Debug, Default, Serialize, Deserialize)]
struct CatchUp {
    /// Pass A (copy points missing on disk) is done; pass B deletes.
    deleting: bool,
    next_qdrant: Option<PointId>,
    next_disk: Option<PointId>,
    added: u64,
    removed: u64,
}

async fn save_meta(
    col: &std::sync::Arc<crate::index::collection::Collection>,
    state: &State,
    cu: Option<&CatchUp>,
) -> Result<(), QdrantError> {
    let s = serde_json::to_vec(state).map_err(io)?;
    let c = match cu {
        Some(cu) => serde_json::to_vec(cu).map_err(io)?,
        None => Vec::new(),
    };
    let col = col.clone();
    tokio::task::spawn_blocking(move || col.set_meta(&[(STATE_KEY, &s), (CATCHUP_KEY, &c)]))
        .await
        .map_err(io)?
}

/// A finished migration: copy the points added to Qdrant since, delete the points
/// removed from it. Pages through ids on both sides (no full id set in memory);
/// resumes from `catchup_state`. Payload changes of existing points are not compared.
#[allow(clippy::too_many_arguments)]
async fn catch_up(
    qdrant: &QdrantClient,
    disk: &DiskIndex,
    col: &std::sync::Arc<crate::index::collection::Collection>,
    name: &str,
    schema: Schema,
    qvecs: &[Vec<f32>],
    state: &mut State,
    opts: &MigrateOptions,
) -> Result<CatchUp, QdrantError> {
    let mut cu: CatchUp = match col.get_meta(CATCHUP_KEY)? {
        Some(b) if !b.is_empty() => {
            serde_json::from_slice(&b).map_err(|e| QdrantError::Decode(e.to_string()))?
        }
        _ => CatchUp::default(),
    };
    let using = match schema {
        Schema::Hybrid => Some(crate::qdrant::DENSE),
        Schema::Dense => None,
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
    while !cu.deleting {
        let (ids, next) = qdrant
            .scroll_ids(name, opts.batch, cu.next_qdrant.clone())
            .await?;
        let have = disk.contains(name, &ids).await?;
        let missing: Vec<PointId> = ids
            .into_iter()
            .zip(have)
            .filter(|(_, h)| !h)
            .map(|(id, _)| id)
            .collect();
        let got = qdrant.get_vectors(name, &missing, using).await?;
        cu.added += got.len() as u64;
        let mut pts = Vec::with_capacity(got.len());
        for (id, v, payload) in got {
            let mut n = v.clone();
            quant::normalize(&mut n);
            for (qi, q) in qvecs.iter().enumerate() {
                push_top(&mut state.truth[qi], &id, dotf(q, &n));
            }
            pts.push(Point {
                id,
                vector: v,
                payload,
                sparse: None,
            });
        }
        disk.upsert(name, pts).await?;
        cu.deleting = next.is_none();
        cu.next_qdrant = next;
        save_meta(col, state, Some(&cu)).await?;
        batches += 1;
        hook(batches)?;
    }
    loop {
        let (ids, next) = disk
            .scroll_ids(name, cu.next_disk.clone(), opts.batch as usize)
            .await?;
        let present: HashSet<PointId> =
            qdrant.existing_ids(name, &ids).await?.into_iter().collect();
        let gone: Vec<PointId> = ids.into_iter().filter(|i| !present.contains(i)).collect();
        if !gone.is_empty() {
            disk.delete_points(name, &gone).await?;
            cu.removed += gone.len() as u64;
            let gone: HashSet<&PointId> = gone.iter().collect();
            for t in &mut state.truth {
                t.retain(|(id, _)| !gone.contains(id));
            }
        }
        // The page boundary may itself be deleted: the next page starts after it all the same.
        let last = next.is_none();
        cu.next_disk = next;
        if last {
            save_meta(col, state, None).await?;
            return Ok(cu);
        }
        save_meta(col, state, Some(&cu)).await?;
        batches += 1;
        hook(batches)?;
    }
}

/// `migrate-index` from a config file: opens both indexes, runs the direction, and
/// with `switch` writes `[index] backend` when every collection passed the gate.
/// `Ok(true)` — all passed.
pub async fn run_migrate(
    config: &std::path::Path,
    direction: crate::cli::Direction,
    only: Option<&str>,
    switch: bool,
    opts: &MigrateOptions,
    out: &mut dyn Write,
) -> Result<bool, QdrantError> {
    use crate::cli::Direction;
    use crate::config::{set_index_backend, Backend, Config};
    let cfg = Config::load(config).map_err(|e| QdrantError::Io(e.to_string()))?;
    let disk = DiskIndex::open(cfg.index.dir.clone(), cfg.index.nprobe)?;
    let qdrant = QdrantClient::new(&cfg.qdrant_url);
    let embedder = Embedder::new(&cfg.provider, &cfg.embed_model);
    let queries = check_queries();
    let (reports, target) = match direction {
        Direction::FromQdrant => (
            migrate(&qdrant, &disk, &embedder, &queries, only, opts, out).await?,
            Backend::Disk,
        ),
        Direction::ToQdrant => (
            crate::index::to_qdrant::to_qdrant(
                &disk, &qdrant, &queries, &embedder, only, opts, out,
            )
            .await?,
            Backend::Qdrant,
        ),
    };
    let passed = reports.iter().all(|r| r.passed);
    if passed && switch {
        set_index_backend(config, target).map_err(io)?;
        let _ = writeln!(
            out,
            "migrate-index: backend = \"{}\" записан в {}; перезапустите ядро",
            if target == Backend::Disk {
                "disk"
            } else {
                "qdrant"
            },
            config.display()
        );
    }
    Ok(passed)
}
