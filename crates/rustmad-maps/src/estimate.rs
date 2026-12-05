//! Size estimate before a download and the disk-space check.
//!
//! Model from the VersaTiles spike: `600 KB + bbox_km2 × ratio[max_zoom]` per region.
//! It is an upper bound (sea and sparse land are smaller).

use crate::catalog::Region;
use crate::error::MapsError;
use std::collections::BTreeMap;
use std::path::Path;

/// Fixed part of one extract (low zoom levels).
const BASE_BYTES: f64 = 600_000.0;

/// Area of a bounding box (w, s, e, n) in km², on a sphere, at the mid latitude.
pub fn bbox_km2(b: [f64; 4]) -> f64 {
    const KM_PER_DEG: f64 = 111.32;
    let mid = ((b[1] + b[3]) / 2.0).to_radians();
    let w = (b[2] - b[0]).abs() * KM_PER_DEG * mid.cos();
    let h = (b[3] - b[1]).abs() * KM_PER_DEG;
    w * h
}

/// Estimated bytes for these regions at `max_zoom`.
pub fn estimate(regions: &[&Region], max_zoom: u8, ratio: &BTreeMap<u8, f64>) -> u64 {
    let r = ratio
        .get(&max_zoom)
        .or_else(|| ratio.range(..=max_zoom).next_back().map(|(_, v)| v))
        .copied()
        .unwrap_or(0.0);
    regions
        .iter()
        .map(|g| (BASE_BYTES + bbox_km2(g.bbox) * r).ceil() as u64)
        .sum()
}

/// Refuse when free space is less than `need` plus 10 %.
pub fn check_space(need: u64, free: u64) -> Result<(), MapsError> {
    if (free as u128) < (need as u128) * 11 / 10 {
        return Err(MapsError::NoSpace { need, free });
    }
    Ok(())
}

/// Free bytes for an unprivileged user on the file system of `dir`.
pub fn free_bytes(dir: &Path) -> Result<u64, MapsError> {
    fs4::available_space(dir).map_err(|e| MapsError::Io(format!("{}: {e}", dir.display())))
}
