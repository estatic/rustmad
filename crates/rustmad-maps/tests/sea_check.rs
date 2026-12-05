use rustmad_maps::sea::check::{check, Boat, LegReport, Profile, Status, WarnKind};
use rustmad_maps::sea::depth::{Depths, MemGrid, Source};
use rustmad_maps::sea::magnetic::declination;
use rustmad_maps::sea::{CoastSeg, SeaData, SeaKind, SeaObject};

const YEAR: f64 = 2026.0;
/// The test leg: due north along 16.5° E from 43.0° to 43.1° N (≈ 11.1 km).
const A: [f64; 2] = [16.5, 43.0];
const B: [f64; 2] = [16.5, 43.1];

fn deep() -> Depths {
    Depths(vec![Box::new(MemGrid::new(
        [0.0, 30.0, 40.0, 60.0],
        1,
        1,
        vec![20.0],
        Source::Emodnet,
    ))])
}

/// 10 rows of 0.01° over the test leg: row 0 = 43.09–43.10 (north).
fn banded(row: usize, v: f32) -> Depths {
    let mut vals = vec![20.0; 10];
    vals[row] = v;
    Depths(vec![Box::new(MemGrid::new(
        [16.0, 43.0, 17.0, 43.1],
        1,
        10,
        vals,
        Source::Emodnet,
    ))])
}

fn empty() -> SeaData {
    SeaData::new(Vec::new(), Vec::new())
}

fn boat(p: Profile) -> Boat {
    Boat::profile(p, 1.8)
}

fn one(points: &[[f64; 2]], b: &Boat, d: &Depths, s: &SeaData) -> LegReport {
    let mut r = check(points, b, d, s, YEAR);
    assert_eq!(r.len(), points.len() - 1);
    r.remove(0)
}

fn kinds(r: &LegReport) -> Vec<WarnKind> {
    r.warnings.iter().map(|w| w.kind).collect()
}

#[test]
fn profiles() {
    let b = Boat::profile(Profile::Beginner, 1.8);
    assert_eq!(
        (b.draft_m, b.margin_m, b.hazard_m, b.ack_before_print),
        (1.8, 1.0, 200.0, true)
    );
    assert_eq!(b.speed_kn, 5.0);
    let e = Boat::profile(Profile::Experienced, 1.2);
    assert_eq!(
        (e.draft_m, e.margin_m, e.hazard_m, e.ack_before_print),
        (1.2, 0.5, 50.0, false)
    );
    let c = Boat::profile(Profile::Custom, 1.0);
    assert_eq!(
        (c.margin_m, c.hazard_m, c.ack_before_print),
        (1.0, 200.0, true)
    );
}

#[test]
fn deep_water_ok() {
    let r = one(&[A, B], &boat(Profile::Beginner), &deep(), &empty());
    assert_eq!(r.status, Status::Ok, "{:?}", r.warnings);
    let (d, _, src) = r.least_depth.clone().unwrap();
    assert_eq!((d, src.as_str()), (20.0, "EMODnet"));
    assert!(r.warnings.is_empty());
}

#[test]
fn shallow_band_is_danger() {
    let mut b = boat(Profile::Experienced);
    b.draft_m = 1.8; // 1.8 + 0.5 > 1.5
    let r = one(&[A, B], &b, &banded(5, 1.5), &empty());
    assert_eq!(r.status, Status::Danger);
    let w = r
        .warnings
        .iter()
        .find(|w| w.kind == WarnKind::Shallow)
        .expect("shallow");
    assert!((43.04..=43.05).contains(&w.lat), "{}", w.lat);
    assert_eq!(w.source, "EMODnet");
    assert!(w.accuracy.contains("115 m"), "{}", w.accuracy);
    assert_eq!(r.least_depth.unwrap().0, 1.5);
}

#[test]
fn no_data_gap_is_warn() {
    let r = one(
        &[A, B],
        &boat(Profile::Beginner),
        &banded(3, f32::NAN),
        &empty(),
    );
    assert_eq!(r.status, Status::Warn);
    assert_eq!(kinds(&r), [WarnKind::NoData]);
    assert_eq!(r.warnings[0].source, "none");
}

#[test]
fn gebco_only_is_coarse() {
    let d = Depths(vec![Box::new(MemGrid::new(
        [15.0, 42.0, 18.0, 45.0],
        1,
        1,
        vec![30.0],
        Source::Gebco,
    ))]);
    let r = one(&[A, B], &boat(Profile::Beginner), &d, &empty());
    assert_eq!(r.status, Status::Warn);
    assert_eq!(kinds(&r), [WarnKind::Coarse]);
    assert_eq!(r.warnings[0].source, "GEBCO");
    assert!(
        r.warnings[0].accuracy.contains("≈ 450 m"),
        "{}",
        r.warnings[0].accuracy
    );
}

fn coast_at(lat: f64) -> SeaData {
    SeaData::new(
        Vec::new(),
        vec![CoastSeg {
            a: [16.4, lat],
            b: [16.6, lat],
        }],
    )
}

#[test]
fn land_crossing_is_danger() {
    let r = one(&[A, B], &boat(Profile::Beginner), &deep(), &coast_at(43.05));
    assert_eq!(r.status, Status::Danger);
    let w = r
        .warnings
        .iter()
        .find(|w| w.kind == WarnKind::Land)
        .expect("land");
    assert!((w.lat - 43.05).abs() < 1e-4, "{}", w.lat);
    assert_eq!(w.source, "OSM");
}

#[test]
fn endpoint_20m_over_the_coast_is_not_land() {
    // A marina point 20 m inside the coastline edge.
    let end = [16.5, 43.05 + 20.0 / 111_320.0];
    let r = one(
        &[A, end],
        &boat(Profile::Beginner),
        &deep(),
        &coast_at(43.05),
    );
    assert!(!kinds(&r).contains(&WarnKind::Land), "{:?}", r.warnings);
    // And a start 20 m on the land side.
    let start = [16.5, 43.05 + 20.0 / 111_320.0];
    let r = one(
        &[start, B],
        &boat(Profile::Beginner),
        &deep(),
        &coast_at(43.05),
    );
    assert!(!kinds(&r).contains(&WarnKind::Land), "{:?}", r.warnings);
}

fn rock_east(m: f64) -> SeaData {
    let dlon = m / (111_320.0 * 43.05f64.to_radians().cos());
    SeaData::new(
        vec![SeaObject {
            kind: SeaKind::Rock,
            lat: 43.05,
            lon: 16.5 + dlon,
            name: None,
            light: None,
            osm: 9,
        }],
        Vec::new(),
    )
}

#[test]
fn rock_distances_by_profile() {
    let r = one(
        &[A, B],
        &boat(Profile::Beginner),
        &deep(),
        &rock_east(150.0),
    );
    assert_eq!(r.status, Status::Warn);
    assert_eq!(
        kinds(&r),
        [WarnKind::Hazard(SeaKind::Rock)],
        "one warning per object"
    );
    assert!(
        (r.warnings[0].dist_m - 150.0).abs() < 3.0,
        "{}",
        r.warnings[0].dist_m
    );
    assert_eq!(r.warnings[0].source, "OSM");

    let r = one(&[A, B], &boat(Profile::Beginner), &deep(), &rock_east(80.0));
    assert_eq!(r.status, Status::Danger);

    let r = one(
        &[A, B],
        &boat(Profile::Experienced),
        &deep(),
        &rock_east(150.0),
    );
    assert_eq!(r.status, Status::Ok);
    assert!(r.warnings.is_empty());
}

#[test]
fn course_distance_time() {
    let r = one(
        &[[16.0, 45.0], [16.1, 45.0]],
        &boat(Profile::Beginner),
        &deep(),
        &empty(),
    );
    assert_eq!(r.course_true, 90.0);
    let mag = 90.0 - declination(45.0, 16.0, YEAR);
    // true course 89.97 is shown as 90.0; magnetic is rounded on its own.
    assert!(
        (r.course_mag - mag).abs() <= 0.1,
        "{} vs {mag}",
        r.course_mag
    );

    let r = one(
        &[A, [16.5, 44.0]],
        &boat(Profile::Beginner),
        &deep(),
        &empty(),
    );
    assert_eq!(r.course_true, 0.0);
    assert!((r.dist_nm - 60.0).abs() < 0.2, "{}", r.dist_nm);
    assert!((r.time_min - r.dist_nm / 5.0 * 60.0).abs() < 1e-9);
}

#[test]
fn several_points_give_several_legs() {
    let r = check(
        &[A, B, [16.6, 43.1]],
        &boat(Profile::Beginner),
        &deep(),
        &empty(),
        YEAR,
    );
    assert_eq!(r.len(), 2);
    assert_eq!(r[1].from, B);
    assert_eq!(r[1].course_true.round(), 90.0);
    assert!(check(&[A], &boat(Profile::Beginner), &deep(), &empty(), YEAR).is_empty());
}

#[test]
fn long_leg_is_fast() {
    let t = std::time::Instant::now();
    let r = one(
        &[[14.0, 43.0], [17.7, 43.0]],
        &boat(Profile::Beginner),
        &deep(),
        &empty(),
    );
    assert!(t.elapsed().as_secs_f64() < 1.0, "{:?}", t.elapsed());
    assert!((r.dist_nm * 1.852 - 300.0).abs() < 5.0, "{}", r.dist_nm);
    assert_eq!(r.status, Status::Ok);
}

#[test]
fn very_long_leg_sampled_coarser_with_warning() {
    let r = one(
        &[[0.0, 43.0], [18.0, 43.0]],
        &boat(Profile::Beginner),
        &deep(),
        &empty(),
    );
    assert!(r.samples <= 20_000, "{}", r.samples);
    assert_eq!(r.status, Status::Warn);
    let w = r
        .warnings
        .iter()
        .find(|w| w.kind == WarnKind::Coarse)
        .expect("coarse");
    assert!(w.accuracy.contains("sampled every"), "{}", w.accuracy);
}

#[test]
fn antimeridian_leg_does_not_wrap() {
    let r = one(
        &[[179.9, 0.0], [-179.9, 0.0]],
        &boat(Profile::Beginner),
        &deep(),
        &empty(),
    );
    assert!((r.dist_nm - 12.0).abs() < 0.2, "{}", r.dist_nm);
    assert!(r.samples <= 1000, "{}", r.samples);
    assert_eq!(r.course_true.round(), 90.0);
    assert_eq!(kinds(&r), [WarnKind::NoData]);
}

/// `p` moved by metres east and north.
fn offset(p: [f64; 2], east_m: f64, north_m: f64) -> [f64; 2] {
    [
        p[0] + east_m / (111_320.0 * p[1].to_radians().cos()),
        p[1] + north_m / 111_320.0,
    ]
}

#[test]
fn leg_through_a_sparse_reef_way_is_danger() {
    use rustmad_maps::graph::Elem;
    // Two reef nodes 400 m apart, the leg passes between them.
    let w = offset([16.5, 43.05], -200.0, 0.0);
    let e = offset([16.5, 43.05], 200.0, 0.0);
    let ways = [Elem::Way {
        id: 50,
        refs: vec![1, 2],
        tags: vec![("natural".into(), "reef".into())],
    }];
    let nodes = [
        Elem::Node {
            id: 1,
            lat: w[1],
            lon: w[0],
            tags: vec![],
        },
        Elem::Node {
            id: 2,
            lat: e[1],
            lon: e[0],
            tags: vec![],
        },
    ];
    let (o, c) = rustmad_maps::sea::objects::extract(
        |f| ways.iter().cloned().for_each(&mut *f),
        |f| nodes.iter().cloned().for_each(&mut *f),
    );
    let r = one(
        &[A, B],
        &boat(Profile::Experienced),
        &deep(),
        &SeaData::new(o, c),
    );
    assert_eq!(r.status, Status::Danger, "{:?}", r.warnings);
    assert_eq!(kinds(&r), [WarnKind::Hazard(SeaKind::Shoal)]);
    assert!(r.warnings[0].dist_m < 6.0, "{}", r.warnings[0].dist_m);
}

#[test]
fn inland_marina_at_a_shallow_angle_is_not_land() {
    let end = [16.5, 43.05 + 20.0 / 111_320.0];
    let a = 10f64.to_radians();
    let start = offset(end, -2000.0 * a.cos(), -2000.0 * a.sin());
    let r = one(
        &[start, end],
        &boat(Profile::Beginner),
        &deep(),
        &coast_at(43.05),
    );
    assert!(!kinds(&r).contains(&WarnKind::Land), "{:?}", r.warnings);
}

#[test]
fn mole_near_the_leg_end_is_land() {
    // A 22 m wide mole; the leg ends 22 m past it.
    let coast = SeaData::new(
        Vec::new(),
        vec![
            CoastSeg {
                a: [16.4, 43.05],
                b: [16.6, 43.05],
            },
            CoastSeg {
                a: [16.6, 43.0502],
                b: [16.4, 43.0502],
            },
        ],
    );
    let r = one(
        &[A, [16.5, 43.0504]],
        &boat(Profile::Beginner),
        &deep(),
        &coast,
    );
    assert_eq!(r.status, Status::Danger);
    let w = r
        .warnings
        .iter()
        .find(|w| w.kind == WarnKind::Land)
        .expect("land");
    assert!((w.lat - 43.05).abs() < 1e-5, "{}", w.lat);
}
