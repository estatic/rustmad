//! Sea charts for coastal sailing (maps part 5a).
//! Spec: `docs/superpowers/specs/2026-12-04-maps-sea-coastal-design.md`.

pub mod check;
pub mod depth;
pub mod index;
pub mod magnetic;
pub mod objects;
pub mod store;

pub use index::SeaData;

use serde::{Deserialize, Serialize};

/// What a sea object is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeaKind {
    Light,
    Buoy,
    Beacon,
    Harbour,
    Marina,
    Anchorage,
    Rock,
    Wreck,
    Obstruction,
    Shoal,
    Other,
}

impl SeaKind {
    /// A danger to a boat: the leg check measures its distance.
    pub fn is_hazard(self) -> bool {
        matches!(
            self,
            Self::Rock | Self::Wreck | Self::Obstruction | Self::Shoal
        )
    }
}

/// One sea object from OSM (a node, or one node of a way).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeaObject {
    pub kind: SeaKind,
    pub lat: f64,
    pub lon: f64,
    pub name: Option<String>,
    /// Light character, e.g. "Fl(2) W 10s 15m 8M".
    pub light: Option<String>,
    /// The OSM node or way id.
    pub osm: i64,
}

/// One coastline segment, `[lon, lat]` ends.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CoastSeg {
    pub a: [f64; 2],
    pub b: [f64; 2],
}
