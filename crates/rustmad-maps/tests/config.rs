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

#[test]
fn token_from_file() {
    let dir = tempfile::tempdir().unwrap();
    let tf = dir.path().join("maps.token");
    std::fs::write(&tf, format!("{}\n", "k".repeat(64))).unwrap();
    let p = dir.path().join("maps.toml");
    std::fs::write(&p, format!("token_file = \"{}\"\n", tf.display())).unwrap();
    assert_eq!(Config::load(&p).unwrap().token, "k".repeat(64));
    std::fs::remove_file(&tf).unwrap();
    assert!(Config::load(&p).is_err(), "missing token file must fail");
}

#[test]
fn assets_config_needs_no_token() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("maps.toml");
    std::fs::write(
        &p,
        "token_file = \"/nonexistent/maps.token\"\ndir = \"/x\"\n",
    )
    .unwrap();
    assert_eq!(
        Config::load_for_assets(&p).unwrap().dir,
        std::path::PathBuf::from("/x")
    );
}

#[test]
fn graph_memory_optional() {
    let t = format!("token = \"{}\"\n", "t".repeat(32));
    assert_eq!(load(&t).unwrap().graph_memory_gb, None);
    let c = load(&format!("{t}graph_memory_gb = 3.5\n")).unwrap();
    assert_eq!(c.graph_memory_gb, Some(3.5));
}
