use rustmad_maps::config::Config;

fn load(body: &str) -> Result<Config, rustmad_maps::error::MapsError> {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("maps.toml");
    std::fs::write(&p, body).unwrap();
    Config::load(&p)
}

#[test]
fn token_required_and_long() {
    assert!(load("").is_err());
    assert!(load(&format!("token = \"{}\"", "a".repeat(31))).is_err());
    assert!(load(&format!("token = \"{}\"", "a".repeat(32))).is_ok());
}

#[test]
fn defaults_applied() {
    let c = load(&format!("token = \"{}\"", "t".repeat(40))).unwrap();
    assert_eq!(c.listen, "0.0.0.0:8096");
    assert_eq!(c.base_url, "http://0.0.0.0:8096");
    assert_eq!(c.catalog_url, "https://download.geofabrik.de/index-v1.json");
    assert_eq!(
        c.planet_url,
        "https://download.versatiles.org/osm-vector/osm-vector.20261027.versatiles"
    );
    assert_eq!(c.versatiles, std::path::PathBuf::from("versatiles"));
    assert_eq!(
        c.ratio.keys().copied().collect::<Vec<u8>>(),
        vec![10, 11, 12, 13, 14]
    );
    assert!(c.mqtt.is_none());
}

#[test]
fn mqtt_section_parsed() {
    let c = load(&format!(
        "token = \"{}\"\n[mqtt]\nhost = \"10.10.0.5\"\nport = 1883\nuser = \"rustmad\"\npassword = \"p\"\n",
        "t".repeat(40)
    ))
    .unwrap();
    assert_eq!(c.mqtt.unwrap().host, "10.10.0.5");
}

#[test]
fn debug_hides_secrets() {
    let c = load(&format!(
        "token = \"{}\"\n[mqtt]\nhost = \"h\"\nport = 1883\nuser = \"u\"\npassword = \"secretpw\"\n",
        "z".repeat(40)
    ))
    .unwrap();
    let d = format!("{c:?}");
    assert!(
        !d.contains(&"z".repeat(40)) && !d.contains("secretpw"),
        "{d}"
    );
}
