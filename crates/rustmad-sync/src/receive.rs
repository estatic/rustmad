//! Receiving one item from the peer: `<dest>/<id>.part`, resumed with `Range`, hash
//! checked, then linked to its final name. An existing file is never replaced.

use crate::manifest::{self, Item};
use crate::sign::Conn;
use futures_util::StreamExt;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum ReceiveError {
    Io(io::Error),
    Http(String),
    /// The bytes do not match the listed size or sha256.
    Hash,
    /// A different file with this name is here; it stays.
    Exists,
    DiskFull,
    /// The peer listed an id that is not a safe path of its kind.
    BadId,
}

impl std::fmt::Display for ReceiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReceiveError::Io(e) => write!(f, "{e}"),
            ReceiveError::Http(e) => write!(f, "{e}"),
            ReceiveError::Hash => f.write_str("the file does not match its hash"),
            ReceiveError::Exists => f.write_str("another file with this name is here"),
            ReceiveError::DiskFull => f.write_str("disk full"),
            ReceiveError::BadId => f.write_str("a bad item id"),
        }
    }
}

fn io_err(e: io::Error) -> ReceiveError {
    if e.kind() == io::ErrorKind::StorageFull {
        ReceiveError::DiskFull
    } else {
        ReceiveError::Io(e)
    }
}

/// Items asked for per manifest page (the server's maximum).
pub const PAGE: usize = 1000;
/// The largest manifest page body (1000 ids of at most 1 KiB, with room).
pub const MAX_PAGE_BYTES: usize = 4 << 20;
/// The most items of one kind taken from a peer.
pub const MAX_ITEMS: usize = 200_000;

/// Every item of a kind on the peer (`/sync/manifest`, page by page). A page with a
/// cursor must be full and the cursor must be its last id; at most [`MAX_ITEMS`].
/// The longest wait for the peer's first hashing of one kind.
const HASHING_MAX: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

/// One manifest page. While the peer hashes the kind (503 `hashing`) it asks again.
async fn manifest_page(conn: &Conn, path: &str, kind: &str) -> Result<reqwest::Response, String> {
    let t = std::time::Instant::now();
    let mut told = None::<std::time::Instant>;
    loop {
        let r = conn
            .req(reqwest::Method::GET, path, b"")
            .send()
            .await
            .map_err(|e| format!("peer: {e}"))?;
        if r.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            if v["error"] == "hashing" && t.elapsed() < HASHING_MAX {
                if told.is_none_or(|w| w.elapsed().as_secs() >= 60) {
                    eprintln!("rustmad-sync: the peer prepares the {kind} list (hashing)...");
                    told = Some(std::time::Instant::now());
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
            return Err(format!("peer: HTTP 503 for the {kind} list"));
        }
        if !r.status().is_success() {
            return Err(format!("peer: HTTP {} for the {kind} list", r.status()));
        }
        return Ok(r);
    }
}

pub async fn peer_items(conn: &Conn, kind: &str) -> Result<Vec<Item>, String> {
    let mut out: Vec<Item> = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let mut path = format!(
            "/sync/manifest?kind={}",
            utf8_percent_encode(kind, NON_ALPHANUMERIC)
        );
        if let Some(a) = &after {
            path.push_str(&format!(
                "&after={}",
                utf8_percent_encode(a, NON_ALPHANUMERIC)
            ));
        }
        let r = manifest_page(conn, &path, kind).await?;
        #[derive(serde::Deserialize)]
        struct Page {
            items: Vec<Item>,
            next: Option<String>,
        }
        let mut raw: Vec<u8> = Vec::new();
        let mut body = r.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| format!("peer: {e}"))?;
            if raw.len() + chunk.len() > MAX_PAGE_BYTES {
                return Err(format!("peer: a {kind} list page is too large"));
            }
            raw.extend_from_slice(&chunk);
        }
        let p: Page = serde_json::from_slice(&raw).map_err(|e| format!("peer: {e}"))?;
        let bad = || format!("peer: a bad page in the {kind} list");
        if p.items.len() > PAGE || p.items.iter().any(|i| i.kind != kind) {
            return Err(bad());
        }
        if out.len() + p.items.len() > MAX_ITEMS {
            return Err(format!("peer: too many {kind} items (over {MAX_ITEMS})"));
        }
        let Some(next) = p.next else {
            out.extend(p.items);
            return Ok(out);
        };
        let last = p.items.last().map(|i| i.id.as_str());
        let grows = after.as_deref().is_none_or(|a| next.as_str() > a);
        if p.items.len() != PAGE || last != Some(next.as_str()) || !grows {
            return Err(bad());
        }
        out.extend(p.items);
        after = Some(next);
    }
}

pub fn item_path(kind: &str, id: &str) -> String {
    format!(
        "/sync/item/{kind}?id={}",
        utf8_percent_encode(id, NON_ALPHANUMERIC)
    )
}

async fn hash_of(p: PathBuf) -> Result<String, ReceiveError> {
    tokio::task::spawn_blocking(move || manifest::sha256_file(&p))
        .await
        .map_err(|e| ReceiveError::Http(e.to_string()))?
        .map_err(io_err)
}

/// Fetches `item` into `dest` (the kind's folder). `rate_mbps`: 0 — no limit.
pub async fn fetch_item(
    conn: &Conn,
    item: &Item,
    dest: &Path,
    rate_mbps: u64,
) -> Result<PathBuf, ReceiveError> {
    let rel = manifest::valid_id(&item.kind, &item.id).ok_or(ReceiveError::BadId)?;
    let fin = dest.join(&rel);
    if let Ok(md) = std::fs::symlink_metadata(&fin) {
        if md.is_file() && md.len() == item.size && hash_of(fin.clone()).await? == item.sha256 {
            return Ok(fin);
        }
        return Err(ReceiveError::Exists);
    }
    let part = PathBuf::from(format!("{}.part", fin.display()));
    if let Some(d) = part.parent() {
        std::fs::create_dir_all(d).map_err(io_err)?;
    }
    let mut start = std::fs::symlink_metadata(&part)
        .map(|m| m.len())
        .unwrap_or(0);
    if start > item.size {
        let _ = std::fs::remove_file(&part);
        start = 0;
    }
    let r = download(conn, item, &part, start, rate_mbps).await;
    if let Err(e) = r {
        if matches!(e, ReceiveError::DiskFull | ReceiveError::Hash) {
            let _ = std::fs::remove_file(&part);
        }
        return Err(e);
    }
    let md = std::fs::metadata(&part).map_err(io_err)?;
    if md.len() != item.size || hash_of(part.clone()).await? != item.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(ReceiveError::Hash);
    }
    // A hard link never replaces an existing name.
    match std::fs::hard_link(&part, &fin) {
        Ok(()) => {
            let _ = std::fs::remove_file(&part);
            Ok(fin)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&part);
            Err(ReceiveError::Exists)
        }
        Err(e) => Err(io_err(e)),
    }
}

async fn download(
    conn: &Conn,
    item: &Item,
    part: &Path,
    start: u64,
    rate_mbps: u64,
) -> Result<(), ReceiveError> {
    if start == item.size && start > 0 {
        return Ok(());
    }
    let mut rb = conn.req(reqwest::Method::GET, &item_path(&item.kind, &item.id), b"");
    if start > 0 {
        rb = rb.header("range", format!("bytes={start}-"));
    }
    let resp = rb
        .send()
        .await
        .map_err(|e| ReceiveError::Http(e.to_string()))?;
    let append = match resp.status().as_u16() {
        206 if start > 0 => true,
        200 => false,
        s => return Err(ReceiveError::Http(format!("HTTP {s} for {}", item.id))),
    };
    let from = if append { start } else { 0 };
    // The headers must agree with the manifest before a byte is written.
    if let Some(len) = resp.content_length() {
        if from + len != item.size {
            return Err(ReceiveError::Hash);
        }
    }
    if append {
        let want = format!(
            "bytes {start}-{}/{}",
            item.size.saturating_sub(1),
            item.size
        );
        let got = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok());
        if got != Some(want.as_str()) {
            return Err(ReceiveError::Hash);
        }
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(part)
        .map_err(io_err)?;
    let bps = rate_mbps.saturating_mul(125_000);
    let t0 = Instant::now();
    let mut got: u64 = 0;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ReceiveError::Http(e.to_string()))?;
        // Never more than the listed size: a peer cannot fill the disk.
        if from + got + chunk.len() as u64 > item.size {
            return Err(ReceiveError::Hash);
        }
        f.write_all(&chunk).map_err(io_err)?;
        got += chunk.len() as u64;
        if bps > 0 {
            let due = Duration::from_secs_f64(got as f64 / bps as f64);
            if let Some(wait) = due.checked_sub(t0.elapsed()) {
                tokio::time::sleep(wait).await;
            }
        }
    }
    f.sync_all().map_err(io_err)
}
