use rustmad_core::geoindex::coords;

fn close(a: Option<(f64, f64)>, b: (f64, f64)) -> bool {
    a.is_some_and(|(x, y)| (x - b.0).abs() < 1e-4 && (y - b.1).abs() < 1e-4)
}

#[test]
fn geo_microformat_decimal() {
    let h = r#"<p>Text</p><span class="geo-dec">45.8131°N 15.9775°E</span><span class="geo">45.8131; 15.9775</span>"#;
    assert!(close(coords(h), (45.8131, 15.9775)), "{:?}", coords(h));
}

#[test]
fn geohack_dms_and_decimal_params() {
    let dms = r#"<a href="https://geohack.toolforge.org/geohack.php?pagename=Zagreb&amp;params=45_48_47_N_15_58_39_E_type:city">x</a>"#;
    assert!(
        close(
            coords(dms),
            (
                45.0 + 48.0 / 60.0 + 47.0 / 3600.0,
                15.0 + 58.0 / 60.0 + 39.0 / 3600.0
            )
        ),
        "{:?}",
        coords(dms)
    );
    let dec =
        r#"<a href="//geohack.toolforge.org/geohack.php?params=43.508_N_16.44_E_region:HR">x</a>"#;
    assert!(close(coords(dec), (43.508, 16.44)), "{:?}", coords(dec));
    let sw = r#"<a href="https://geohack.toolforge.org/geohack.php?params=33_52_S_151_12_E">x</a>"#;
    assert!(
        close(coords(sw), (-(33.0 + 52.0 / 60.0), 151.2)),
        "{:?}",
        coords(sw)
    );
    let west = r#"<span class="geo">40.7128; -74.0060</span>"#;
    assert!(close(coords(west), (40.7128, -74.006)));
}

/// Markup of real Kiwix (mwoffliner) ZIMs: no `geo` span, no geohack link — a page
/// `<meta name="geo.position">` and `data-param` of the coordinates template.
#[test]
fn mwoffliner_zim_markup() {
    let meta = r#"<head><meta name="geo.position" content="45.8;15.95"></head>"#;
    assert!(close(coords(meta), (45.8, 15.95)), "{:?}", coords(meta));
    let reordered = r#"<meta content="-33.87; 151.21" name="geo.position" />"#;
    assert!(
        close(coords(reordered), (-33.87, 151.21)),
        "{:?}",
        coords(reordered)
    );
    let param = r#"<span class="coordinates  nourlexpansion" data-param="45_48_00_N_15_57_00_E_scale:100000_region:HR_type:city">"#;
    assert!(close(coords(param), (45.8, 15.95)), "{:?}", coords(param));
    // Page coordinates win over an inline template elsewhere in the text.
    let both = format!(
        "{meta}<p>{}</p>",
        r#"<span class="coordinates" data-param="10_N_20_E">"#
    );
    assert!(close(coords(&both), (45.8, 15.95)), "{:?}", coords(&both));
    assert_eq!(coords(r#"<meta name="geo.position" content="">"#), None);
    assert_eq!(coords(r#"<meta name="geo.position" content="91;0">"#), None);
}

#[test]
fn no_or_bad_coordinates() {
    assert_eq!(coords("<p>No place here</p>"), None);
    assert_eq!(coords(r#"<span class="geo">95.0; 15.0</span>"#), None);
    assert_eq!(coords(r#"<span class="geo">abc; def</span>"#), None);
}

mod index {
    use rustmad_core::geoindex::{build_book, GeoIndex};
    use std::path::PathBuf;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustmad-geo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("geo")).unwrap();
        d
    }

    fn sample(d: &std::path::Path) {
        let lines = [
            r#"{"lat":45.8131,"lon":15.9775,"path":"A/Zagreb","title":"Zagreb"}"#,
            r#"{"lat":45.4929,"lon":15.5553,"path":"A/Karlovac","title":"Karlovac"}"#,
            r#"{"lat":43.5081,"lon":16.4402,"path":"A/Split","title":"Split"}"#,
            r#"{"lat":42.6507,"lon":18.0944,"path":"A/Dubrovnik","title":"Dubrovnik"}"#,
        ];
        std::fs::write(d.join("geo/wiki_hr.jsonl"), lines.join("\n")).unwrap();
        std::fs::write(d.join("geo/broken.jsonl"), "not json\n").unwrap();
    }

    #[test]
    fn near_returns_nearest_first_within_radius() {
        let d = dir("near");
        sample(&d);
        let g = GeoIndex::load(&d);
        assert_eq!(g.len(), 4, "broken lines skipped");
        let hits = g.near(45.80, 15.97, 60_000.0, 10);
        let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, ["Zagreb", "Karlovac"]);
        assert_eq!(hits[0].book, "wiki_hr");
        assert!(hits[0].dist_m < 2_000);
    }

    /// A dense city at the start must not eat the whole limit: with more hits than
    /// `limit`, the answer covers the whole route (found on ruwiki: 100 of 100 hits in
    /// the first 68 km of a 300 km route, Split missing).
    #[test]
    fn along_limit_spreads_over_the_route() {
        let d = dir("spread");
        let mut lines: Vec<String> = (0..50)
            .map(|i| {
                format!(
                    r#"{{"lat":{},"lon":15.9775,"path":"A/Z{i}","title":"Z{i}"}}"#,
                    45.8131 + i as f64 * 0.0001
                )
            })
            .collect();
        lines
            .push(r#"{"lat":45.4929,"lon":15.5553,"path":"A/Karlovac","title":"Karlovac"}"#.into());
        lines.push(r#"{"lat":43.5081,"lon":16.4402,"path":"A/Split","title":"Split"}"#.into());
        std::fs::write(d.join("geo/dense.jsonl"), lines.join("\n")).unwrap();
        let g = GeoIndex::load(&d);
        let line = [[15.9775, 45.8131], [15.5553, 45.4929], [16.4402, 43.5081]];
        let hits = g.along(&line, 5_000.0, 10).unwrap();
        assert_eq!(hits.len(), 10);
        let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
        assert!(
            titles.contains(&"Karlovac") && titles.contains(&"Split"),
            "{titles:?}"
        );
        assert!(
            hits.windows(2).all(|w| w[0].at_km <= w[1].at_km),
            "route order"
        );
        // Fewer hits than the limit: all of them.
        assert_eq!(g.along(&line, 5_000.0, 100).unwrap().len(), 52);
    }

    #[test]
    fn along_in_route_order() {
        let d = dir("along");
        sample(&d);
        let g = GeoIndex::load(&d);
        // Zagreb → Karlovac → Split as a line.
        let line = [[15.98, 45.81], [15.55, 45.49], [16.44, 43.51]];
        let hits = g.along(&line, 5_000.0, 10).unwrap();
        let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, ["Zagreb", "Karlovac", "Split"]);
        assert!(hits[0].at_km.unwrap() < hits[1].at_km.unwrap());
    }

    #[test]
    fn fixture_zim_builds() {
        let d = dir("build");
        let zim = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/wikibooks_be_all_nopic_2017-02.zim");
        let n = build_book(&zim, &d.join("geo/wb.jsonl"), &|_, _| {}).unwrap();
        assert!(d.join("geo/wb.jsonl").exists());
        assert_eq!(GeoIndex::load(&d).len(), n);
    }

    /// Progress counts articles over all books (not books): one big book must not
    /// stay at "0 of 1" for hours. Monotonic, ends at total of total.
    #[test]
    fn library_progress_counts_articles() {
        let d = dir("libprog");
        let lib = d.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let zim = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/wikibooks_be_all_nopic_2017-02.zim");
        std::fs::copy(&zim, lib.join("a.zim")).unwrap();
        std::fs::copy(&zim, lib.join("b.zim")).unwrap();
        let one = rustmad_core::zim_reader::ZimReader::open(&zim)
            .unwrap()
            .article_ids()
            .unwrap()
            .len();
        let seen = std::sync::Mutex::new(Vec::new());
        rustmad_core::geoindex::build_library(&lib, &d, &|i, n| seen.lock().unwrap().push((i, n)))
            .unwrap();
        let seen = seen.into_inner().unwrap();
        assert!(seen.iter().all(|&(_, n)| n == 2 * one), "{seen:?}");
        assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "{seen:?}");
        assert_eq!(seen.last(), Some(&(2 * one, 2 * one)));
        assert!(seen.iter().any(|&(i, _)| i > 0 && i < 2 * one), "{seen:?}");
    }
}

mod hostile {
    use rustmad_core::geoindex::GeoIndex;

    #[test]
    fn along_refuses_huge_or_bad_input_fast() {
        let g = GeoIndex::default();
        let t = std::time::Instant::now();
        assert!(
            g.along(&[[0.0, 0.0], [179.0, 0.0]], 100.0, 10).is_err(),
            "too many steps"
        );
        assert!(g.along(&[[f64::NAN, 0.0], [1.0, 0.0]], 1000.0, 10).is_err());
        assert!(g
            .along(&[[0.0, 0.0], [1.0, 0.0]], f64::INFINITY, 10)
            .is_err());
        assert!(g.along(&[[0.0, 95.0], [1.0, 0.0]], 1000.0, 10).is_err());
        let many = vec![[15.0, 45.0]; 20_001];
        assert!(g.along(&many, 1000.0, 10).is_err());
        assert!(t.elapsed() < std::time::Duration::from_millis(200));
    }
}

mod dense {
    use rustmad_core::geoindex::GeoIndex;

    #[test]
    fn duplicate_points_over_a_dense_area_stay_fast() {
        let d = std::env::temp_dir().join(format!("rustmad-geo-dense-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("geo")).unwrap();
        let lines: Vec<String> = (0..50_000)
            .map(|i| {
                format!(
                    r#"{{"lat":{},"lon":{},"path":"A/{i}","title":"T{i}"}}"#,
                    45.8 + (i % 250) as f64 * 1e-4,
                    15.97 + (i / 250) as f64 * 1e-4
                )
            })
            .collect();
        std::fs::write(d.join("geo/b.jsonl"), lines.join("\n")).unwrap();
        let g = GeoIndex::load(&d);
        let line = vec![[15.98, 45.81]; 20_000];
        let t = std::time::Instant::now();
        let r = g.along(&line, 20_000.0, 10);
        assert!(
            t.elapsed() < std::time::Duration::from_millis(500),
            "{:?}",
            t.elapsed()
        );
        // Either answered (duplicates skipped) or refused by the work budget — never slow.
        if let Ok(h) = r {
            assert_eq!(h.len(), 10);
        }
    }
}
