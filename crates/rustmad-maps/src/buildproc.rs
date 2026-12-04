//! The routing graph build in a child process with a hard memory limit:
//! `rustmad-maps build-graph --mem-limit <bytes> --out <maps dir> <pbf>...`.
//!
//! The child reads the PBFs, builds the graph and the CCH order and saves them
//! (`graph::save`: `graph.new`, then the swap). It writes `progress <0..1>` lines to
//! stdout. When the build needs more memory than the limit, only the child dies and
//! the service reports the reason.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitStatus;

/// Why a child build failed.
#[derive(Debug, Clone, PartialEq)]
pub enum BuildError {
    /// The memory limit stopped it (abort on a failed allocation, or killed).
    Memory,
    /// Any other failure: the last stderr line.
    Failed(String),
}

/// Exit status + stderr of the child → the outcome.
pub fn classify(status: ExitStatus, stderr: &str) -> Result<(), BuildError> {
    if status.success() {
        return Ok(());
    }
    if stderr.contains("memory allocation") {
        return Err(BuildError::Memory);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        match status.signal() {
            // SIGABRT: Rust aborts on a failed allocation; SIGKILL: an OOM killer.
            Some(6 | 9) => return Err(BuildError::Memory),
            Some(s) => return Err(BuildError::Failed(format!("killed by signal {s}"))),
            None => {}
        }
    }
    let last = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("the graph build failed");
    Err(BuildError::Failed(last.to_string()))
}

/// Limit the address space of this process (`RLIMIT_AS`).
#[cfg(unix)]
fn set_mem_limit(bytes: u64) -> std::io::Result<()> {
    let lim = libc::rlimit {
        rlim_cur: bytes as libc::rlim_t,
        rlim_max: bytes as libc::rlim_t,
    };
    // SAFETY: setrlimit reads a valid, initialised struct; no memory is shared.
    if unsafe { libc::setrlimit(libc::RLIMIT_AS, &lim) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn set_mem_limit(_bytes: u64) -> std::io::Result<()> {
    Ok(())
}

/// Entry of `rustmad-maps build-graph …`; returns the exit code (2 — bad arguments).
pub fn run_child(args: &[OsString]) -> i32 {
    let mut limit: Option<u64> = None;
    let mut out: Option<PathBuf> = None;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--mem-limit") => match it.next().and_then(|v| v.to_str()?.parse().ok()) {
                Some(v) => limit = Some(v),
                None => {
                    eprintln!("build-graph: --mem-limit needs a number of bytes");
                    return 2;
                }
            },
            Some("--out") => match it.next() {
                Some(v) => out = Some(PathBuf::from(v)),
                None => {
                    eprintln!("build-graph: --out needs a folder");
                    return 2;
                }
            },
            _ => paths.push(PathBuf::from(a)),
        }
    }
    let Some(out) = out else {
        eprintln!("build-graph: give --out <maps dir>");
        return 2;
    };
    if paths.is_empty() {
        eprintln!("build-graph: give the PBF files");
        return 2;
    }
    if let Some(l) = limit {
        if let Err(e) = set_mem_limit(l) {
            eprintln!("build-graph: memory limit: {e}");
            return 1;
        }
    }
    // Reading is about 60 % of the time, the contraction order the rest.
    let g = match crate::pbf::read_pbf(&paths, &|f| println!("progress {:.3}", f * 0.6)) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let (router, order) = crate::route::Router::new(g, None);
    println!("progress 0.950");
    if let Err(e) = crate::graph::save(router.graph(), &order, &out) {
        eprintln!("save the graph: {e}");
        return 1;
    }
    println!("progress 1.000");
    0
}
