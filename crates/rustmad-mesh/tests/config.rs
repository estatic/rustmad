use rustmad_mesh::config::{Config, TransportKind};

pub const FULL: &str = r#"
listen = "0.0.0.0:8098"
base_url = "http://mesh.example:8098"
token = "component-token-0123456789abcdef0123"
state_dir = "/var/db/rustmad-mesh"

[mqtt]
host = "mqtt.example"
user = "rustmad-mesh"
password = "pw"

[core]
url = "http://core.example:8090"
token_file = "/usr/local/etc/rustmad/mesh-core.token"

[node]
transport = "http"
http_url = "http://meshtastic.local"
"#;

#[test]
fn full_example_parses() {
    let c = Config::parse(FULL).unwrap();
    assert_eq!(c.listen, "0.0.0.0:8098");
    assert_eq!(c.core.url, "http://core.example:8090");
    assert_eq!(c.node.transport, TransportKind::Http);
    assert_eq!(c.node.http_url, "http://meshtastic.local");
    assert_eq!(c.mqtt.as_ref().unwrap().port, 1883);
}

#[test]
fn http_transport_needs_http_url() {
    let raw = FULL.replace("http_url = \"http://meshtastic.local\"", "");
    let e = Config::parse(&raw).unwrap_err();
    assert!(e.contains("node.http_url"), "{e}");
}

#[test]
fn unknown_transport_is_rejected() {
    let raw = FULL.replace("transport = \"http\"", "transport = \"pigeon\"");
    assert!(Config::parse(&raw).is_err());
}

#[test]
fn load_reads_core_token_and_checks_lengths() {
    let dir = tempfile::tempdir().unwrap();
    let core_tok = dir.path().join("core.token");
    std::fs::write(&core_tok, "mesh-core-token-0123456789abcdef0123\n").unwrap();
    let cfg = dir.path().join("mesh.toml");
    let raw = FULL.replace(
        "/usr/local/etc/rustmad/mesh-core.token",
        core_tok.to_str().unwrap(),
    );
    std::fs::write(&cfg, &raw).unwrap();
    let c = Config::load(&cfg).unwrap();
    assert_eq!(c.core.token, "mesh-core-token-0123456789abcdef0123");

    std::fs::write(&core_tok, "short").unwrap();
    assert!(Config::load(&cfg).unwrap_err().contains("core"));

    std::fs::write(
        &cfg,
        raw.replace("component-token-0123456789abcdef0123", "short"),
    )
    .unwrap();
    assert!(Config::load(&cfg).unwrap_err().contains("token"));
}

#[test]
fn debug_hides_tokens() {
    let c = Config::parse(FULL).unwrap();
    let d = format!("{c:?}");
    assert!(!d.contains("component-token"), "{d}");
    assert!(!d.contains("pw"), "{d}");
}

#[test]
fn core_ca_file_is_optional() {
    assert!(Config::parse(FULL).unwrap().core.ca_file.is_none());
    let with = FULL.replace(
        "[core]\n",
        "[core]\nca_file = \"/usr/local/etc/rustmad/home.crt\"\n",
    );
    let c = Config::parse(&with).unwrap();
    assert_eq!(
        c.core.ca_file.unwrap().to_str(),
        Some("/usr/local/etc/rustmad/home.crt")
    );
}

#[test]
fn serial_transport_needs_serial_path() {
    let raw = FULL.replace("transport = \"http\"", "transport = \"serial\"");
    let e = Config::parse(&raw).unwrap_err();
    assert!(e.contains("node.serial_path"), "{e}");
    let ok = raw.replace(
        "http_url = \"http://meshtastic.local\"",
        "serial_path = \"/dev/cuaU0\"",
    );
    let c = Config::parse(&ok).unwrap();
    assert_eq!(c.node.transport, TransportKind::Serial);
    assert_eq!(c.node.serial_path.unwrap().to_str(), Some("/dev/cuaU0"));
}
