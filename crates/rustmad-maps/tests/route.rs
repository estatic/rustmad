use rustmad_maps::graph::{build, Elem};
use rustmad_maps::route::{Level, RouteError, Router, Settings};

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

fn n(id: i64, lat: f64, lon: f64) -> Elem {
    Elem::Node {
        id,
        lat,
        lon,
        tags: vec![],
    }
}

const A: [f64; 2] = [15.00, 45.00];
const B: [f64; 2] = [15.03, 45.00];
const N3: [f64; 2] = [15.015, 45.00];
const A2: [f64; 2] = [15.00, 46.00];
const B2: [f64; 2] = [15.02, 46.00];

fn router() -> Router {
    let nodes = [
        n(1, 45.00, 15.00),
        n(2, 45.00, 15.03),
        n(3, 45.00, 15.015),
        n(4, 45.01, 15.005),
        n(5, 45.01, 15.025),
        n(10, 46.0, 15.00),
        n(11, 46.0, 15.02),
        n(12, 46.0, 15.01),
        n(13, 46.004, 15.01),
        n(20, 47.0, 15.00),
        n(21, 47.0, 15.01),
        n(30, 44.99, 15.015),
        // A one-way trap right next to A: you can enter it but not leave.
        n(40, 45.0003, 15.0003),
        n(41, 45.0006, 15.0006),
    ];
    let ways = [
        // A–B: slow direct street, or a faster motorway loop to the north.
        way(1, &[1, 3, 2], &[("highway", "residential")]),
        way(
            2,
            &[1, 4, 5, 2],
            &[("highway", "motorway"), ("oneway", "no")],
        ),
        // A2–B2: a bridge, or a slightly longer road without one.
        way(3, &[10, 12], &[("highway", "tertiary"), ("bridge", "yes")]),
        way(4, &[12, 11], &[("highway", "tertiary"), ("bridge", "yes")]),
        way(5, &[10, 13, 11], &[("highway", "tertiary")]),
        // An island without connection.
        way(6, &[20, 21], &[("highway", "residential")]),
        // A side street makes node 3 a junction (a via point can snap to it).
        way(7, &[3, 30], &[("highway", "residential")]),
        way(8, &[40, 41], &[("highway", "service"), ("oneway", "yes")]),
    ];
    let g = build(
        |f| ways.iter().cloned().for_each(&mut *f),
        |f| nodes.iter().cloned().for_each(&mut *f),
        &|_| {},
    );
    Router::new(g, None).0
}

fn passes(geom: &[[f64; 2]], p: [f64; 2]) -> bool {
    geom.iter()
        .any(|g| (g[0] - p[0]).abs() < 1e-5 && (g[1] - p[1]).abs() < 1e-5)
}

#[test]
fn shortest_by_time() {
    let r = router().route(&[A, B], &Settings::default()).unwrap();
    assert!(!passes(&r.geometry, N3), "fast motorway expected");
    assert!(
        r.length_m > 3000 && r.time_s < 200,
        "{} m, {} s",
        r.length_m,
        r.time_s
    );
}

#[test]
fn forbid_motorway_takes_other_road() {
    let s = Settings {
        motorway: Level::Forbid,
        ..Settings::default()
    };
    let r = router().route(&[A, B], &s).unwrap();
    assert!(passes(&r.geometry, N3));
    assert!(r.length_m < 3000);
}

#[test]
fn strong_bridge_prefers_detour() {
    let rt = router();
    let plain = rt.route(&[A2, B2], &Settings::default()).unwrap();
    assert_eq!(plain.bridges, 1);
    let s = Settings {
        bridge: Level::Strong,
        ..Settings::default()
    };
    let r = rt.route(&[A2, B2], &s).unwrap();
    assert_eq!(r.bridges, 0, "detour without a bridge");
}

#[test]
fn via_point_order_kept() {
    let r = router().route(&[A, N3, B], &Settings::default()).unwrap();
    assert!(passes(&r.geometry, N3));
}

#[test]
fn far_point_rejected() {
    let e = router()
        .route(&[A, [20.0, 50.0]], &Settings::default())
        .unwrap_err();
    assert_eq!(e, RouteError::NoRoadNear(1));
}

#[test]
fn unreachable_not_connected() {
    // The island is not joined to the main road network (a region between is missing).
    let e = router()
        .route(&[A, [15.0, 47.0]], &Settings::default())
        .unwrap_err();
    assert_eq!(e, RouteError::NotConnected);
    let all = Settings {
        motorway: Level::Forbid,
        ..Settings::default()
    };
    // Residential is still allowed: the A–B route exists.
    assert!(router().route(&[A, B], &all).is_ok());
}

#[test]
fn metric_cached_per_settings() {
    let rt = router();
    rt.route(&[A, B], &Settings::default()).unwrap();
    rt.route(&[B, A], &Settings::default()).unwrap();
    assert_eq!(rt.customizations(), 1);
    rt.route(
        &[A, B],
        &Settings {
            ferry: Level::Forbid,
            ..Settings::default()
        },
    )
    .unwrap();
    assert_eq!(rt.customizations(), 2);
}

#[test]
fn settings_parse_lowercase_and_default() {
    let s: Settings = serde_json::from_str(r#"{"motorway":"forbid","bridge":"little"}"#).unwrap();
    assert_eq!(
        (s.motorway, s.bridge, s.trunk),
        (Level::Forbid, Level::Little, Level::Allow)
    );
}

/// `RUSTMAD_PBF=croatia.osm.pbf cargo test --release -p rustmad-maps --test route real_route -- --ignored --nocapture`
#[test]
#[ignore]
fn real_route() {
    let p = std::path::PathBuf::from(std::env::var("RUSTMAD_PBF").expect("RUSTMAD_PBF"));
    let t = std::time::Instant::now();
    let g = rustmad_maps::pbf::read_pbf(&[p], &|_| {}).unwrap();
    println!(
        "graph {} nodes in {:.1}s",
        g.node_count(),
        t.elapsed().as_secs_f32()
    );
    let t = std::time::Instant::now();
    let (r, _) = Router::new(g, None);
    println!("order + cch in {:.1}s", t.elapsed().as_secs_f32());
    let zagreb = [15.98, 45.81];
    let split = [16.44, 43.51];
    for (name, s) in [
        ("default", Settings::default()),
        (
            "no motorway",
            Settings {
                motorway: Level::Forbid,
                ..Settings::default()
            },
        ),
        (
            "strong bridge+tunnel",
            Settings {
                bridge: Level::Strong,
                tunnel: Level::Strong,
                ..Settings::default()
            },
        ),
        (
            "strong people",
            Settings {
                people: Level::Strong,
                ..Settings::default()
            },
        ),
        (
            "forbid people, no motorway",
            Settings {
                people: Level::Forbid,
                motorway: Level::Forbid,
                ..Settings::default()
            },
        ),
    ] {
        let t = std::time::Instant::now();
        let x = r.route(&[zagreb, split], &s).unwrap();
        println!(
            "{name}: {} km, {} min, bridges {}, tunnels {}, ferries {} ({:.0} ms)",
            x.length_m / 1000,
            x.time_s / 60,
            x.bridges,
            x.tunnels,
            x.ferries,
            t.elapsed().as_secs_f64() * 1e3
        );
    }
    let rss = std::fs::read_to_string("/proc/self/status").unwrap();
    println!("{}", rss.lines().find(|l| l.starts_with("VmHWM")).unwrap());
}

#[test]
fn snap_avoids_one_way_traps() {
    // The trap node 40 is the nearest node to this point, but no route leaves it.
    let near_trap = [15.0003, 45.0003];
    let r = router()
        .route(&[near_trap, B], &Settings::default())
        .unwrap();
    assert!(r.length_m > 2000);
}

#[test]
fn too_many_points_rejected() {
    let pts = vec![A; rustmad_maps::route::MAX_POINTS + 1];
    assert_eq!(
        router().route(&pts, &Settings::default()).unwrap_err(),
        RouteError::TooManyPoints
    );
}

mod blockages {
    use super::*;
    use rustmad_maps::blockages::{validate, Blockage};

    fn b(lat: f64, lon: f64, r: u32, label: &str) -> Blockage {
        Blockage {
            id: "x".into(),
            lat,
            lon,
            radius_m: r,
            label: label.into(),
        }
    }

    #[test]
    fn blocked_road_detours() {
        let rt = router();
        // The motorway loop passes (45.01, 15.005): block it.
        rt.set_blockages(&[b(45.01, 15.005, 300, "landslide")]);
        let r = rt.route(&[A, B], &Settings::default()).unwrap();
        assert!(passes(&r.geometry, N3), "detour on the street");
    }

    #[test]
    fn blockage_on_finish_named() {
        let rt = router();
        rt.set_blockages(&[b(45.0, 15.03, 500, "bridge down")]);
        match rt.route(&[A, B], &Settings::default()) {
            Err(RouteError::Blocked(l)) => assert_eq!(l, "bridge down"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn cache_cleared_on_change() {
        let rt = router();
        rt.route(&[A, B], &Settings::default()).unwrap();
        rt.set_blockages(&[b(45.01, 15.005, 300, "x")]);
        rt.route(&[A, B], &Settings::default()).unwrap();
        assert_eq!(rt.customizations(), 2);
    }

    #[test]
    fn limits_validated() {
        assert!(validate(&[b(45.0, 15.0, 100, "ok")]).is_ok());
        assert!(validate(&[b(45.0, 15.0, 99, "small")]).is_err());
        assert!(validate(&[b(45.0, 15.0, 5001, "big")]).is_err());
        assert!(validate(&[b(45.0, 15.0, 500, &"x".repeat(81))]).is_err());
        assert!(validate(&[b(95.0, 15.0, 500, "lat")]).is_err());
        let many: Vec<Blockage> = (0..201).map(|_| b(45.0, 15.0, 500, "m")).collect();
        assert!(validate(&many).is_err());
    }

    #[test]
    fn saved_and_loaded() {
        let d = tempfile::tempdir().unwrap();
        assert!(rustmad_maps::blockages::load(d.path()).is_empty());
        let list = vec![b(45.0, 15.0, 500, "a")];
        rustmad_maps::blockages::save(d.path(), &list).unwrap();
        assert_eq!(rustmad_maps::blockages::load(d.path()), list);
    }
}

mod report {
    use super::*;

    fn rr() -> Router {
        let nodes = [
            n(1, 45.0, 15.0),
            n(2, 45.0, 15.02),
            n(3, 45.0, 15.04),
            n(4, 45.006, 15.01),
            n(5, 46.0, 15.0),
            n(6, 46.0, 15.01),
        ];
        let ways = [
            way(
                1,
                &[1, 2],
                &[
                    ("highway", "primary"),
                    ("bridge", "yes"),
                    ("name", "Old Bridge"),
                ],
            ),
            way(
                2,
                &[2, 3],
                &[
                    ("highway", "primary"),
                    ("tunnel", "yes"),
                    ("name", "Big Tunnel"),
                ],
            ),
            way(
                3,
                &[1, 4, 2],
                &[("highway", "residential"), ("name", "Detour")],
            ),
            way(4, &[5, 6], &[("highway", "residential")]),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        Router::new(g, None).0
    }

    #[test]
    fn report_lists_chokepoints_in_order_with_fallbacks() {
        let r = rr()
            .report(&[[15.0, 45.0], [15.04, 45.0]], &Settings::default())
            .unwrap();
        let kinds: Vec<(&str, &str)> = r
            .chokepoints
            .iter()
            .map(|c| (c.kind.as_str(), c.name.as_str()))
            .collect();
        assert_eq!(kinds, [("bridge", "Old Bridge"), ("tunnel", "Big Tunnel")]);
        let bridge = &r.chokepoints[0];
        assert!(bridge.fallback_checked);
        let f = bridge.fallback.as_ref().expect("detour exists");
        assert!(f.extra_m > 0 && f.extra_s > 0, "{f:?}");
        let tunnel = &r.chokepoints[1];
        assert!(
            tunnel.fallback_checked && tunnel.fallback.is_none(),
            "no way around the tunnel"
        );
        assert!(bridge.length_m > 1000);
    }

    #[test]
    fn no_chokepoints_empty() {
        let r = rr()
            .report(&[[15.0, 46.0], [15.01, 46.0]], &Settings::default())
            .unwrap();
        assert!(r.chokepoints.is_empty());
    }
}

/// `RUSTMAD_PBF=croatia.osm.pbf cargo test --release -p rustmad-maps --test route real_report -- --ignored --nocapture`
#[test]
#[ignore]
fn real_report() {
    let p = std::path::PathBuf::from(std::env::var("RUSTMAD_PBF").expect("RUSTMAD_PBF"));
    let g = rustmad_maps::pbf::read_pbf(&[p], &|_| {}).unwrap();
    println!("places {}, names {}", g.places.len(), g.names.len());
    let (r, _) = Router::new(g, None);
    let pts = [[15.98, 45.81], [16.44, 43.51]];
    let t = std::time::Instant::now();
    let rep = r.report(&pts, &Settings::default()).unwrap();
    println!(
        "report in {:.1}s: {} km, {} chokepoints",
        t.elapsed().as_secs_f32(),
        rep.route.length_m / 1000,
        rep.chokepoints.len()
    );
    for c in rep
        .chokepoints
        .iter()
        .filter(|c| c.fallback_checked)
        .take(6)
    {
        println!(
            "  {} {:?} {} m -> {:?}",
            c.kind, c.name, c.length_m, c.fallback
        );
    }
    let big = rep
        .chokepoints
        .iter()
        .filter(|c| c.kind == "tunnel" || c.kind == "bridge")
        .max_by_key(|c| c.length_m)
        .unwrap();
    r.set_blockages(&[rustmad_maps::blockages::Blockage {
        id: "t".into(),
        lat: big.lat,
        lon: big.lon,
        radius_m: 300,
        label: format!("{} {}", big.kind, big.name),
    }]);
    let alt = r.route(&pts, &Settings::default()).unwrap();
    println!(
        "blocked {} {:?}: {} km, {} min (was {} km, {} min)",
        big.kind,
        big.name,
        alt.length_m / 1000,
        alt.time_s / 60,
        rep.route.length_m / 1000,
        rep.route.time_s / 60
    );
}

mod people {
    use super::*;
    use rustmad_maps::route::zone_radius_m;

    pub(super) fn town(pop: &str) -> Router {
        let nodes = [
            n(1, 45.0, 15.0),
            n(2, 45.0, 15.03),
            n(3, 45.0, 15.015),
            n(7, 45.03, 15.0),
            n(8, 45.03, 15.03),
            Elem::Node {
                id: 60,
                lat: 45.0,
                lon: 15.015,
                tags: vec![
                    ("place".into(), "town".into()),
                    ("name".into(), "Town".into()),
                    ("population".into(), pop.into()),
                ],
            },
        ];
        let ways = [
            way(1, &[1, 3, 2], &[("highway", "residential")]),
            way(2, &[1, 7, 8, 2], &[("highway", "residential")]),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        Router::new(g, None).0
    }

    #[test]
    fn zone_radius_grows_with_population() {
        assert!((zone_radius_m(1_000) - 1_000.0).abs() < 1.0);
        assert!((zone_radius_m(100_000) - 6_310.0).abs() < 20.0);
        assert_eq!(zone_radius_m(10), 500.0);
        assert_eq!(zone_radius_m(5_000_000), 15_000.0);
    }

    /// A town of 2 000 weighs 0.46: "forbid" takes the 9 km loop instead of 2.4 km
    /// through the centre ("strong" crosses it: places are weighted by size).
    #[test]
    fn forbid_people_takes_the_loop_around_town() {
        let rt = town("2000");
        let s = Settings {
            people: Level::Forbid,
            ..Settings::default()
        };
        let r = rt.route(&[A, B], &s).unwrap();
        assert!(!passes(&r.geometry, N3), "loop around the town");
        assert!(r.length_m > 8000);
    }

    #[test]
    fn little_people_keeps_the_short_way() {
        let rt = town("2000");
        let s = Settings {
            people: Level::Little,
            ..Settings::default()
        };
        assert!(passes(&rt.route(&[A, B], &s).unwrap().geometry, N3));
    }

    /// The town graph with a place node of `kind` and optional population; the loop
    /// runs at latitude `loop_lat`.
    fn place(kind: &str, pop: Option<&str>, loop_lat: f64) -> Router {
        let mut tags = vec![
            ("place".to_string(), kind.to_string()),
            ("name".to_string(), "Place".to_string()),
        ];
        if let Some(p) = pop {
            tags.push(("population".to_string(), p.to_string()));
        }
        let nodes = [
            n(1, 45.0, 15.0),
            n(2, 45.0, 15.03),
            n(3, 45.0, 15.015),
            n(7, loop_lat, 15.0),
            n(8, loop_lat, 15.03),
            Elem::Node {
                id: 60,
                lat: 45.0,
                lon: 15.015,
                tags,
            },
        ];
        let ways = [
            way(1, &[1, 3, 2], &[("highway", "residential")]),
            way(2, &[1, 7, 8, 2], &[("highway", "residential")]),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        Router::new(g, None).0
    }

    #[test]
    fn default_population_by_kind() {
        use rustmad_maps::route::effective_population as ep;
        assert_eq!(ep("city", 0), 50_000);
        assert_eq!(ep("town", 0), 5_000);
        assert_eq!(ep("suburb", 0), 10_000);
        assert_eq!(ep("village", 0), 300);
        assert_eq!(ep("hamlet", 0), 50);
        assert_eq!(ep("village", 810), 810);
    }

    #[test]
    fn village_without_population_is_avoided() {
        // The village gets a zone (300 people, 0.62 km). A loop just outside it (3.9 km
        // against 2.4 km through the centre): "forbid" goes round; without a zone every
        // level would cross.
        let rt = place("village", None, 45.007);
        let s = Settings {
            people: Level::Forbid,
            ..Settings::default()
        };
        let r = rt.route(&[A, B], &s).unwrap();
        assert!(!passes(&r.geometry, N3), "loop around the village");
    }

    #[test]
    fn village_without_population_on_the_layer() {
        let rt = place("village", None, 45.03);
        let z = rt.people_in([14.9, 44.9, 15.1, 45.1], 10);
        assert_eq!(z.len(), 1, "{z:?}");
        assert_eq!(z[0].population, 300);
    }

    /// Start and finish 10 km north of a big city's centre, inside its 14.5 km zone; the
    /// south way passes 7.8 km from the centre and is a little shorter, the north way
    /// passes 12.2 km away.
    #[test]
    fn strong_prefers_the_way_farther_from_the_centre() {
        let nodes = [
            n(1, 45.09, 15.0),
            n(2, 45.09, 15.06),
            n(3, 45.11, 15.0),
            n(4, 45.11, 15.06),
            n(5, 45.072, 15.0),
            n(6, 45.072, 15.06),
            Elem::Node {
                id: 60,
                lat: 45.0,
                lon: 15.03,
                tags: vec![
                    ("place".into(), "city".into()),
                    ("name".into(), "City".into()),
                    ("population".into(), "800000".into()),
                ],
            },
        ];
        let ways = [
            way(1, &[1, 3, 4, 2], &[("highway", "residential")]),
            way(2, &[1, 5, 6, 2], &[("highway", "residential")]),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        let rt = Router::new(g, None).0;
        let (s, e) = ([15.0, 45.09], [15.06, 45.09]);
        let allow = rt.route(&[s, e], &Settings::default()).unwrap();
        assert!(
            passes(&allow.geometry, [15.03, 45.072]) || passes(&allow.geometry, [15.0, 45.072]),
            "allow: the shorter south way"
        );
        let strong = Settings {
            people: Level::Strong,
            ..Settings::default()
        };
        let r = rt.route(&[s, e], &strong).unwrap();
        assert!(
            passes(&r.geometry, [15.0, 45.11]),
            "strong: the north way, farther from the centre"
        );
    }

    #[test]
    fn forbid_people_still_reaches_a_town() {
        let rt = town("2000");
        let s = Settings {
            people: Level::Forbid,
            ..Settings::default()
        };
        // The finish is inside the town: a route exists.
        assert!(rt.route(&[[15.0, 45.03], N3], &s).is_ok());
    }
}

mod sheet {
    use super::*;

    fn named() -> Router {
        let nodes = [
            n(1, 45.0, 15.0),
            n(2, 45.0, 15.02),
            n(3, 45.0, 15.04),
            n(4, 45.02, 15.04),
            Elem::Node {
                id: 70,
                lat: 45.005,
                lon: 15.01,
                tags: vec![
                    ("place".into(), "village".into()),
                    ("name".into(), "Near".into()),
                    ("population".into(), "300".into()),
                ],
            },
            Elem::Node {
                id: 71,
                lat: 45.3,
                lon: 15.3,
                tags: vec![
                    ("place".into(), "town".into()),
                    ("name".into(), "Far".into()),
                    ("population".into(), "9000".into()),
                ],
            },
            Elem::Node {
                id: 72,
                lat: 45.012,
                lon: 15.045,
                tags: vec![
                    ("place".into(), "village".into()),
                    ("name".into(), "Later".into()),
                    ("population".into(), "20".into()),
                ],
            },
        ];
        let ways = [
            way(1, &[1, 2], &[("highway", "primary"), ("name", "East Road")]),
            way(2, &[2, 3], &[("highway", "primary"), ("name", "East Road")]),
            way(3, &[3, 4], &[("highway", "secondary"), ("ref", "D8")]),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        Router::new(g, None).0
    }

    #[test]
    fn legs_merge_by_road_with_bearings() {
        let s = named()
            .sheet(&[[15.0, 45.0], [15.04, 45.02]], &Settings::default())
            .unwrap();
        let roads: Vec<&str> = s.legs.iter().map(|l| l.road.as_str()).collect();
        assert_eq!(roads, ["East Road", "D8"]);
        assert!(
            (s.legs[0].bearing - 90.0).abs() < 1.0,
            "{}",
            s.legs[0].bearing
        );
        assert!(
            s.legs[1].bearing < 1.0 || s.legs[1].bearing > 359.0,
            "{}",
            s.legs[1].bearing
        );
        assert_eq!(s.legs[0].start_km, 0.0);
        assert!((s.legs[1].start_km - s.legs[0].length_m as f64 / 1000.0).abs() < 0.01);
        assert_eq!(
            s.legs.iter().map(|l| l.length_m).sum::<u64>(),
            s.route.length_m
        );
    }

    #[test]
    fn places_near_the_route_in_order() {
        let s = named()
            .sheet(&[[15.0, 45.0], [15.04, 45.02]], &Settings::default())
            .unwrap();
        let names: Vec<&str> = s.places.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Near", "Later"]);
        assert!(s.places[0].at_km < s.places[1].at_km);
        assert!(s.places.iter().all(|p| p.off_m <= 2000));
    }
}

mod sheet_names {
    use super::*;

    #[test]
    fn chokepoint_keeps_its_own_name_and_road() {
        let nodes = [n(1, 45.0, 15.0), n(2, 45.0, 15.02), n(3, 45.0, 15.04)];
        let ways = [
            way(
                1,
                &[1, 2],
                &[("highway", "motorway"), ("oneway", "no"), ("ref", "A1")],
            ),
            way(
                2,
                &[2, 3],
                &[
                    ("highway", "motorway"),
                    ("oneway", "no"),
                    ("ref", "A1"),
                    ("tunnel", "yes"),
                    ("name", "Mala Kapela"),
                ],
            ),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        let r = Router::new(g, None)
            .0
            .report(&[[15.0, 45.0], [15.04, 45.0]], &Settings::default())
            .unwrap();
        assert_eq!(r.chokepoints[0].name, "Mala Kapela (A1)");
    }

    #[test]
    fn sheet_lists_towns_and_villages_only() {
        let place = |id: i64, lat: f64, kind: &str| Elem::Node {
            id,
            lat,
            lon: 15.01,
            tags: vec![
                ("place".into(), kind.into()),
                ("name".into(), kind.into()),
                ("population".into(), "500".into()),
            ],
        };
        let nodes = [
            n(1, 45.0, 15.0),
            n(2, 45.0, 15.02),
            place(80, 45.001, "village"),
            place(81, 45.002, "suburb"),
            place(82, 45.003, "hamlet"),
            place(83, 45.004, "town"),
        ];
        let ways = [way(1, &[1, 2], &[("highway", "primary")])];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        let s = Router::new(g, None)
            .0
            .sheet(&[[15.0, 45.0], [15.02, 45.0]], &Settings::default())
            .unwrap();
        let mut kinds: Vec<&str> = s.places.iter().map(|p| p.kind.as_str()).collect();
        kinds.sort();
        assert_eq!(kinds, ["town", "village"]);
    }
}

mod places3a {
    use super::*;
    use rustmad_maps::geo::fold;

    fn pl(id: i64, lat: f64, lon: f64, tags: &[(&str, &str)]) -> Elem {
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

    fn rt() -> Router {
        let nodes = [
            n(1, 45.0, 15.0),
            n(2, 45.0, 15.02),
            pl(
                90,
                45.81,
                15.98,
                &[
                    ("place", "city"),
                    ("name", "Zagreb"),
                    ("name:ru", "Загреб"),
                    ("population", "767131"),
                ],
            ),
            pl(
                91,
                43.51,
                16.44,
                &[
                    ("place", "city"),
                    ("name", "Split"),
                    ("name:ru", "Сплит"),
                    ("population", "160577"),
                ],
            ),
            pl(
                92,
                45.0,
                15.01,
                &[("place", "hamlet"), ("name", "Splitovac")],
            ),
            pl(
                93,
                45.5,
                15.5,
                &[("place", "village"), ("name", "Gornji Split")],
            ),
            pl(
                94,
                45.2,
                15.2,
                &[
                    ("place", "village"),
                    ("name", "Đakovo Malo"),
                    ("population", "120"),
                ],
            ),
            pl(
                95,
                45.3,
                15.3,
                &[("shop", "bakery"), ("name", "Split Bakery")],
            ),
        ];
        let ways = [way(1, &[1, 2], &[("highway", "residential")])];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        Router::new(g, None).0
    }

    #[test]
    fn places_without_population_kept() {
        let r = rt();
        let names: Vec<&str> = r.graph().places.iter().map(|p| p.name.as_str()).collect();
        assert!(
            names.contains(&"Splitovac") && names.contains(&"Gornji Split"),
            "{names:?}"
        );
        assert!(!names.contains(&"Split Bakery"));
    }

    #[test]
    fn fold_removes_marks() {
        assert_eq!(fold("Đakovo  Malo"), "dakovo malo");
        assert_eq!(fold("Łódź"), "lodz");
        assert_eq!(fold("ZÜRICH"), "zurich");
        assert_eq!(fold("Сплит"), "сплит");
    }

    #[test]
    fn find_by_russian_and_folded_names() {
        let r = rt();
        assert_eq!(r.find_place("сплит", 5)[0].name, "Split");
        assert_eq!(r.find_place("dakovo", 5)[0].name, "Đakovo Malo");
        assert!(r.find_place("atlantis", 5).is_empty());
    }

    #[test]
    fn ranking_exact_prefix_contains_population() {
        let hits: Vec<String> = rt()
            .find_place("split", 10)
            .into_iter()
            .map(|h| h.name)
            .collect();
        assert_eq!(hits, ["Split", "Splitovac", "Gornji Split"]);
    }
}

/// `RUSTMAD_PBF=croatia.osm.pbf cargo test --release -p rustmad-maps --test route real_places -- --ignored --nocapture`
#[test]
#[ignore]
fn real_places() {
    let p = std::path::PathBuf::from(std::env::var("RUSTMAD_PBF").expect("RUSTMAD_PBF"));
    let g = rustmad_maps::pbf::read_pbf(&[p], &|_| {}).unwrap();
    println!("places {}", g.places.len());
    let (r, _) = Router::new(g, None);
    for q in [
        "Split",
        "сплит",
        "Загреб",
        "osijek",
        "Đakovo",
        "dakovo",
        "Dubrovnik",
        "Rijeka",
    ] {
        let t = std::time::Instant::now();
        let h = r.find_place(q, 3);
        println!(
            "{q}: {:?} ({:.1} ms)",
            h.iter()
                .map(|h| format!("{} {} {}", h.name, h.kind, h.population))
                .collect::<Vec<_>>(),
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}

mod analyze {
    use super::*;

    /// The people::town fixture with a side road at the north loop's middle: a junction
    /// (graph node) the detour via point can snap to.
    fn town_with_loop_junction() -> Router {
        let nodes = [
            n(1, 45.0, 15.0),
            n(2, 45.0, 15.03),
            n(3, 45.0, 15.015),
            n(7, 45.03, 15.0),
            n(9, 45.03, 15.015),
            n(8, 45.03, 15.03),
            n(10, 45.04, 15.015),
            Elem::Node {
                id: 60,
                lat: 45.0,
                lon: 15.015,
                tags: vec![
                    ("place".into(), "town".into()),
                    ("name".into(), "Town".into()),
                    ("population".into(), "2000".into()),
                ],
            },
        ];
        let ways = [
            way(1, &[1, 3, 2], &[("highway", "residential")]),
            way(2, &[1, 7, 9, 8, 2], &[("highway", "residential")]),
            way(3, &[9, 10], &[("highway", "residential")]),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        Router::new(g, None).0
    }

    fn strong_people() -> Settings {
        Settings {
            people: Level::Strong,
            ..Settings::default()
        }
    }

    fn km_by_class_sum(a: &rustmad_maps::route::Analysis) -> f64 {
        a.totals.km_by_class.values().sum()
    }

    #[test]
    fn analyze_counts_people_km_and_town_through_centre() {
        let a = people::town("2000")
            .analyze(&[A, B], &strong_people())
            .unwrap();
        assert!(a.totals.people_km > 0.0, "{:?}", a.totals);
        assert_eq!(a.towns.len(), 1, "{:?}", a.towns);
        assert_eq!(a.towns[0].name, "Town");
        assert!(a.towns[0].km_inside > 0.0);
        assert!(
            a.stretches
                .iter()
                .any(|s| s.violates.contains(&"people strong".to_string())),
            "{:?}",
            a.stretches
        );
        assert_eq!(
            a.totals.violations as usize,
            a.stretches
                .iter()
                .filter(|s| !s.violates.is_empty())
                .count()
        );
    }

    #[test]
    fn analyze_flags_strong_class_and_totals_match_route() {
        let s = Settings {
            motorway: Level::Strong,
            ..Settings::default()
        };
        let r = router();
        let a = r.analyze(&[A, B], &s).unwrap();
        let rt = r.route(&[A, B], &s).unwrap();
        assert!((a.totals.length_km - rt.length_m as f64 / 1000.0).abs() < 0.01);
        assert!((a.totals.time_min - rt.time_s as f64 / 60.0).abs() < 0.1);
        assert!((km_by_class_sum(&a) - a.totals.length_km).abs() < 0.01);
        if a.totals.km_by_class.contains_key("motorway") {
            assert!(a
                .stretches
                .iter()
                .any(|s| s.violates.contains(&"motorway strong".to_string())));
        }
    }

    #[test]
    fn analyze_merges_short_stretches() {
        let a = router().analyze(&[A, B], &Settings::default()).unwrap();
        assert!(
            a.stretches.len() == 1 || a.stretches.iter().all(|s| s.to_km - s.from_km >= 0.5),
            "{:?}",
            a.stretches
        );
        assert_eq!(a.stretches.first().unwrap().from_km, 0.0);
        assert!((a.stretches.last().unwrap().to_km - a.totals.length_km).abs() < 0.01);
    }

    #[test]
    fn analysis_judged_by_other_settings() {
        // Routed with people allowed, judged by the user's "people strong".
        let (_, a) = people::town("2000")
            .report_and_analysis_judged(&[A, B], &Settings::default(), &strong_people())
            .unwrap();
        assert!(a.totals.violations > 0, "{:?}", a.stretches);
    }

    #[test]
    fn alternatives_detour_around_town() {
        let rt = town_with_loop_junction();
        let s = strong_people();
        let (_, base) = rt.report_and_analysis(&[A, B], &s).unwrap();
        let c = rt.alternatives(&[A, B], &s, &s, 8).unwrap();
        assert!(!c.is_empty(), "candidates expected");
        assert!(c.len() <= 8);
        for k in &c {
            assert_eq!(k.points.len(), 3, "{k:?}");
            assert_eq!(k.points[0], A);
            assert_eq!(k.points[2], B);
            assert!(!k.label.is_empty());
        }
        assert!(
            c.iter()
                .any(|k| k.analysis.totals.people_km < base.totals.people_km),
            "one candidate goes round the town"
        );
    }

    #[test]
    fn alternatives_empty_without_violations() {
        let c = people::town("2000")
            .alternatives(&[A, B], &Settings::default(), &Settings::default(), 8)
            .unwrap();
        assert!(c.is_empty());
    }

    /// A 7.9 km road through a town of 2 000 with junctions at the town's edges: only the
    /// middle arc is near people.
    fn long_road_through_town() -> Router {
        let nodes = [
            n(1, 45.0, 14.95),
            n(11, 45.0, 15.005),
            n(12, 45.0, 15.025),
            n(2, 45.0, 15.05),
            n(21, 45.01, 15.005),
            n(22, 45.01, 15.025),
            Elem::Node {
                id: 60,
                lat: 45.0,
                lon: 15.015,
                tags: vec![
                    ("place".into(), "town".into()),
                    ("name".into(), "Town".into()),
                    ("population".into(), "2000".into()),
                ],
            },
        ];
        let ways = [
            way(1, &[1, 11, 12, 2], &[("highway", "residential")]),
            way(2, &[11, 21], &[("highway", "residential")]),
            way(3, &[12, 22], &[("highway", "residential")]),
        ];
        let g = build(
            |f| ways.iter().cloned().for_each(&mut *f),
            |f| nodes.iter().cloned().for_each(&mut *f),
            &|_| {},
        );
        Router::new(g, None).0
    }

    #[test]
    fn analyze_counts_violation_km() {
        let a = long_road_through_town()
            .analyze(&[[14.95, 45.0], [15.05, 45.0]], &strong_people())
            .unwrap();
        let km: f64 = a
            .stretches
            .iter()
            .filter(|s| !s.violates.is_empty())
            .map(|s| s.to_km - s.from_km)
            .sum();
        assert!(a.totals.violation_km > 0.0);
        // People: only the km actually near people count, not the whole stretch.
        let hot: f64 = a.stretches.iter().map(|s| s.hot_km).sum();
        assert!((a.totals.violation_km - hot).abs() < 1e-9, "{:?}", a.totals);
        assert!(
            a.totals.violation_km < km,
            "hot {} < stretch {km}",
            a.totals.violation_km
        );
    }

    #[test]
    fn class_violation_counts_the_whole_stretch() {
        let s = Settings {
            motorway: Level::Strong,
            ..Settings::default()
        };
        let a = router().analyze(&[A, B], &s).unwrap();
        let km: f64 = a
            .stretches
            .iter()
            .filter(|x| x.violates.iter().any(|v| v.starts_with("motorway")))
            .map(|x| x.to_km - x.from_km)
            .sum();
        assert!((a.totals.violation_km - km).abs() < 1e-9, "{:?}", a.totals);
    }

    fn st(from: f64, to: f64, people_km: f64) -> rustmad_maps::route::Stretch {
        rustmad_maps::route::Stretch {
            from_km: from,
            to_km: to,
            class: "minor".into(),
            people_km,
            hot_km: 0.0,
            start: [15.0, 45.0],
            end: [15.1, 45.0],
            violates: vec!["motorway strong".into()],
        }
    }

    /// "Better" is decided by km first: the longest violating stretches get the detours.
    #[test]
    fn worst_stretches_longest_first() {
        let s = [st(0.0, 2.0, 1.5), st(2.0, 62.0, 0.1), st(62.0, 70.0, 0.9)];
        let w = rustmad_maps::route::worst_stretches(&s, 2);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].from_km, 2.0);
        assert_eq!(w[1].from_km, 62.0);
    }

    #[test]
    fn alternatives_refuse_full_point_list() {
        let pts: Vec<[f64; 2]> = (0..25).map(|i| [15.0 + i as f64 * 0.001, 45.0]).collect();
        let e = town_with_loop_junction()
            .alternatives(&pts, &strong_people(), &strong_people(), 8)
            .unwrap_err();
        assert_eq!(e.to_string(), "at most 24 points for detours");
    }

    #[test]
    fn analyze_without_people_setting_has_no_violations() {
        let a = people::town("2000")
            .analyze(&[A, B], &Settings::default())
            .unwrap();
        assert_eq!(a.totals.violations, 0);
    }
}
