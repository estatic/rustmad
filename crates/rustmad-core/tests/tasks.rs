use rustmad_core::ingest::IngestProgress;
use rustmad_core::jobs::{JobState, JobStatus};
use rustmad_core::tasks::{collect, from_job, percent, Task};

fn job(
    path: &str,
    state: JobState,
    done: usize,
    total: usize,
    files: Option<(usize, usize)>,
) -> JobStatus {
    let p = IngestProgress {
        articles_done: done,
        articles_total: total,
        ..IngestProgress::default()
    };
    JobStatus::for_test(path, state, p, files)
}

#[test]
fn percent_zero_total() {
    assert_eq!(percent(0, 0), 0.0);
    assert_eq!(percent(5, 10), 50.0);
    assert_eq!(percent(20, 10), 100.0);
}

#[test]
fn job_maps_articles() {
    let t = from_job(
        &job("/lib/physics.zim", JobState::Running, 25, 100, None),
        1000,
    );
    assert_eq!(
        (t.kind.as_str(), t.title.as_str(), t.state.as_str()),
        ("index", "physics.zim", "running")
    );
    assert_eq!((t.done, t.total, t.percent), (25, 100, 25.0));
    assert_eq!(t.updated, 1000);
}

#[test]
fn kinds_from_labels() {
    let k = |p: &str| from_job(&job(p, JobState::Running, 0, 0, None), 0).kind;
    assert_eq!(k("*"), "reindex");
    assert_eq!(k("curate"), "curate");
    assert_eq!(k("translate"), "translate");
}

#[test]
fn reindex_uses_files() {
    let t = from_job(&job("*", JobState::Running, 7, 10, Some((2, 8))), 0);
    assert_eq!((t.done, t.total, t.percent), (2, 8, 25.0));
}

fn task(id: &str, state: &str, updated: u64) -> Task {
    Task {
        id: id.into(),
        kind: "index".into(),
        title: id.into(),
        state: state.into(),
        done: 0,
        total: 0,
        percent: 0.0,
        eta_secs: None,
        updated,
    }
}

#[test]
fn running_first_old_finished_dropped() {
    let now = 200_000;
    let got = collect(
        vec![
            task("old", "done", now - 90_000),
            task("recent", "done", now - 100),
            task("run", "running", now),
            task("newer", "failed", now - 10),
        ],
        now,
    );
    let ids: Vec<&str> = got.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["run", "newer", "recent"]);
}
