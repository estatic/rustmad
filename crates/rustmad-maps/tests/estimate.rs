use rustmad_maps::catalog::{parse_index, Region};
use rustmad_maps::error::MapsError;
use rustmad_maps::estimate::{bbox_km2, check_space, estimate, free_bytes};
use rustmad_maps::selection::Selection;
use std::collections::BTreeMap;

fn regions() -> Vec<Region> {
    parse_index(include_bytes!("fixtures/geofabrik-mini.json")).unwrap()
}

fn ratio() -> BTreeMap<u8, f64> {
    BTreeMap::from([
        (10, 900.0),
        (11, 1600.0),
        (12, 3300.0),
        (13, 8000.0),
        (14, 19000.0),
    ])
}

#[test]
fn bbox_area_of_liechtenstein() {
    let km2 = bbox_km2([9.4711, 47.0477, 9.6362, 47.2713]);
    assert!((300.0..330.0).contains(&km2), "{km2}");
}

#[test]
fn estimate_scales_with_zoom() {
    let r = regions();
    let li: Vec<&Region> = r.iter().filter(|r| r.id == "liechtenstein").collect();
    let (z10, z12, z14) = (
        estimate(&li, 10, &ratio()),
        estimate(&li, 12, &ratio()),
        estimate(&li, 14, &ratio()),
    );
    assert!(z14 > z12 && z12 > z10);
    // Measured in the spike: 5.94 MB at z14 — the estimate is an upper bound near it.
    assert!((5_900_000..7_000_000).contains(&z14), "{z14}");
}

#[test]
fn estimate_sums_regions() {
    let r = regions();
    let li: Vec<&Region> = r.iter().filter(|r| r.id == "liechtenstein").collect();
    let mc: Vec<&Region> = r.iter().filter(|r| r.id == "monaco").collect();
    let both: Vec<&Region> = r.iter().filter(|r| r.id != "europe").collect();
    assert_eq!(
        estimate(&both, 12, &ratio()),
        estimate(&li, 12, &ratio()) + estimate(&mc, 12, &ratio())
    );
}

#[test]
fn no_space_refused_with_numbers() {
    assert!(check_space(100, 110).is_ok());
    match check_space(100, 105) {
        Err(MapsError::NoSpace { need, free }) => assert_eq!((need, free), (100, 105)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn free_bytes_of_temp_dir() {
    assert!(free_bytes(&std::env::temp_dir()).unwrap() > 0);
}

#[test]
fn selection_validates_zoom_and_ids() {
    let r = regions();
    let ok = Selection {
        regions: vec!["monaco".into()],
        max_zoom: 14,
        routing: false,
        sea: false,
    };
    assert!(ok.validate(&r).is_ok());
    for z in [9, 15] {
        let s = Selection {
            regions: vec!["monaco".into()],
            max_zoom: z,
            routing: false,
            sea: false,
        };
        assert!(
            matches!(s.validate(&r), Err(MapsError::Invalid(_))),
            "zoom {z}"
        );
    }
    let unknown = Selection {
        regions: vec!["atlantis".into()],
        max_zoom: 12,
        routing: false,
        sea: false,
    };
    assert!(matches!(unknown.validate(&r), Err(MapsError::Invalid(_))));
}

#[test]
fn selection_saved_and_loaded() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Selection::load(dir.path()).unwrap(), Selection::default());
    let s = Selection {
        regions: vec!["monaco".into()],
        max_zoom: 12,
        routing: false,
        sea: false,
    };
    s.save(dir.path()).unwrap();
    assert_eq!(Selection::load(dir.path()).unwrap(), s);
}
