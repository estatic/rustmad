//! Blockages: a point with a radius where roads cannot be used (`<dir>/blockages.json`).

use crate::error::MapsError;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MIN_RADIUS_M: u32 = 100;
pub const MAX_RADIUS_M: u32 = 5_000;
pub const MAX_BLOCKAGES: usize = 200;
pub const MAX_LABEL: usize = 80;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Blockage {
    pub id: String,
    pub lat: f64,
    pub lon: f64,
    pub radius_m: u32,
    pub label: String,
}

pub fn validate(list: &[Blockage]) -> Result<(), MapsError> {
    if list.len() > MAX_BLOCKAGES {
        return Err(MapsError::Invalid(format!(
            "at most {MAX_BLOCKAGES} blockages"
        )));
    }
    for b in list {
        if !(MIN_RADIUS_M..=MAX_RADIUS_M).contains(&b.radius_m) {
            return Err(MapsError::Invalid(format!(
                "radius must be {MIN_RADIUS_M}…{MAX_RADIUS_M} m"
            )));
        }
        if b.label.chars().count() > MAX_LABEL || b.label.chars().any(char::is_control) {
            return Err(MapsError::Invalid(format!(
                "label: at most {MAX_LABEL} characters"
            )));
        }
        if !(-90.0..=90.0).contains(&b.lat) || !(-180.0..=180.0).contains(&b.lon) {
            return Err(MapsError::Invalid("bad coordinates".into()));
        }
    }
    Ok(())
}

/// Stored list; missing or broken file → empty.
pub fn load(dir: &Path) -> Vec<Blockage> {
    std::fs::read(dir.join("blockages.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, list: &[Blockage]) -> Result<(), MapsError> {
    validate(list)?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join("blockages.json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(list).map_err(|e| MapsError::Io(e.to_string()))?,
    )?;
    std::fs::rename(&tmp, dir.join("blockages.json"))?;
    Ok(())
}

/// A new id from the clock (unique enough for a hand-made list).
pub fn new_id() -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("b{n:x}")
}
