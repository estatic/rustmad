//! rustmad maps component: region catalog, VersaTiles extracts, PMTiles serving.
//! Spec: `docs/superpowers/specs/2026-11-30-maps-design.md`.

pub mod catalog;
pub mod config;
pub mod error;
pub mod http;
pub mod manifest;

use config::Config;

/// Shared state of the service.
pub struct AppState {
    pub cfg: Config,
}

impl AppState {
    pub fn new(cfg: Config) -> Self {
        AppState { cfg }
    }
}
