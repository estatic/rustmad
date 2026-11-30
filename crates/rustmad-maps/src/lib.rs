//! rustmad maps component: region catalog, VersaTiles extracts, PMTiles serving.
//! Spec: `docs/superpowers/specs/2026-11-30-maps-design.md`.

pub mod catalog;
pub mod config;
pub mod error;
pub mod estimate;
pub mod http;
pub mod job;
pub mod manifest;
pub mod progress;
pub mod selection;
pub mod tiles;

use config::Config;

/// Shared state of the service.
pub struct AppState {
    pub cfg: Config,
    pub tiles: tiles::TileStore,
}

impl AppState {
    pub fn new(cfg: Config) -> Self {
        AppState {
            cfg,
            tiles: tiles::TileStore::default(),
        }
    }
}
