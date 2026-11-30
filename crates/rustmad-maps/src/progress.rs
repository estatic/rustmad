//! Progress of a long task: done/total, percent, ETA.

use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub regions_done: usize,
    pub regions_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// 0…100.
    pub percent: f32,
    /// Seconds left at the current rate; none before the first byte.
    pub eta_secs: Option<u64>,
}

/// ETA = elapsed × (total − done) / done.
pub fn progress(
    elapsed: Duration,
    regions_done: usize,
    regions_total: usize,
    bytes_done: u64,
    bytes_total: u64,
) -> Progress {
    let percent = if bytes_total == 0 {
        0.0
    } else {
        ((bytes_done as f64 / bytes_total as f64) * 100.0).min(100.0) as f32
    };
    let eta_secs = (bytes_done > 0).then(|| {
        let left = bytes_total.saturating_sub(bytes_done) as f64;
        (elapsed.as_secs_f64() * left / bytes_done as f64).round() as u64
    });
    Progress {
        regions_done,
        regions_total,
        bytes_done,
        bytes_total,
        percent,
        eta_secs,
    }
}
