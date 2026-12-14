//! File kinds: which files of a folder belong to a kind, their ids and hashes.
//! The id of an item is its path relative to the kind's folder (`/` separated); two
//! nodes hold the same item when id and sha256 match.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub kind: String,
    pub id: String,
    pub size: u64,
    pub sha256: String,
}

/// A kind name: lower case letters, digits, `-`, at most 32 characters.
pub fn valid_kind(kind: &str) -> bool {
    !kind.is_empty()
        && kind.len() <= 32
        && kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn ext_is(name: &str, ext: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
}

/// Whether the relative path (already checked by [`valid_id`]) belongs to the kind.
fn kind_accepts(kind: &str, parts: &[&str]) -> bool {
    let name = parts.last().copied().unwrap_or("");
    if name.ends_with(".part") || name.ends_with(".tmp") {
        return false;
    }
    match kind {
        "books" => parts.len() == 1 && ext_is(name, "zim"),
        "uploads" => parts.len() == 1 && !ext_is(name, "zim"),
        "models" => {
            parts.len() == 2 && matches!(parts[0], "chat" | "embed") && ext_is(name, "gguf")
        }
        // Region files of the maps component; its graph and sea data are built here.
        "maps" => {
            parts == ["catalog.json"]
                || parts.len() == 2
                    && match parts[0] {
                        "tiles" => name.ends_with(".pmtiles"),
                        "pbf" => name.ends_with(".osm.pbf"),
                        _ => false,
                    }
        }
        _ => true,
    }
}

/// The relative path of an id, or None when the id is not a safe path of this kind:
/// no absolute path, no `.`/`..`, no hidden part, no `\` or control character.
pub fn valid_id(kind: &str, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.len() > 1024 || id.contains('\\') || id.chars().any(char::is_control) {
        return None;
    }
    let parts: Vec<&str> = id.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || p.starts_with('.')) {
        return None;
    }
    if !kind_accepts(kind, &parts) {
        return None;
    }
    let rel = PathBuf::from(id);
    rel.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(rel)
}

/// `dir/rel` when no part of it is a symlink and it is a regular file.
pub fn resolve(dir: &Path, rel: &Path) -> Option<PathBuf> {
    let mut p = dir.to_path_buf();
    for c in rel.components() {
        p.push(c);
        let md = std::fs::symlink_metadata(&p).ok()?;
        if md.file_type().is_symlink() {
            return None;
        }
    }
    std::fs::symlink_metadata(&p).ok()?.is_file().then_some(p)
}

#[derive(Serialize, Deserialize, Clone)]
struct Cached {
    size: u64,
    mtime_ns: i128,
    sha256: String,
}

fn mtime_ns(md: &std::fs::Metadata) -> i128 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0)
}

pub fn sha256_file(p: &Path) -> io::Result<String> {
    use sha2::Digest;
    let mut f = std::fs::File::open(p)?;
    let mut h = sha2::Sha256::new();
    io::copy(&mut f, &mut h)?;
    Ok(crate::hex(&h.finalize()))
}

fn walk(dir: &Path, rel: &mut Vec<String>, out: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for e in rd {
        let e = e?;
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue; // not UTF-8: no id for it
        };
        if name.starts_with('.') {
            continue;
        }
        let ft = e.file_type()?; // does not follow symlinks
        rel.push(name);
        if ft.is_dir() {
            walk(&e.path(), rel, out)?;
        } else if ft.is_file() {
            out.push((rel.join("/"), e.path()));
        }
        rel.pop();
    }
    Ok(())
}

/// The items of `kind` in `dir`, sorted by id. Hashes are cached in `cache` by
/// (id, size, mtime).
pub fn scan(kind: &str, dir: &Path, cache: &Path) -> io::Result<Vec<Item>> {
    let mut files = Vec::new();
    walk(dir, &mut Vec::new(), &mut files)?;
    let mut known: HashMap<String, Cached> = std::fs::read(cache)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut changed = false;
    let mut items = Vec::new();
    for (id, path) in files {
        if valid_id(kind, &id).is_none() {
            continue;
        }
        let md = std::fs::symlink_metadata(&path)?;
        let (size, mt) = (md.len(), mtime_ns(&md));
        let sha = match known.get(&id) {
            Some(c) if c.size == size && c.mtime_ns == mt => c.sha256.clone(),
            _ => {
                let sha = sha256_file(&path)?;
                known.insert(
                    id.clone(),
                    Cached {
                        size,
                        mtime_ns: mt,
                        sha256: sha.clone(),
                    },
                );
                changed = true;
                sha
            }
        };
        items.push(Item {
            kind: kind.to_string(),
            id,
            size,
            sha256: sha,
        });
    }
    if changed {
        if let Some(d) = cache.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = cache.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(&known)?)?;
        std::fs::rename(&tmp, cache)?;
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(items)
}

/// A finished listing of one kind, or why the scan failed.
pub type Listing = Result<std::sync::Arc<Vec<Item>>, String>;

/// Scans of the kinds this node lists, one at a time per kind. A scan runs in the
/// background: it goes on when the request that started it gave up waiting.
#[derive(Default)]
pub struct Scans(std::sync::Mutex<HashMap<String, tokio::sync::watch::Receiver<Option<Listing>>>>);

impl Scans {
    /// The listing of `kind`. A running scan is joined; a finished one is reused for the
    /// later pages of a listing (`fresh` false); else `scan` starts a new one.
    pub fn get(
        &self,
        kind: &str,
        fresh: bool,
        scan: impl FnOnce() -> Listing + Send + 'static,
    ) -> tokio::sync::watch::Receiver<Option<Listing>> {
        let mut m = self.0.lock().unwrap();
        if let Some(rx) = m.get(kind) {
            let reuse = match &*rx.borrow() {
                None => true,
                Some(Ok(_)) => !fresh,
                Some(Err(_)) => false,
            };
            if reuse {
                return rx.clone();
            }
        }
        let (tx, rx) = tokio::sync::watch::channel(None);
        tokio::task::spawn_blocking(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(scan))
                .unwrap_or_else(|_| Err("scan panicked".into()));
            tx.send_replace(Some(r));
        });
        m.insert(kind.to_string(), rx.clone());
        rx
    }
}
