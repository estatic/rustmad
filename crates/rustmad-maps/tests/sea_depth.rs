use rustmad_maps::sea::depth::{DepthGrid, Depths, MemGrid, Source};
use rustmad_maps::sea::magnetic::{declination, declination_at};

fn grid() -> MemGrid {
    // [west, south, east, north]; row 0 = north.
    MemGrid::new(
        [16.0, 43.0, 17.0, 44.0],
        2,
        2,
        vec![1.0, 2.0, 3.0, f32::NAN],
        Source::Emodnet,
    )
}

#[test]
fn mem_grid_cells() {
    let g = grid();
    assert_eq!(g.bbox(), [16.0, 43.0, 17.0, 44.0]);
    assert_eq!(g.source(), Source::Emodnet);
    assert_eq!(g.depth(43.9, 16.1), Some(1.0));
    assert_eq!(g.depth(43.9, 16.9), Some(2.0));
    assert_eq!(g.depth(43.1, 16.1), Some(3.0));
    assert_eq!(g.depth(43.1, 16.9), None, "NaN = no data");
    assert_eq!(
        g.depth(43.5, 16.5),
        None,
        "centre falls in the south-east cell"
    );
    assert_eq!(g.depth(44.0, 16.0), Some(1.0), "north-west corner");
    assert_eq!(g.depth(43.0, 16.0), Some(3.0), "south-west corner");
    assert_eq!(g.depth(44.0, 17.0), Some(2.0), "north-east corner");
    assert_eq!(g.depth(44.01, 16.5), None, "outside");
    assert_eq!(g.depth(43.5, 15.99), None, "outside");
}

#[test]
fn depths_prefer_the_finer_grid() {
    let gebco = MemGrid::new([15.0, 42.0, 18.0, 45.0], 1, 1, vec![50.0], Source::Gebco);
    let d = Depths(vec![Box::new(gebco), Box::new(grid())]);
    assert_eq!(d.sample(43.9, 16.1), Some((1.0, Source::Emodnet)));
    assert_eq!(
        d.sample(43.1, 16.9),
        Some((50.0, Source::Gebco)),
        "EMODnet has no data"
    );
    assert_eq!(d.sample(42.5, 15.5), Some((50.0, Source::Gebco)));
    assert_eq!(d.sample(10.0, 10.0), None);
    assert_eq!(Source::Emodnet.name(), "EMODnet");
    assert_eq!(Source::Gebco.name(), "GEBCO");
    assert_eq!(
        (Source::Emodnet.cell_m(), Source::Gebco.cell_m()),
        (115.0, 450.0)
    );
}

#[test]
fn wmm2025_official_test_values() {
    // WMM2025_TestValues.txt: year, height km, lat, lon → D (deg).
    for (year, h, lat, lon, d) in [
        (2027.5, 0.0, -13.0, -59.0, -17.49),
        (2025.0, 65.0, 43.0, 93.0, 0.50),
        (2025.0, 18.0, 0.0, 21.0, 1.29),
        (2025.5, 63.0, 26.0, 81.0, 0.51),
    ] {
        let got = declination_at(lat, lon, h, year);
        assert!(
            (got - d).abs() < 0.05,
            "{lat},{lon} h {h} {year}: {got} vs {d}"
        );
    }
    assert_eq!(
        declination(-13.0, -59.0, 2027.5),
        declination_at(-13.0, -59.0, 0.0, 2027.5)
    );
    // Split, Croatia, 2026: about 4.5° E.
    let split = declination(43.5, 16.4, 2026.0);
    assert!((3.5..5.5).contains(&split), "{split}");
}
