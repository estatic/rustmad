use rustmad_maps::sea::store::{load, save};
use rustmad_maps::sea::{CoastSeg, SeaKind, SeaObject};
use rustmad_maps::selection::Selection;

fn obj(kind: SeaKind, lat: f64, lon: f64, name: &str) -> SeaObject {
    SeaObject {
        kind,
        lat,
        lon,
        name: Some(name.into()),
        light: None,
        osm: 7,
    }
}

fn sample() -> (Vec<SeaObject>, Vec<CoastSeg>) {
    let objects = vec![
        obj(SeaKind::Marina, 43.18, 16.68, "Marina Vrboska"),
        obj(SeaKind::Rock, 43.5, 16.4, "Hrid"),
    ];
    // A coastline along lat 43.0 from lon 16.0 to 16.1, then north.
    let coast = vec![
        CoastSeg {
            a: [16.0, 43.0],
            b: [16.1, 43.0],
        },
        CoastSeg {
            a: [16.1, 43.0],
            b: [16.1, 43.1],
        },
    ];
    (objects, coast)
}

#[test]
fn round_trip() {
    let d = tempfile::tempdir().unwrap();
    let (o, c) = sample();
    save(d.path(), &o, &c).unwrap();
    assert!(d.path().join("sea/objects.json").exists());
    assert!(!d.path().join("sea.new").exists());
    let s = load(d.path()).unwrap();
    assert_eq!(s.objects, o);
    // f32 storage: equal within 1e-5 degrees.
    assert_eq!(s.coast().len(), 2);
    for (a, b) in s.coast().iter().zip(&c) {
        for i in 0..2 {
            assert!((a.a[i] - b.a[i]).abs() < 1e-5 && (a.b[i] - b.b[i]).abs() < 1e-5);
        }
    }
    // Saving again replaces the data.
    save(d.path(), &o[..1], &c[..1]).unwrap();
    let s = load(d.path()).unwrap();
    assert_eq!((s.objects.len(), s.coast().len()), (1, 1));
}

#[test]
fn crossing_and_parallel() {
    let d = tempfile::tempdir().unwrap();
    let (o, c) = sample();
    save(d.path(), &o, &c).unwrap();
    let s = load(d.path()).unwrap();
    // A leg from south to north over the first segment at lon 16.05.
    let x = s.crossing([16.05, 42.95], [16.05, 43.05]).expect("crosses");
    assert!(
        (x[0] - 16.05).abs() < 1e-6 && (x[1] - 43.0).abs() < 1e-5,
        "{x:?}"
    );
    // The first crossing from the leg start: west to east over lon 16.1 only.
    let x = s.crossing([16.05, 43.05], [16.2, 43.05]).expect("crosses");
    assert!((x[0] - 16.1).abs() < 1e-5, "{x:?}");
    // Parallel to the first segment, south of it.
    assert_eq!(s.crossing([16.0, 42.99], [16.1, 42.99]), None);
}

#[test]
fn near_and_find() {
    let d = tempfile::tempdir().unwrap();
    let (o, c) = sample();
    save(d.path(), &o, &c).unwrap();
    let s = load(d.path()).unwrap();
    let n = s.near(43.181, 16.681, 500.0);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].name.as_deref(), Some("Marina Vrboska"));
    assert!(s.near(43.25, 16.68, 500.0).is_empty());
    let f = s.find("vrboska", None, 5);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].kind, SeaKind::Marina);
    assert!(s.find("vrboska", Some(SeaKind::Rock), 5).is_empty());
    assert_eq!(s.find("HRID", Some(SeaKind::Rock), 5).len(), 1);
}

#[test]
fn old_selection_without_sea() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join("selection.json"),
        r#"{"regions":["monaco"],"max_zoom":12,"routing":true}"#,
    )
    .unwrap();
    let s = Selection::load(d.path()).unwrap();
    assert!(!s.sea);
    assert!(s.routing);
}

#[test]
fn service_loads_stored_sea_data() {
    let d = tempfile::tempdir().unwrap();
    let (o, c) = sample();
    save(d.path(), &o, &c).unwrap();
    let toml = d.path().join("maps.toml");
    std::fs::write(
        &toml,
        format!(
            "token = \"test-token-test-token-test-token-0\"\ndir = \"{}\"\nversatiles = \"/bin/true\"\n",
            d.path().display()
        ),
    )
    .unwrap();
    let cfg = rustmad_maps::config::Config::load(&toml).unwrap();
    let st = rustmad_maps::AppState::new(cfg);
    assert_eq!(st.sea().expect("loaded").objects.len(), 2);
}
