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

#[test]
fn no_or_bad_coordinates() {
    assert_eq!(coords("<p>No place here</p>"), None);
    assert_eq!(coords(r#"<span class="geo">95.0; 15.0</span>"#), None);
    assert_eq!(coords(r#"<span class="geo">abc; def</span>"#), None);
}
