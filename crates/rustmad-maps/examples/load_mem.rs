//! Memory of loading a saved graph into the router: `load_mem <maps dir>`.
use std::time::Instant;

fn mem(label: &str, t: Instant) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let get = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024
    };
    eprintln!(
        "{label:>12}: rss {:>6} MB  peak {:>6} MB  {:>6.1}s",
        get("VmRSS:"),
        get("VmHWM:"),
        t.elapsed().as_secs_f32()
    );
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("maps dir"));
    let t = Instant::now();
    let (g, order) = rustmad_maps::graph::load(&dir).unwrap();
    mem("loaded", t);
    let (r, _) = rustmad_maps::route::Router::new(g, Some(order));
    mem("router", t);
    drop(r);
}
