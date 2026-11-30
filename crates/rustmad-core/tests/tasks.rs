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

mod component {
    use rustmad_core::components::bus::{handle_publish, Components};
    use rustmad_core::components::registry::Registry;

    fn components() -> Components {
        let d = std::env::temp_dir().join(format!(
            "rustmad-tasks-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("components.toml");
        std::fs::write(
            &f,
            format!(
                "[[component]]\nid = \"maps\"\nbase_url = \"http://127.0.0.1:1\"\ntoken = \"{}\"\n",
                "t".repeat(40)
            ),
        )
        .unwrap();
        Components::new(Registry::load(&f, &d.join("components.json")).unwrap())
    }

    const PROGRESS: &str = r#"{"ts":"2026-11-30T10:00:00Z","data":{"regions_done":0,"regions_total":1,"bytes_done":500,"bytes_total":1000,"percent":50.0,"eta_secs":30,"region":"monaco"}}"#;

    #[test]
    fn component_progress_becomes_task() {
        let c = components();
        handle_publish(&c, "rustmad/maps/events/progress", PROGRESS.as_bytes());
        let t = c.component_tasks(1000);
        assert_eq!(t.len(), 1, "{t:?}");
        let t = &t[0];
        assert_eq!(
            (t.id.as_str(), t.kind.as_str(), t.state.as_str()),
            ("component:maps", "component", "running")
        );
        assert_eq!(
            (t.done, t.total, t.percent, t.eta_secs),
            (500, 1000, 50.0, Some(30))
        );
        assert_eq!(t.title, "maps: monaco");
    }

    #[test]
    fn done_event_ends_task() {
        let c = components();
        handle_publish(&c, "rustmad/maps/events/progress", PROGRESS.as_bytes());
        handle_publish(
            &c,
            "rustmad/maps/events/done",
            br#"{"ts":"x","data":{"percent":100.0,"bytes_done":1000,"bytes_total":1000}}"#,
        );
        let t = &c.component_tasks(1000)[0];
        assert_eq!(
            (t.state.as_str(), t.percent, t.eta_secs),
            ("done", 100.0, None)
        );
        handle_publish(
            &c,
            "rustmad/maps/events/failed",
            br#"{"ts":"x","data":{"reason":"boom"}}"#,
        );
        assert_eq!(c.component_tasks(1000)[0].state, "failed");
    }

    #[test]
    fn other_events_and_bad_payloads_ignored() {
        let c = components();
        handle_publish(&c, "rustmad/maps/events/tick", br#"{"ts":"x","data":{}}"#);
        handle_publish(&c, "rustmad/maps/events/progress", b"not json");
        handle_publish(
            &c,
            "rustmad/maps/events/progress",
            br#"{"ts":"x","data":"text"}"#,
        );
        assert!(c.component_tasks(1000).is_empty());
    }
}

mod migration {
    use rustmad_core::tasks::from_migration;

    fn dir(name: &str, body: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rustmad-mtask-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("migrate.progress.json"), body).unwrap();
        d
    }

    #[test]
    fn running_migration_is_a_task() {
        let d = dir(
            "run",
            r#"{"collection":"library","done":250,"total":1000,"eta_secs":60,"updated":1000,"finished":false}"#,
        );
        let t = from_migration(&d, 1100).unwrap();
        assert_eq!(
            (t.kind.as_str(), t.state.as_str(), t.title.as_str()),
            ("migrate", "running", "library")
        );
        assert_eq!(
            (t.done, t.total, t.percent, t.eta_secs),
            (250, 1000, 25.0, Some(60))
        );
    }

    #[test]
    fn stale_migration_is_stalled() {
        let d = dir(
            "stale",
            r#"{"collection":"library","done":250,"total":1000,"eta_secs":60,"updated":1000,"finished":false}"#,
        );
        let t = from_migration(&d, 1000 + 601).unwrap();
        assert_eq!((t.state.as_str(), t.eta_secs), ("stalled", None));
    }

    #[test]
    fn finished_migration_is_done() {
        let d = dir(
            "done",
            r#"{"collection":"wiki","done":5,"total":5,"eta_secs":0,"updated":1000,"finished":true}"#,
        );
        assert_eq!(from_migration(&d, 5000).unwrap().state, "done");
    }

    #[test]
    fn broken_or_missing_file_ignored() {
        let d = dir("broken", "{\"collection\": \"lib");
        assert!(from_migration(&d, 0).is_none());
        assert!(from_migration(std::path::Path::new("/nonexistent"), 0).is_none());
    }
}
