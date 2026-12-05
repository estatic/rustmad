use rustmad_maps::graph::Elem;
use rustmad_maps::sea::objects::{extract, light_text};
use rustmad_maps::sea::{SeaKind, SeaObject};

fn tags(t: &[(&str, &str)]) -> Vec<(String, String)> {
    t.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn node(id: i64, lat: f64, lon: f64, t: &[(&str, &str)]) -> Elem {
    Elem::Node {
        id,
        lat,
        lon,
        tags: tags(t),
    }
}

fn way(id: i64, refs: &[i64], t: &[(&str, &str)]) -> Elem {
    Elem::Way {
        id,
        refs: refs.to_vec(),
        tags: tags(t),
    }
}

#[test]
fn light_text_full() {
    let t = tags(&[
        ("seamark:type", "light_minor"),
        ("seamark:light:character", "Fl"),
        ("seamark:light:colour", "white"),
        ("seamark:light:group", "2"),
        ("seamark:light:period", "10"),
        ("seamark:light:height", "15"),
        ("seamark:light:range", "8"),
    ]);
    assert_eq!(light_text(&t).as_deref(), Some("Fl(2) W 10s 15m 8M"));
}

#[test]
fn light_text_colour_and_period_only() {
    let t = tags(&[
        ("seamark:light:colour", "red"),
        ("seamark:light:period", "4"),
    ]);
    assert_eq!(light_text(&t).as_deref(), Some("R 4s"));
}

#[test]
fn light_text_nothing() {
    assert_eq!(light_text(&tags(&[("seamark:type", "rock")])), None);
}

#[test]
fn light_text_sector_keys() {
    let t = tags(&[
        ("seamark:light:1:character", "Iso"),
        ("seamark:light:1:colour", "green"),
        ("seamark:light:1:period", "2"),
        ("seamark:light:1:range", "5"),
    ]);
    assert_eq!(light_text(&t).as_deref(), Some("Iso G 2s 5M"));
}

/// Real Split harbour light (OSM node 1377046604): a plain `reference` key next to the
/// sector keys must not hide them.
#[test]
fn light_text_sector_keys_with_reference() {
    let t = tags(&[
        ("seamark:light:1:character", "Fl"),
        ("seamark:light:1:colour", "red"),
        ("seamark:light:1:height", "6"),
        ("seamark:light:1:period", "2"),
        ("seamark:light:1:range", "3"),
        ("seamark:light:reference", "E 3351"),
        ("seamark:type", "light_minor"),
    ]);
    assert_eq!(light_text(&t).as_deref(), Some("Fl R 2s 6m 3M"));
}

fn fixture() -> (Vec<Elem>, Vec<Elem>) {
    let ways = vec![
        way(100, &[10, 11, 12], &[("natural", "reef")]),
        way(101, &[20, 21, 22], &[("natural", "coastline")]),
        way(
            102,
            &[30, 31, 32, 30],
            &[("leisure", "marina"), ("name", "ACI Split")],
        ),
        way(103, &[40, 41], &[("highway", "residential")]),
    ];
    let nodes = vec![
        node(
            1,
            43.5,
            16.4,
            &[
                ("seamark:type", "light_minor"),
                ("seamark:name", "Rt Čiovo"),
                ("seamark:light:character", "Fl"),
                ("seamark:light:colour", "red"),
                ("seamark:light:period", "3"),
            ],
        ),
        node(2, 43.51, 16.41, &[("seamark:type", "rock")]),
        node(10, 43.0, 16.0, &[]),
        node(11, 43.0, 16.001, &[]),
        node(12, 43.0, 16.002, &[]),
        node(20, 44.0, 15.0, &[]),
        node(21, 44.0, 15.01, &[]),
        node(22, 44.01, 15.01, &[]),
        node(30, 43.502, 16.43, &[]),
        node(31, 43.503, 16.431, &[]),
        node(32, 43.504, 16.43, &[]),
        node(40, 45.0, 14.0, &[]),
        node(41, 45.0, 14.1, &[]),
    ];
    (ways, nodes)
}

fn run() -> (Vec<SeaObject>, Vec<rustmad_maps::sea::CoastSeg>) {
    let (ways, nodes) = fixture();
    extract(
        |f| ways.iter().cloned().for_each(&mut *f),
        |f| nodes.iter().cloned().for_each(&mut *f),
    )
}

#[test]
fn extract_objects_and_coast() {
    let (objs, coast) = run();
    let of = |k: SeaKind| objs.iter().filter(|o| o.kind == k).collect::<Vec<_>>();

    let light = of(SeaKind::Light);
    assert_eq!(light.len(), 1);
    assert_eq!(light[0].name.as_deref(), Some("Rt Čiovo"));
    assert_eq!(light[0].light.as_deref(), Some("Fl R 3s"));
    assert_eq!(light[0].osm, 1);

    assert_eq!(of(SeaKind::Rock).len(), 1);

    let shoal = of(SeaKind::Shoal);
    // Nodes 81 m apart: every node plus a point every ≤ 10 m (9 per segment).
    assert_eq!(shoal.len(), 19, "a reef way keeps its whole line");
    assert!(shoal.iter().all(|o| o.kind.is_hazard()));
    for n in [16.0, 16.001, 16.002] {
        assert!(
            shoal.iter().any(|o| (o.lon - n).abs() < 1e-12),
            "node at {n}"
        );
    }

    let marina = of(SeaKind::Marina);
    assert_eq!(marina.len(), 1);
    assert_eq!((marina[0].lat, marina[0].lon), (43.502, 16.43));
    assert_eq!(marina[0].name.as_deref(), Some("ACI Split"));
    assert!(!SeaKind::Marina.is_hazard());

    assert_eq!(objs.len(), 22, "the road way gives nothing: {objs:?}");

    assert_eq!(coast.len(), 2);
    assert_eq!(coast[0].a, [15.0, 44.0]);
    assert_eq!(coast[0].b, [15.01, 44.0]);
}

#[test]
fn kind_mapping() {
    use rustmad_maps::sea::objects::kind_of;
    let k = |t: &[(&str, &str)]| kind_of(&tags(t));
    assert_eq!(k(&[("seamark:type", "light_major")]), Some(SeaKind::Light));
    assert_eq!(k(&[("seamark:type", "buoy_lateral")]), Some(SeaKind::Buoy));
    assert_eq!(
        k(&[("seamark:type", "beacon_cardinal")]),
        Some(SeaKind::Beacon)
    );
    assert_eq!(k(&[("seamark:type", "harbour")]), Some(SeaKind::Harbour));
    assert_eq!(
        k(&[("seamark:type", "anchor_berth")]),
        Some(SeaKind::Anchorage)
    );
    assert_eq!(k(&[("seamark:type", "wreck")]), Some(SeaKind::Wreck));
    assert_eq!(
        k(&[("seamark:type", "obstruction")]),
        Some(SeaKind::Obstruction)
    );
    assert_eq!(k(&[("seamark:type", "mooring")]), Some(SeaKind::Other));
    assert_eq!(k(&[("natural", "shoal")]), Some(SeaKind::Shoal));
    assert_eq!(k(&[("highway", "primary")]), None);
}
