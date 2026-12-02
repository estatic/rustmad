#![cfg(unix)]
//! Process-group runner shared by the core and the components.

use rustmad_proc::{run, spawn_group, ProcError};
use std::ffi::OsStr;
use std::path::Path;
use std::time::{Duration, Instant};

#[tokio::test]
async fn missing_program_is_missing() {
    let e = run(Path::new("/nonexistent/prog"), &[]).await.unwrap_err();
    assert!(matches!(e, ProcError::Missing(_)), "{e:?}");
}

#[tokio::test]
async fn failure_keeps_stderr_tail() {
    let e = run(
        Path::new("/bin/sh"),
        &[OsStr::new("-c"), OsStr::new("echo boom >&2; exit 3")],
    )
    .await
    .unwrap_err();
    match e {
        ProcError::Failed { stderr, .. } => assert_eq!(stderr, "boom"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn success_is_ok() {
    run(
        Path::new("/bin/sh"),
        &[OsStr::new("-c"), OsStr::new("exit 0")],
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn kill_stops_the_whole_group() {
    let dir = std::env::temp_dir().join(format!("rustmad-proc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("grandchild-ran");
    let script = format!("(sleep 2; touch {}) & wait", marker.display());
    let mut child = spawn_group(
        Path::new("/bin/sh"),
        &[OsStr::new("-c"), OsStr::new(&script)],
    )
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let t = Instant::now();
    child.kill();
    let r = child.wait().await;
    assert!(r.is_err(), "killed child must not report success");
    assert!(t.elapsed() < Duration::from_secs(1));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!marker.exists(), "grandchild survived the group kill");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stdin_reaches_the_child() {
    let f = std::env::temp_dir().join(format!("rustmad-proc-stdin-{}", std::process::id()));
    let _ = std::fs::remove_file(&f);
    let c = rustmad_proc::spawn_group_with_stdin(
        Path::new("/bin/sh"),
        &[
            OsStr::new("-c"),
            OsStr::new("cat > \"$1\""),
            OsStr::new("sh"),
            f.as_os_str(),
        ],
        b"secret".to_vec(),
    )
    .unwrap();
    c.wait().await.unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"secret");
}

#[tokio::test]
async fn output_with_stdin_returns_stdout() {
    let out = rustmad_proc::output_with_stdin(
        Path::new("/bin/sh"),
        &[OsStr::new("-c"), OsStr::new("tr a-z A-Z")],
        b"hello".to_vec(),
    )
    .await
    .unwrap();
    assert_eq!(out, b"HELLO");
}
