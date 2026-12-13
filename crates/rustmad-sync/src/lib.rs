//! rustmad sync: copies a filled node to a new machine and keeps the two in step
//! (two-way, append only). Peers talk over HTTPS through the proxy; see
//! `docs/superpowers/specs/2026-12-12-node-sync-design.md`.

pub mod config;
pub mod http;

use std::sync::Arc;

/// Version of the peer protocol (`/sync/*`). A peer with another version is refused.
pub const SYNC_PROTOCOL: u32 = 1;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct AppState {
    pub cfg: Arc<config::Config>,
}

impl AppState {
    pub fn new(cfg: config::Config) -> Self {
        Self { cfg: Arc::new(cfg) }
    }
}
