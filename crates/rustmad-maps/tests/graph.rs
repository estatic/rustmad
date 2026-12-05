use rustmad_maps::graph::{build, Elem, RoadGraph, FLAG_BORDER, FLAG_FERRY, FLAG_TOLL};

fn way(id: i64, refs: &[i64], tags: &[(&str, &str)]) -> Elem {
    Elem::Way {
        id,
        refs: refs.to_vec(),
        tags: tags
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

fn node(id: i64, lat: f64, lon: f64) -> Elem {
    Elem::Node {
        id,
        lat,
        lon,
        tags: vec![],
    }
}

/// Nodes 1..=9 on a small grid around (45.0, 15.0).
fn nodes() -> Vec<Elem> {
    (1..=9)
        .map(|i| {
            node(
                i,
                45.0 + (i as f64) * 0.001,
                15.0 + ((i % 3) as f64) * 0.001,
            )
        })
        .collect()
}

fn graph(ways: Vec<Elem>, nodes: Vec<Elem>) -> RoadGraph {
    build(
        |f| ways.iter().cloned().for_each(&mut *f),
        |f| nodes.iter().cloned().for_each(&mut *f),
        &|_| {},
    )
}

fn arcs(g: &RoadGraph) -> usize {
    g.head.len()
}

#[test]
fn chain_compressed_to_junctions() {
    // Way 1: 1-2-3-4-5; way 2: 6-3-7 crosses it at node 3.
    let g = graph(
        vec![
            way(1, &[1, 2, 3, 4, 5], &[("highway", "residential")]),
            way(2, &[6, 3, 7], &[("highway", "residential")]),
        ],
        nodes(),
    );
    // Graph nodes: 1, 3, 5, 6, 7 (ends and the junction); 2 and 4 are geometry only.
    assert_eq!(g.node_lat.len(), 5);
    // 4 segments, both directions.
    assert_eq!(arcs(&g), 8);
    // The arc 1→3 keeps the geometry of 1, 2, 3.
    let max_geom = (0..arcs(&g))
        .map(|a| g.arc_geom_first[a + 1] - g.arc_geom_first[a])
        .max()
        .unwrap();
    assert_eq!(max_geom, 3);
    assert!(
        g.arc_len_m.iter().all(|&l| l > 100 && l < 600),
        "{:?}",
        g.arc_len_m
    );
}

#[test]
fn oneway_and_reverse() {
    let fwd = graph(
        vec![way(
            1,
            &[1, 2],
            &[("highway", "primary"), ("oneway", "yes")],
        )],
        nodes(),
    );
    assert_eq!(arcs(&fwd), 1);
    let rev = graph(
        vec![way(1, &[1, 2], &[("highway", "primary"), ("oneway", "-1")])],
        nodes(),
    );
    assert_eq!(arcs(&rev), 1);
    // The reverse arc goes from node of id 2 to node of id 1: its tail is the later-listed node.
    assert_ne!(fwd.head, rev.head);
    let round = graph(
        vec![way(
            1,
            &[1, 2],
            &[("highway", "tertiary"), ("junction", "roundabout")],
        )],
        nodes(),
    );
    assert_eq!(arcs(&round), 1);
    let motorway = graph(vec![way(1, &[1, 2], &[("highway", "motorway")])], nodes());
    assert_eq!(arcs(&motorway), 1, "motorway is one-way by default");
}

#[test]
fn access_private_dropped() {
    let g = graph(
        vec![
            way(1, &[1, 2], &[("highway", "service"), ("access", "private")]),
            way(
                2,
                &[2, 3],
                &[("highway", "residential"), ("motor_vehicle", "no")],
            ),
            way(3, &[3, 4], &[("highway", "footway")]),
        ],
        nodes(),
    );
    assert_eq!(arcs(&g), 0);
}

#[test]
fn ferry_kept_with_flag() {
    let g = graph(vec![way(1, &[1, 9], &[("route", "ferry")])], nodes());
    assert_eq!(arcs(&g), 2);
    assert!(g.arc_flags.iter().all(|f| f & FLAG_FERRY != 0));
}

#[test]
fn two_regions_share_border_node() {
    // The same border node 3 comes from both extracts.
    let mut n = nodes();
    n.push(node(3, 45.003, 15.0));
    let g = graph(
        vec![
            way(1, &[1, 3], &[("highway", "primary")]),
            way(2, &[3, 5], &[("highway", "primary")]),
            way(2, &[3, 5], &[("highway", "primary")]),
        ],
        n,
    );
    assert_eq!(
        g.node_lat.len(),
        3,
        "border node merged, repeated way ignored"
    );
    assert_eq!(arcs(&g), 4);
}

#[test]
fn missing_coordinates_cut_the_way() {
    // Node 2 is outside the extract: segments touching it are dropped.
    let n: Vec<Elem> = nodes()
        .into_iter()
        .filter(|e| !matches!(e, Elem::Node { id: 2, .. }))
        .collect();
    let g = graph(
        vec![way(1, &[1, 2, 3, 4], &[("highway", "residential")])],
        n,
    );
    assert_eq!(arcs(&g), 2, "only 3-4 stays");
}

mod storage {
    use super::*;
    use rustmad_maps::graph::{load, save};

    fn sample() -> RoadGraph {
        graph(
            vec![
                way(
                    1,
                    &[1, 2, 3, 4, 5],
                    &[("highway", "residential"), ("bridge", "yes")],
                ),
                way(2, &[6, 3, 7], &[("highway", "primary"), ("oneway", "yes")]),
            ],
            nodes(),
        )
    }

    #[test]
    fn save_load_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let g = sample();
        save(&g, &[4, 3, 2, 1, 0], d.path()).unwrap();
        let (back, order) = load(d.path()).unwrap();
        assert_eq!(back, g);
        assert_eq!(order, [4, 3, 2, 1, 0]);
        // A second save replaces the first one completely.
        save(&g, &[0, 1, 2, 3, 4], d.path()).unwrap();
        assert_eq!(load(d.path()).unwrap().1, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn old_or_broken_format_is_not_ready() {
        let d = tempfile::tempdir().unwrap();
        assert!(load(d.path()).is_err(), "no graph yet");
        save(&sample(), &[0, 1, 2, 3, 4], d.path()).unwrap();
        let meta = d.path().join("graph/graph.json");
        let s = std::fs::read_to_string(&meta)
            .unwrap()
            .replace("\"version\":2", "\"version\":0");
        std::fs::write(&meta, s).unwrap();
        assert!(load(d.path()).is_err(), "old format");
        save(&sample(), &[0, 1, 2, 3, 4], d.path()).unwrap();
        std::fs::write(d.path().join("graph/head.bin"), b"xyz").unwrap();
        assert!(load(d.path()).is_err(), "truncated array");
    }
}

/// Manual check on a real extract: `RUSTMAD_PBF=<file> cargo test --release -p rustmad-maps --test graph real_pbf -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_pbf() {
    let p = std::path::PathBuf::from(std::env::var("RUSTMAD_PBF").expect("RUSTMAD_PBF"));
    let t = std::time::Instant::now();
    let g = rustmad_maps::pbf::read_pbf(&[p], &|_| {}).unwrap();
    println!(
        "nodes {} arcs {} geometry {} in {:.1}s",
        g.node_count(),
        g.head.len(),
        g.geom_lat.len(),
        t.elapsed().as_secs_f32()
    );
    assert!(g.node_count() > 0);
}

mod v2 {
    use super::*;

    fn tagged(id: i64, lat: f64, lon: f64, tags: &[(&str, &str)]) -> Elem {
        Elem::Node {
            id,
            lat,
            lon,
            tags: tags
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn names_kept_per_arc() {
        let g = graph(
            vec![
                way(
                    1,
                    &[1, 2],
                    &[("highway", "primary"), ("name", "Ilica"), ("ref", "D1")],
                ),
                way(2, &[2, 3], &[("highway", "primary"), ("ref", "D8")]),
                way(3, &[3, 4], &[("highway", "residential")]),
            ],
            nodes(),
        );
        let mut got: Vec<&str> = g
            .arc_name
            .iter()
            .map(|&i| g.names[i as usize].as_str())
            .collect();
        got.sort();
        got.dedup();
        assert_eq!(got, ["", "D1", "D8"], "primary roads go by their ref");
    }

    #[test]
    fn border_and_toll_flag_their_arc() {
        let mut n = nodes();
        n.retain(|e| !matches!(e, Elem::Node { id: 2 | 4, .. }));
        n.push(tagged(2, 45.002, 15.002, &[("barrier", "border_control")]));
        n.push(tagged(4, 45.004, 15.001, &[("barrier", "toll_booth")]));
        let g = graph(
            vec![
                way(1, &[1, 2, 3], &[("highway", "trunk")]),
                way(2, &[3, 4, 5], &[("highway", "trunk")]),
            ],
            n,
        );
        assert_eq!(
            g.arc_flags.iter().filter(|f| *f & FLAG_BORDER != 0).count(),
            2
        );
        assert_eq!(
            g.arc_flags.iter().filter(|f| *f & FLAG_TOLL != 0).count(),
            2
        );
    }

    #[test]
    fn places_with_population_kept() {
        let mut n = nodes();
        n.push(tagged(
            50,
            45.8,
            15.98,
            &[
                ("place", "city"),
                ("name", "Zagreb"),
                ("population", "767 131"),
            ],
        ));
        n.push(tagged(
            51,
            45.1,
            15.1,
            &[("place", "village"), ("name", "Nowhere")],
        ));
        n.push(tagged(
            52,
            45.2,
            15.2,
            &[("shop", "bakery"), ("population", "5")],
        ));
        let g = graph(vec![way(1, &[1, 2], &[("highway", "residential")])], n);
        // The village without a population is kept for search (population 0).
        assert_eq!(g.places.len(), 2);
        let p = g.places.iter().find(|p| p.name == "Zagreb").unwrap();
        assert_eq!(
            (p.name.as_str(), p.population, p.kind.as_str()),
            ("Zagreb", 767_131, "city")
        );
    }

    #[test]
    fn format_1_is_not_ready() {
        let d = tempfile::tempdir().unwrap();
        let g = graph(
            vec![way(1, &[1, 2], &[("highway", "residential")])],
            nodes(),
        );
        rustmad_maps::graph::save(&g, &[0, 1], d.path()).unwrap();
        let meta = d.path().join("graph/graph.json");
        let s = std::fs::read_to_string(&meta)
            .unwrap()
            .replace("\"version\":2", "\"version\":1");
        std::fs::write(&meta, s).unwrap();
        let e = rustmad_maps::graph::load(d.path()).unwrap_err();
        assert!(e.to_string().contains("rebuild"), "{e}");
    }
}

#[test]
fn major_roads_named_by_ref() {
    let g = graph(
        vec![
            way(
                1,
                &[1, 2],
                &[
                    ("highway", "motorway"),
                    ("oneway", "no"),
                    ("name", "Drežnik"),
                    ("bridge", "yes"),
                    ("ref", "A1"),
                ],
            ),
            way(
                2,
                &[2, 3],
                &[("highway", "residential"), ("name", "Ilica"), ("ref", "x")],
            ),
        ],
        nodes(),
    );
    let mut got: Vec<&str> = g
        .arc_name
        .iter()
        .map(|&i| g.names[i as usize].as_str())
        .collect();
    got.sort();
    got.dedup();
    assert_eq!(got, ["A1", "Ilica"]);
}
