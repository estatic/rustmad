#![cfg(unix)]

use rustmad_maps::buildproc::{classify, BuildError};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};

fn exited(code: i32) -> ExitStatus {
    ExitStatus::from_raw(code << 8)
}

fn signaled(sig: i32) -> ExitStatus {
    ExitStatus::from_raw(sig)
}

#[test]
fn success_is_ok() {
    assert_eq!(classify(exited(0), ""), Ok(()));
}

#[test]
fn abort_and_kill_are_memory() {
    assert_eq!(classify(signaled(6), ""), Err(BuildError::Memory));
    assert_eq!(classify(signaled(9), ""), Err(BuildError::Memory));
}

#[test]
fn allocation_message_is_memory() {
    let err = "progress 0.1\nmemory allocation of 8589934592 bytes failed\n";
    assert_eq!(classify(exited(1), err), Err(BuildError::Memory));
}

#[test]
fn other_failure_keeps_the_last_line() {
    assert_eq!(
        classify(exited(1), "first\nbad pbf: truncated\n\n"),
        Err(BuildError::Failed("bad pbf: truncated".into()))
    );
    assert_eq!(
        classify(signaled(11), ""),
        Err(BuildError::Failed("killed by signal 11".into()))
    );
}

#[test]
fn bad_arguments_fail() {
    let out = Command::new(env!("CARGO_BIN_EXE_rustmad-maps"))
        .args(["build-graph", "--mem-limit", "x"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// `RUSTMAD_PBF=<file> cargo test --release -p rustmad-maps --test buildproc -- --ignored`.
fn pbf() -> String {
    std::env::var("RUSTMAD_PBF").expect("RUSTMAD_PBF")
}

#[test]
#[ignore]
fn child_builds_a_loadable_graph() {
    let dir = std::env::temp_dir().join(format!("buildproc-ok-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rustmad-maps"))
        .args(["build-graph", "--mem-limit", "8589934592", "--out"])
        .arg(&dir)
        .arg(pbf())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(classify(out.status, &stderr), Ok(()), "{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.lines().any(|l| l.starts_with("progress 0.")),
        "{stdout}"
    );
    assert!(stdout.lines().any(|l| l == "progress 1.000"), "{stdout}");
    rustmad_maps::graph::load(&dir).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore]
fn child_over_the_limit_is_memory() {
    let dir = std::env::temp_dir().join(format!("buildproc-oom-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rustmad-maps"))
        .args(["build-graph", "--mem-limit", "67108864", "--out"])
        .arg(&dir)
        .arg(pbf())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        classify(out.status, &stderr),
        Err(BuildError::Memory),
        "{stderr}"
    );
    assert!(!dir.join("graph").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn limit_from_config_else_three_quarters_of_physical() {
    use rustmad_maps::buildproc::{limit_bytes, physical_memory};
    assert_eq!(limit_bytes(Some(2.0)), Some(2 * 1024 * 1024 * 1024));
    let phys = physical_memory();
    assert!(phys > 0);
    assert_eq!(limit_bytes(None), Some(phys / 4 * 3));
}

#[test]
fn estimate_and_reason() {
    use rustmad_maps::buildproc::{estimate, memory_reason};
    assert_eq!(estimate(1_000_000_000), 1_500_000_000);
    assert_eq!(estimate(0), 0);
    let r = memory_reason(10 * 1024 * 1024 * 1024, 21 * 1024 * 1024 * 1024);
    assert_eq!(
        r,
        "not enough memory for the routing graph (limit 10.0 GB, estimated need ~21.0 GB)"
    );
}

#[test]
fn serve_need_from_graph_files() {
    use rustmad_maps::buildproc::{serve_need, serve_reason, SERVE_BYTES_PER_GRAPH_BYTE};
    let dir = std::env::temp_dir().join(format!("serve-need-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("graph")).unwrap();
    std::fs::write(dir.join("graph/a.bin"), vec![0u8; 1000]).unwrap();
    std::fs::write(dir.join("graph/b.bin"), vec![0u8; 3000]).unwrap();
    assert_eq!(
        serve_need(&dir).unwrap(),
        (4000.0 * SERVE_BYTES_PER_GRAPH_BYTE) as u64
    );
    assert!(serve_need(&dir.join("none")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        serve_reason(10 * 1024 * 1024 * 1024, 14 * 1024 * 1024 * 1024),
        "routing graph too large for the memory limit (limit 10.0 GB, needs ~14.0 GB): routing is off"
    );
}

#[test]
fn build_sea_bad_arguments_fail() {
    let out = Command::new(env!("CARGO_BIN_EXE_rustmad-maps"))
        .args(["build-sea", "--out"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("build-sea:"), "{stderr}");
}

#[test]
#[ignore]
fn sea_child_writes_loadable_sea_data() {
    let dir = std::env::temp_dir().join(format!("buildproc-sea-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rustmad-maps"))
        .args(["build-sea", "--mem-limit", "4294967296", "--out"])
        .arg(&dir)
        .arg(pbf())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(classify(out.status, &stderr), Ok(()), "{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.lines().any(|l| l == "progress 1.000"), "{stdout}");
    rustmad_maps::sea::store::load(&dir).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
