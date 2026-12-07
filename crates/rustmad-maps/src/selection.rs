//! The user's choice: regions and max zoom (`<dir>/selection.json`).

use crate::catalog::Region;
use crate::error::MapsError;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MIN_ZOOM: u8 = 10;
pub const MAX_ZOOM: u8 = 14;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Selection {
    /// Picked ids; a parent stands for all its leaves (`catalog::expand`).
    pub regions: Vec<String>,
    pub max_zoom: u8,
    /// Also download the PBF and build the road graph.
    #[serde(default)]
    pub routing: bool,
    /// Also download the PBF and extract sea objects and the coastline.
    #[serde(default)]
    pub sea: bool,
}

impl Default for Selection {
    fn default() -> Self {
        Selection {
            regions: Vec::new(),
            max_zoom: MAX_ZOOM,
            routing: false,
            sea: false,
        }
    }
}

impl Selection {
    pub fn validate(&self, catalog: &[Region]) -> Result<(), MapsError> {
        if !(MIN_ZOOM..=MAX_ZOOM).contains(&self.max_zoom) {
            return Err(MapsError::Invalid(format!(
                "max_zoom must be {MIN_ZOOM}…{MAX_ZOOM}"
            )));
        }
        if let Some(id) = self
            .regions
            .iter()
            .find(|id| !catalog.iter().any(|r| &r.id == *id))
        {
            return Err(MapsError::Invalid(format!("unknown region: {id}")));
        }
        Ok(())
    }

    pub fn load(dir: &Path) -> Result<Selection, MapsError> {
        match std::fs::read(dir.join("selection.json")) {
            Ok(raw) => serde_json::from_slice(&raw)
                .map_err(|e| MapsError::Invalid(format!("selection.json: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Selection::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), MapsError> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("selection.json.tmp");
        let body = serde_json::to_vec_pretty(self).map_err(|e| MapsError::Io(e.to_string()))?;
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, dir.join("selection.json"))?;
        Ok(())
    }
}
