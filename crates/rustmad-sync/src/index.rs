//! The index part of a sync run: the points of every source series the peer has and this
//! node lacks are copied, with their vectors, from the peer's core into the own core
//! (`/ops/sync/*`). Only between equal embedding models. Received uploads then get their
//! files entry: `indexed` when their series (`file:<name>`) is here, else `new`.

use crate::sign::Conn;
use futures_util::StreamExt;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Points per import request.
pub const BATCH: usize = 256;
/// Bytes per import request (the core takes at most 64 MiB).
pub const BATCH_BYTES: usize = 16 << 20;
/// The longest point line a peer may send.
pub const MAX_LINE: usize = 16 << 20;

/// The own core, reached with `sync_ops_token`.
#[derive(Clone)]
pub struct Core {
    client: reqwest::Client,
    url: String,
    token: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct IndexReport {
    pub series_copied: usize,
    pub points_inserted: u64,
    pub points_merged: u64,
    pub adopted_indexed: usize,
    pub adopted_new: usize,
    /// Why no points were copied (the embedding model differs).
    pub skipped: Option<String>,
}

fn enc(s: &str) -> String {
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

/// A collection name the core accepts: 1–255 of `A-Z a-z 0-9 _ -`.
pub fn valid_collection(c: &str) -> bool {
    !c.is_empty()
        && c.len() <= 255
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Core {
    pub fn new(client: reqwest::Client, url: &str, token: &str) -> Core {
        Core {
            client,
            url: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    /// A request to the own core (`path` from `/ops/sync/…`).
    pub fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.url))
            .bearer_auth(&self.token)
    }

    async fn json(&self, path: &str) -> Result<Value, String> {
        let r = self
            .req(reqwest::Method::GET, path)
            .send()
            .await
            .map_err(|e| format!("core: {e}"))?;
        if !r.status().is_success() {
            return Err(format!("core: HTTP {} for {path}", r.status()));
        }
        r.json().await.map_err(|e| format!("core: {e}"))
    }

    pub async fn adopt(&self, name: &str, indexed: bool) -> Result<(), String> {
        let r = self
            .req(reqwest::Method::POST, "/ops/sync/adopt")
            .json(&json!({"name": name, "indexed": indexed}))
            .send()
            .await
            .map_err(|e| format!("core: {e}"))?;
        if r.status().is_success() {
            Ok(())
        } else {
            Err(format!("core: adopt {name}: HTTP {}", r.status()))
        }
    }
}

async fn peer_json(peer: &Conn, path: &str) -> Result<Value, String> {
    let r = peer
        .req(reqwest::Method::GET, path, b"")
        .send()
        .await
        .map_err(|e| format!("peer: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("peer: HTTP {} for {path}", r.status()));
    }
    r.json().await.map_err(|e| format!("peer: {e}"))
}

fn series_set(v: &Value) -> BTreeSet<String> {
    v["series"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

fn names(v: &Value) -> Vec<String> {
    v["collections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

struct Import<'a> {
    core: &'a Core,
    collection: &'a str,
    model: &'a str,
    dim: u64,
    buf: Vec<u8>,
    lines: usize,
}

impl Import<'_> {
    async fn flush(&mut self, rep: &mut IndexReport) -> Result<(), String> {
        if self.lines == 0 {
            return Ok(());
        }
        let r = self
            .core
            .req(
                reqwest::Method::POST,
                &format!("/ops/sync/points?collection={}", enc(self.collection)),
            )
            .header("x-embed-model", self.model)
            .header("x-embed-dim", self.dim.to_string())
            .header("content-type", "application/x-ndjson")
            .body(std::mem::take(&mut self.buf))
            .send()
            .await
            .map_err(|e| format!("core: {e}"))?;
        if !r.status().is_success() {
            return Err(format!("core: import: HTTP {}", r.status()));
        }
        let v: Value = r.json().await.map_err(|e| format!("core: {e}"))?;
        rep.points_inserted += v["inserted"].as_u64().unwrap_or(0);
        rep.points_merged += v["merged"].as_u64().unwrap_or(0);
        self.lines = 0;
        Ok(())
    }

    async fn line(&mut self, l: &[u8], rep: &mut IndexReport) -> Result<(), String> {
        if l.iter().all(u8::is_ascii_whitespace) {
            return Ok(());
        }
        self.buf.extend_from_slice(l);
        self.buf.push(b'\n');
        self.lines += 1;
        if self.lines >= BATCH || self.buf.len() >= BATCH_BYTES {
            self.flush(rep).await?;
        }
        Ok(())
    }
}

/// Copies one series of the peer into the own core, in batches of [`BATCH`] points.
async fn copy_series(
    peer: &Conn,
    imp: &mut Import<'_>,
    series: &str,
    rep: &mut IndexReport,
) -> Result<(), String> {
    let path = format!(
        "/sync/index/points?collection={}&series={}",
        enc(imp.collection),
        enc(series)
    );
    let r = peer
        .req(reqwest::Method::GET, &path, b"")
        .send()
        .await
        .map_err(|e| format!("peer: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("peer: HTTP {} for series {series}", r.status()));
    }
    let mut stream = r.bytes_stream();
    let mut pending: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("peer: {e}"))?;
        // Only the new bytes are searched for line ends.
        let mut rest: &[u8] = &chunk;
        while let Some(i) = rest.iter().position(|b| *b == b'\n') {
            pending.extend_from_slice(&rest[..i]);
            if pending.len() > MAX_LINE {
                return Err(format!("peer: a point line in series {series} is too long"));
            }
            let line = std::mem::take(&mut pending);
            imp.line(&line, rep).await?;
            rest = &rest[i + 1..];
        }
        pending.extend_from_slice(rest);
        if pending.len() > MAX_LINE {
            return Err(format!("peer: a point line in series {series} is too long"));
        }
    }
    imp.line(&pending, rep).await?;
    imp.flush(rep).await
}

pub async fn sync(peer: &Conn, core: &Core, uploads: &[String]) -> Result<IndexReport, String> {
    let mut rep = IndexReport::default();
    let theirs = peer_json(peer, "/sync/index/info").await?;
    let ours = core.json("/ops/sync/info").await?;
    let same =
        theirs["embed_model"] == ours["embed_model"] && theirs["embed_dim"] == ours["embed_dim"];
    let mut have: BTreeSet<String> = BTreeSet::new();
    if !same {
        rep.skipped = Some(format!(
            "embed model differs: the peer has {} ({}), this node {} ({}); new documents are indexed here",
            theirs["embed_model"], theirs["embed_dim"], ours["embed_model"], ours["embed_dim"]
        ));
    } else {
        let model = ours["embed_model"].as_str().unwrap_or("").to_string();
        let dim = ours["embed_dim"].as_u64().unwrap_or(0);
        let local_cols = names(&ours);
        for col in names(&theirs).into_iter().filter(|c| valid_collection(c)) {
            let q = format!("?collection={}", enc(&col));
            let peer_series =
                series_set(&peer_json(peer, &format!("/sync/index/series{q}")).await?);
            let local_series = if local_cols.contains(&col) {
                series_set(&core.json(&format!("/ops/sync/series{q}")).await?)
            } else {
                BTreeSet::new()
            };
            let mut imp = Import {
                core,
                collection: &col,
                model: &model,
                dim,
                buf: Vec::new(),
                lines: 0,
            };
            for s in peer_series.difference(&local_series) {
                copy_series(peer, &mut imp, s, &mut rep).await?;
                rep.series_copied += 1;
            }
            have.extend(peer_series);
            have.extend(local_series);
        }
    }
    for u in uploads {
        let indexed = have.contains(&format!("file:{u}"));
        core.adopt(u, indexed).await?;
        if indexed {
            rep.adopted_indexed += 1;
        } else {
            rep.adopted_new += 1;
        }
    }
    Ok(rep)
}
