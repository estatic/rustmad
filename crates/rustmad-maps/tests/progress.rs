use rustmad_maps::progress::progress;
use std::time::Duration;

#[test]
fn eta_from_rate() {
    let p = progress(Duration::from_secs(10), 0, 2, 50, 100);
    assert_eq!(p.eta_secs, Some(10));
    assert_eq!(p.percent, 50.0);
    assert_eq!((p.regions_done, p.regions_total), (0, 2));
}

#[test]
fn eta_none_at_start() {
    let p = progress(Duration::from_secs(3), 0, 1, 0, 100);
    assert_eq!(p.eta_secs, None);
    assert_eq!(p.percent, 0.0);
}

#[test]
fn percent_capped_100() {
    let p = progress(Duration::from_secs(1), 1, 1, 150, 100);
    assert_eq!(p.percent, 100.0);
    assert_eq!(p.eta_secs, Some(0));
}

#[test]
fn zero_total_is_zero_percent() {
    let p = progress(Duration::from_secs(1), 0, 0, 0, 0);
    assert_eq!(p.percent, 0.0);
}
