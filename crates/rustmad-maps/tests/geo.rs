//! Reference values from PROJ (pyproj 3, WGS84 → EPSG:326xx/327xx) and the `mgrs` library.

use rustmad_maps::geo::{bearing, from_utm, mgrs, to_utm};

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn utm_matches_proj() {
    for (lat, lon, zone, north, e, n) in [
        (45.8144, 15.9780, 33, true, 575_981.5, 5_073_891.4),
        (43.5081, 16.4402, 33, true, 616_417.1, 4_818_248.4),
        (-33.8688, 151.2093, 56, false, 334_368.6, 6_250_948.3),
        (0.0, 3.0, 31, true, 500_000.0, 0.0),
    ] {
        let u = to_utm(lat, lon);
        assert_eq!((u.zone, u.north), (zone, north), "{lat},{lon}");
        assert!(
            close(u.easting, e, 1.0),
            "{lat},{lon}: E {} vs {e}",
            u.easting
        );
        assert!(
            close(u.northing, n, 1.0),
            "{lat},{lon}: N {} vs {n}",
            u.northing
        );
    }
}

#[test]
fn utm_round_trip_under_a_metre() {
    for (lat, lon) in [
        (45.8144, 15.978),
        (43.5081, 16.4402),
        (-33.8688, 151.2093),
        (60.17, 24.94),
        (0.5, -78.5),
    ] {
        let (la, lo) = from_utm(&to_utm(lat, lon));
        let d = rustmad_maps::graph::haversine(lat, lon, la, lo);
        assert!(d < 1.0, "{lat},{lon}: {d} m");
    }
}

#[test]
fn mgrs_matches_reference() {
    assert_eq!(mgrs(45.8144, 15.9780, 5), "33T WL 75981 73891");
    assert_eq!(mgrs(43.5081, 16.4402, 5), "33T XJ 16417 18248");
    assert_eq!(mgrs(-33.8688, 151.2093, 5), "56H LH 34368 50948");
    assert_eq!(mgrs(0.0, 3.0, 5), "31N EA 00000 00000");
    assert_eq!(mgrs(45.8144, 15.9780, 1), "33T WL 7 7");
}

#[test]
fn bearings() {
    assert!(close(bearing(45.0, 15.0, 45.0, 15.1), 90.0, 0.1));
    assert!(close(bearing(45.0, 15.0, 46.0, 15.0), 0.0, 0.1));
    assert!(close(bearing(45.0, 15.0, 44.0, 15.0), 180.0, 0.1));
    assert!(close(bearing(45.0, 15.0, 45.0, 14.9), 270.0, 0.1));
}
