//! Background tasks for the Status page and the assistant: core jobs, component jobs
//! (last MQTT event per component) and the index migration (progress file).

use crate::jobs::{JobState, JobStatus};
use serde::Serialize;

/// Finished tasks stay in the list this long.
pub const KEEP_FINISHED_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Task {
    pub id: String,
    /// `index`, `reindex`, `curate`, `translate`, `component`, `migrate`.
    pub kind: String,
    pub title: String,
    /// `running`, `done`, `failed`, `stalled`.
    pub state: String,
    pub done: u64,
    pub total: u64,
    pub percent: f32,
    pub eta_secs: Option<u64>,
    /// Unix time (s) of the last change.
    pub updated: u64,
}

/// 0…100; zero total → 0.
pub fn percent(done: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    ((done as f64 / total as f64) * 100.0).min(100.0) as f32
}

/// A core job as a task. Re-index counts files; other jobs count articles.
pub fn from_job(j: &JobStatus, now: u64) -> Task {
    let kind = match j.path.as_str() {
        "*" => "reindex",
        "curate" => "curate",
        "translate" => "translate",
        "geo" => "geo",
        _ => "index",
    };
    let title = match kind {
        "index" => j
            .path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&j.path)
            .to_string(),
        _ => j.collection.clone(),
    };
    let (done, total) = match (j.files_done, j.files_total) {
        (Some(d), Some(t)) => (d as u64, t as u64),
        _ => (
            j.progress.articles_done as u64,
            j.progress.articles_total as u64,
        ),
    };
    let state = match j.state {
        JobState::Running => "running",
        JobState::Done => "done",
        JobState::Failed => "failed",
    };
    Task {
        id: j.id.clone(),
        kind: kind.into(),
        title,
        state: state.into(),
        done,
        total,
        percent: percent(done, total),
        eta_secs: if j.state == JobState::Running {
            j.eta_secs
        } else {
            None
        },
        updated: j.finished_at.unwrap_or(now),
    }
}

/// A component job from its last event. Fields of `data`: `percent`, `eta_secs`,
/// `done`/`total` (or `bytes_done`/`bytes_total`), `title` (or `region`).
pub fn from_component(id: &str, event: &str, data: &serde_json::Value, updated: u64) -> Task {
    let num = |a: &str, b: &str| data[a].as_u64().or_else(|| data[b].as_u64()).unwrap_or(0);
    let (done, total) = (num("done", "bytes_done"), num("total", "bytes_total"));
    let state = match event {
        "progress" => "running",
        "done" => "done",
        _ => "failed",
    };
    let detail = data["title"].as_str().or_else(|| data["region"].as_str());
    Task {
        id: format!("component:{id}"),
        kind: "component".into(),
        title: match detail {
            Some(d) => format!("{id}: {d}"),
            None => id.to_string(),
        },
        state: state.into(),
        done,
        total,
        percent: data["percent"]
            .as_f64()
            .map(|p| p.clamp(0.0, 100.0) as f32)
            .unwrap_or_else(|| percent(done, total)),
        eta_secs: if state == "running" {
            data["eta_secs"].as_u64()
        } else {
            None
        },
        updated,
    }
}

/// Stalled: a running migration that has not written progress for this long.
pub const STALLED_SECS: u64 = 600;

/// The index migration from `<index dir>/migrate.progress.json`; none if absent or broken.
pub fn from_migration(index_dir: &std::path::Path, now: u64) -> Option<Task> {
    use crate::index::migrate::{MigrateProgress, PROGRESS_FILE};
    let raw = std::fs::read(index_dir.join(PROGRESS_FILE)).ok()?;
    let p: MigrateProgress = serde_json::from_slice(&raw).ok()?;
    let state = if p.finished {
        "done"
    } else if now.saturating_sub(p.updated) > STALLED_SECS {
        "stalled"
    } else {
        "running"
    };
    Some(Task {
        id: "migrate".into(),
        kind: "migrate".into(),
        title: p.collection,
        state: state.into(),
        done: p.done,
        total: p.total,
        percent: percent(p.done, p.total),
        eta_secs: if state == "running" { p.eta_secs } else { None },
        updated: p.updated,
    })
}

/// Running tasks first, then the newest; finished ones older than a day are dropped.
pub fn collect(mut tasks: Vec<Task>, now: u64) -> Vec<Task> {
    tasks.retain(|t| t.state == "running" || now.saturating_sub(t.updated) <= KEEP_FINISHED_SECS);
    tasks.sort_by(|a, b| {
        (b.state == "running")
            .cmp(&(a.state == "running"))
            .then(b.updated.cmp(&a.updated))
    });
    tasks
}

/// Short text for the assistant: one line per task.
pub fn summary(tasks: &[Task]) -> String {
    if tasks.is_empty() {
        return "No background tasks.".into();
    }
    tasks
        .iter()
        .map(|t| {
            let left = t
                .eta_secs
                .map(|e| format!(", about {} left", crate::index::migrate::human_secs(e)))
                .unwrap_or_default();
            format!(
                "{} {}: {}, {:.0} % ({}/{}){left}",
                t.kind, t.title, t.state, t.percent, t.done, t.total
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
