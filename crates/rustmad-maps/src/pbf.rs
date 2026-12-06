//! Geofabrik PBF files: read them into the road graph (progress by bytes read).

use crate::graph::{build, Elem, RoadGraph};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// A reader that counts the bytes it gives out.
struct Counting<R> {
    inner: R,
    n: Arc<AtomicU64>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.n.fetch_add(k as u64, Ordering::Relaxed);
        Ok(k)
    }
}

fn each(paths: &[PathBuf], read: &Arc<AtomicU64>, f: &mut dyn FnMut(Elem)) -> Result<(), String> {
    for p in paths {
        let file = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
        let r = Counting {
            inner: std::io::BufReader::new(file),
            n: read.clone(),
        };
        osmpbf::ElementReader::new(r)
            .for_each(|e| match e {
                osmpbf::Element::Way(w) => f(Elem::Way {
                    id: w.id(),
                    refs: w.refs().collect(),
                    tags: w
                        .tags()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                }),
                osmpbf::Element::Node(n) => f(Elem::Node {
                    id: n.id(),
                    lat: n.lat(),
                    lon: n.lon(),
                    tags: n
                        .tags()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                }),
                osmpbf::Element::DenseNode(n) => f(Elem::Node {
                    id: n.id(),
                    lat: n.lat(),
                    lon: n.lon(),
                    tags: n
                        .tags()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                }),
                osmpbf::Element::Relation(_) => {}
            })
            .map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// Build the road graph from PBF files. `progress` gets 0…1 (two passes over the bytes).
pub fn read_pbf(paths: &[PathBuf], progress: &dyn Fn(f32)) -> Result<RoadGraph, String> {
    let total: u64 = paths
        .iter()
        .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum::<u64>()
        .max(1);
    let read = Arc::new(AtomicU64::new(0));
    let err: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let report =
        |r: &Arc<AtomicU64>| (r.load(Ordering::Relaxed) as f64 / (2 * total) as f64) as f32;
    let g = build(
        |f| {
            let mut last = 0.0;
            let mut tick = |e: Elem| {
                let p = report(&read);
                if p - last > 0.01 {
                    last = p;
                    progress(p * 0.9);
                }
                f(e)
            };
            if let Err(e) = each(paths, &read, &mut tick) {
                err.borrow_mut().get_or_insert(e);
            }
        },
        |f| {
            // The node pass takes most of the time: report it too (0.45 → 0.9).
            let mut last = 0.0;
            let mut tick = |e: Elem| {
                let p = report(&read);
                if p - last > 0.01 {
                    last = p;
                    progress(p * 0.9);
                }
                f(e)
            };
            if let Err(e) = each(paths, &read, &mut tick) {
                err.borrow_mut().get_or_insert(e);
            }
            progress(0.9);
        },
        &|_| {},
    );
    match err.into_inner() {
        Some(e) => Err(e),
        None => {
            progress(1.0);
            Ok(g)
        }
    }
}

/// Sea objects and the coastline from PBF files. `progress` gets 0…1 (two passes).
pub fn read_sea(
    paths: &[PathBuf],
    progress: &dyn Fn(f32),
) -> Result<(Vec<crate::sea::SeaObject>, Vec<crate::sea::CoastSeg>), String> {
    let total: u64 = paths
        .iter()
        .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum::<u64>()
        .max(1);
    let read = Arc::new(AtomicU64::new(0));
    let err: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let pass = |f: &mut dyn FnMut(Elem)| {
        let mut last = 0.0;
        let mut tick = |e: Elem| {
            let p = (read.load(Ordering::Relaxed) as f64 / (2 * total) as f64) as f32;
            if p - last > 0.01 {
                last = p;
                progress(p);
            }
            f(e)
        };
        if let Err(e) = each(paths, &read, &mut tick) {
            err.borrow_mut().get_or_insert(e);
        }
    };
    let out = crate::sea::objects::extract(pass, pass);
    match err.into_inner() {
        Some(e) => Err(e),
        None => {
            progress(1.0);
            Ok(out)
        }
    }
}

/// MD5 of a file, lowercase hex.
pub fn md5_file(p: &std::path::Path) -> Result<String, String> {
    use md5::{Digest, Md5};
    let mut f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut h = Md5::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let k = f.read(&mut buf).map_err(|e| e.to_string())?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The sum from a Geofabrik `.md5` file (`<hex>  <name>`), lowercase.
pub fn parse_md5(text: &str) -> Result<String, String> {
    let h = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(h)
    } else {
        Err("not an md5 sum".into())
    }
}
