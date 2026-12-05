//! Temporary: memory per graph phase. `graph_mem <pbf>...`
use std::path::PathBuf;
use std::time::Instant;

fn mem(label: &str, t: Instant) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let get = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .unwrap_or("")
            .split_whitespace()
            .nth(1)
            .unwrap_or("0")
            .parse::<u64>()
            .unwrap_or(0)
            / 1024
    };
    eprintln!(
        "{label:>14}: rss {:>6} MB  peak {:>6} MB  {:>6.1}s",
        get("VmRSS:"),
        get("VmHWM:"),
        t.elapsed().as_secs_f32()
    );
}

fn main() {
    let paths: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let t = Instant::now();
    let g = rustmad_maps::pbf::read_pbf(&paths, &|f| {
        if (f * 10.0).fract() < 0.001 {
            mem(&format!("read {f:.2}"), t)
        }
    })
    .unwrap();
    mem("read_pbf done", t);
    eprintln!(
        "nodes {} arcs {} geom {}",
        g.node_count(),
        g.head.len(),
        g.geom_lat.len()
    );
    let (router, order) = rustmad_maps::route::Router::new(g, None);
    mem("router done", t);
    let dir =
        PathBuf::from(std::env::var("GRAPH_OUT").unwrap_or_else(|_| "/tmp/graph_mem_out".into()));
    let _ = std::fs::create_dir_all(&dir);
    rustmad_maps::graph::save(router.graph(), &order, &dir).unwrap();
    mem("save done", t);
    // COMPARE=<old out dir>: arc names and titles must be the same strings.
    if let Ok(old) = std::env::var("COMPARE") {
        let (a, _) = rustmad_maps::graph::load(std::path::Path::new(&old)).unwrap();
        let (b, _) = rustmad_maps::graph::load(&dir).unwrap();
        assert_eq!(a.head.len(), b.head.len());
        let bad = (0..a.head.len())
            .filter(|&i| {
                a.names[a.arc_name[i] as usize] != b.names[b.arc_name[i] as usize]
                    || a.names[a.arc_title[i] as usize] != b.names[b.arc_title[i] as usize]
            })
            .count();
        eprintln!(
            "names: old {} new {}, arcs with other names: {bad}",
            a.names.len(),
            b.names.len()
        );
    }
}
