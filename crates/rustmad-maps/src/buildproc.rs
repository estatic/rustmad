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

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Memory of a routing graph job per byte of PBF input: the build child and then the
/// service holding the router. 25 regions (9.6 GB PBF): build peak 9.8 GB, the service
/// with the router 10.5 GB (peak 13.3 GB) → about 1.4; rounded up. A small extract has a
/// higher ratio (Slovakia 2.1) but fits anyway; the hard limit is the real guard.
pub const GRAPH_BYTES_PER_PBF_BYTE: f64 = 1.5;

/// Memory of the service holding a loaded router per byte of the saved `graph/` files
/// (25 regions: 4.4 GB of files → 13.3 GB peak).
pub const SERVE_BYTES_PER_GRAPH_BYTE: f64 = 3.1;

/// Estimated memory to load the saved graph of `<dir>/graph` into the router.
pub fn serve_need(dir: &std::path::Path) -> std::io::Result<u64> {
    let mut total = 0u64;
    for e in std::fs::read_dir(dir.join("graph"))? {
        total += e?.metadata()?.len();
    }
    Ok((total as f64 * SERVE_BYTES_PER_GRAPH_BYTE) as u64)
}

/// The text when a saved graph is too large to load.
pub fn serve_reason(limit: u64, need: u64) -> String {
    format!(
        "routing graph too large for the memory limit (limit {:.1} GB, needs ~{:.1} GB): routing is off",
        limit as f64 / GIB,
        need as f64 / GIB
    )
}

/// None when the saved graph fits `limit` (or no limit); else the reason.
pub fn serve_check(dir: &std::path::Path, limit: Option<u64>) -> Option<String> {
    let need = serve_need(dir).ok()?;
    limit.filter(|l| need > *l).map(|l| serve_reason(l, need))
}

/// Estimated memory the build needs for PBFs of `pbf_bytes` in total.
pub fn estimate(pbf_bytes: u64) -> u64 {
    (pbf_bytes as f64 * GRAPH_BYTES_PER_PBF_BYTE) as u64
}

/// The text of a refusal or a failure for lack of memory.
pub fn memory_reason(limit: u64, need: u64) -> String {
    format!(
        "not enough memory for the routing graph (limit {:.1} GB, estimated need ~{:.1} GB)",
        limit as f64 / GIB,
        need as f64 / GIB
    )
}

/// The child's memory limit: `graph_memory_gb`, else 75 % of the physical memory;
/// none when the physical memory is unknown.
pub fn limit_bytes(graph_memory_gb: Option<f64>) -> Option<u64> {
    match graph_memory_gb {
        Some(gb) => Some((gb * GIB) as u64),
        None => match physical_memory() {
            0 => None,
            p => Some(p / 4 * 3),
        },
    }
}

/// Physical memory in bytes (0 — unknown). Inside a jail this is the host's memory.
pub fn physical_memory() -> u64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("MemTotal:"))?
                    .split_whitespace()
                    .nth(1)?
                    .parse::<u64>()
                    .ok()
            })
            .map_or(0, |kb| kb * 1024)
    }
    #[cfg(target_os = "freebsd")]
    {
        let mut v: libc::c_ulong = 0;
        let mut len = std::mem::size_of::<libc::c_ulong>();
        // SAFETY: the name is a NUL-terminated literal; v and len describe a valid buffer.
        let rc = unsafe {
            libc::sysctlbyname(
                c"hw.physmem".as_ptr(),
                (&mut v as *mut libc::c_ulong).cast(),
                &mut len,
                std::ptr::null(),
                0,
            )
        };
        if rc == 0 {
            v as u64
        } else {
            0
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        0
    }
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

/// Arguments of a build child: `--mem-limit <bytes> --out <dir> <pbf>...`.
/// Err: the exit code (2 — bad arguments), the message is printed.
fn parse_args(name: &str, args: &[OsString]) -> Result<(PathBuf, Vec<PathBuf>), i32> {
    let mut limit: Option<u64> = None;
    let mut out: Option<PathBuf> = None;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--mem-limit") => match it.next().and_then(|v| v.to_str()?.parse().ok()) {
                Some(v) => limit = Some(v),
                None => {
                    eprintln!("{name}: --mem-limit needs a number of bytes");
                    return Err(2);
                }
            },
            Some("--out") => match it.next() {
                Some(v) => out = Some(PathBuf::from(v)),
                None => {
                    eprintln!("{name}: --out needs a folder");
                    return Err(2);
                }
            },
            _ => paths.push(PathBuf::from(a)),
        }
    }
    let Some(out) = out else {
        eprintln!("{name}: give --out <maps dir>");
        return Err(2);
    };
    if paths.is_empty() {
        eprintln!("{name}: give the PBF files");
        return Err(2);
    }
    if let Some(l) = limit {
        if let Err(e) = set_mem_limit(l) {
            eprintln!("{name}: memory limit: {e}");
            return Err(1);
        }
    }
    Ok((out, paths))
}

/// Entry of `rustmad-maps build-graph …`; returns the exit code (2 — bad arguments).
pub fn run_child(args: &[OsString]) -> i32 {
    let (out, paths) = match parse_args("build-graph", args) {
        Ok(v) => v,
        Err(code) => return code,
    };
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

/// Entry of `rustmad-maps build-sea …`: sea objects and the coastline into
/// `<out>/sea` (`sea::store::save`); returns the exit code (2 — bad arguments).
pub fn run_sea_child(args: &[OsString]) -> i32 {
    let (out, paths) = match parse_args("build-sea", args) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let (objects, coast) =
        match crate::pbf::read_sea(&paths, &|f| println!("progress {:.3}", f * 0.95)) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        };
    if let Err(e) = crate::sea::store::save(&out, &objects, &coast) {
        eprintln!("save the sea data: {e}");
        return 1;
    }
    println!("progress 1.000");
    0
}
