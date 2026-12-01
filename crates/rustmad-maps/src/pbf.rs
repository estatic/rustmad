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
            if let Err(e) = each(paths, &read, f) {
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

/// MD5 of a file, lowercase hex.
fn md5_file(p: &std::path::Path) -> Result<String, String> {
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

/// Download a Geofabrik PBF to `dest`: resume `<dest>.part` with HTTP Range, check the
/// `.md5` published next to it. A good `dest` is kept. `progress(done, total)` in bytes.
pub async fn download(
    http: &reqwest::Client,
    url: &str,
    dest: &std::path::Path,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let want: String = http
        .get(format!("{url}.md5"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("{url}.md5: {e}"))?
        .text()
        .await
        .map_err(|e| e.to_string())?
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if want.len() != 32 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{url}.md5: not an md5 sum"));
    }
    if dest.exists() {
        let d = dest.to_path_buf();
        if tokio::task::spawn_blocking(move || md5_file(&d))
            .await
            .map_err(|e| e.to_string())??
            == want
        {
            return Ok(());
        }
    }
    let part = dest.with_extension("pbf.part");
    if let Some(dir) = part.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| e.to_string())?;
    }
    let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let mut req = http.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let mut resp = req.send().await.map_err(|e| format!("{url}: {e}"))?;
    let resumed = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    if !resumed && !resp.status().is_success() {
        return Err(format!("{url}: HTTP {}", resp.status()));
    }
    let start = if resumed { have } else { 0 };
    let total = start + resp.content_length().unwrap_or(0);
    let mut f = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(&part)
        .await
        .map_err(|e| e.to_string())?;
    let mut done = start;
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("{url}: {e}"))? {
        f.write_all(&chunk).await.map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        progress(done, total.max(done));
    }
    f.flush().await.map_err(|e| e.to_string())?;
    drop(f);
    let p2 = part.clone();
    let got = tokio::task::spawn_blocking(move || md5_file(&p2))
        .await
        .map_err(|e| e.to_string())??;
    if got != want {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{url}: md5 mismatch (got {got}, want {want})"));
    }
    std::fs::rename(&part, dest).map_err(|e| e.to_string())?;
    Ok(())
}
