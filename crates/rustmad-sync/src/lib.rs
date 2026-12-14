//! rustmad sync: copies a filled node to a new machine and keeps the two in step
//! (two-way, append only). Peers talk over HTTPS through the proxy; see
//! `docs/superpowers/specs/2026-12-12-node-sync-design.md`.

pub mod cli;
pub mod component;
pub mod config;
pub mod discover;
pub mod http;
pub mod index;
pub mod manifest;
pub mod maps;
pub mod merge;
pub mod ollama;
pub mod pair;
pub mod peer;
pub mod plan;
pub mod receive;
pub mod run;
pub mod sign;
pub mod tls;
pub mod wiki;

use std::sync::Arc;

/// Version of the peer protocol (`/sync/*`). A peer with another version is refused.
pub const SYNC_PROTOCOL: u32 = 1;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct AppState {
    pub cfg: Arc<config::Config>,
    pub codes: pair::Codes,
    /// Serializes changes of the peer file.
    pub peer_lock: tokio::sync::Mutex<()>,
    pub nonces: sign::Nonces,
    /// HTTP client for the own core and components (plain HTTP inside the node).
    pub http: reqwest::Client,
    pub runner: run::Runner,
    /// Background scans behind `/sync/manifest`.
    pub scans: manifest::Scans,
}

impl AppState {
    pub fn new(cfg: config::Config) -> Self {
        Self {
            cfg: Arc::new(cfg),
            codes: pair::Codes::default(),
            peer_lock: tokio::sync::Mutex::new(()),
            nonces: sign::Nonces::default(),
            http: reqwest::Client::new(),
            runner: run::Runner::default(),
            scans: manifest::Scans::default(),
        }
    }
}

/// Compare in constant time (lengths are not secret).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}
