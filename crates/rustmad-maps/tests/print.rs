use rustmad_maps::geo::{to_utm_zone, zone_of};
use rustmad_maps::graph::haversine;
use rustmad_maps::print::{grid, pages, PAPER_H_M, PAPER_W_M};

fn line(from: [f64; 2], to: [f64; 2], n: usize) -> Vec<[f64; 2]> {
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ]
        })
        .collect()
}

#[test]
fn every_point_on_a_page_and_pages_have_paper_size() {
    // Zagreb → Split as a straight line, ~300 km.
    let geom = line([15.98, 45.81], [16.44, 43.51], 600);
    let scale = 200_000.0;
    let ps = pages(&geom, scale);
    assert!(ps.len() >= 5 && ps.len() <= 12, "{} pages", ps.len());
    for p in &geom {
        assert!(
            ps.iter().any(|pg| p[0] >= pg.bbox[0]
                && p[0] <= pg.bbox[2]
                && p[1] >= pg.bbox[1]
                && p[1] <= pg.bbox[3]),
            "{p:?} on no page"
        );
    }
    let pg = &ps[0];
    let w = haversine(pg.bbox[1], pg.bbox[0], pg.bbox[1], pg.bbox[2]);
    let h = haversine(pg.bbox[1], pg.bbox[0], pg.bbox[3], pg.bbox[0]);
    assert!((w / (PAPER_W_M * scale) - 1.0).abs() < 0.02, "width {w}");
    assert!((h / (PAPER_H_M * scale) - 1.0).abs() < 0.02, "height {h}");
    assert_eq!(
        ps.iter().map(|p| p.number).collect::<Vec<_>>(),
        (1..=ps.len()).collect::<Vec<_>>()
    );
    assert!(pg.mgrs_sw.starts_with("33T "), "{}", pg.mgrs_sw);
}

#[test]
fn grid_lines_are_straight_in_utm() {
    let bbox = [15.8, 45.7, 16.2, 45.95];
    let g = grid(bbox, 10_000.0).unwrap();
    let feats = g["features"].as_array().unwrap();
    assert!(feats.len() >= 4 && feats.len() <= 20, "{}", feats.len());
    let zone = zone_of(16.0);
    for f in feats {
        let axis = f["properties"]["axis"].as_str().unwrap();
        let pts = f["geometry"]["coordinates"].as_array().unwrap();
        let vals: Vec<f64> = pts
            .iter()
            .map(|p| {
                let u = to_utm_zone(p[1].as_f64().unwrap(), p[0].as_f64().unwrap(), zone);
                if axis == "e" {
                    u.easting
                } else {
                    u.northing
                }
            })
            .collect();
        let first = vals[0];
        assert!(
            vals.iter().all(|v| (v - first).abs() < 1.0),
            "{axis}: {vals:?}"
        );
        assert!(
            (first / 10_000.0 - (first / 10_000.0).round()).abs() < 1e-4,
            "on the step: {first}"
        );
        assert!(!f["properties"]["label"].as_str().unwrap().is_empty());
    }
}

#[test]
fn too_dense_grid_refused() {
    assert!(grid([10.0, 40.0, 20.0, 50.0], 1_000.0).is_err());
    assert!(
        grid([16.0, 45.0, 15.0, 46.0], 10_000.0).is_err(),
        "west > east"
    );
}

#[test]
fn hostile_bbox_refused_without_allocating() {
    let t = std::time::Instant::now();
    assert!(grid([-1e300, 40.0, 1e300, 50.0], 100.0).is_err());
    assert!(grid([f64::NAN, 40.0, 16.0, 41.0], 1000.0).is_err());
    assert!(grid([15.0, 40.0, 16.0, 41.0], f64::NAN).is_err());
    assert!(grid([15.0, 40.0, 16.0, 41.0], f64::INFINITY).is_err());
    assert!(grid([-200.0, 40.0, -190.0, 41.0], 10_000.0).is_err());
    assert!(
        grid([0.0, 0.0, 30.0, 5.0], 100_000.0).is_err(),
        "wider than 12 degrees"
    );
    assert!(t.elapsed() < std::time::Duration::from_millis(100));
}
