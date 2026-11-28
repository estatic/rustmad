use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::Config;
use serde_json::json;
use std::path::PathBuf;

const TOKEN_MAPS: &str = "maps-secret-token-0123456789abcdef";
const TOKEN_HELLO: &str = "hello-secret-token-0123456789abcdef";

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-registry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_file(d: &std::path::Path) -> PathBuf {
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!(
            r#"
[[component]]
id = "maps"
base_url = "http://10.10.0.170:8096"
token = "{TOKEN_MAPS}"

[[component]]
id = "hello"
base_url = "http://127.0.0.1:9000"
token = "{TOKEN_HELLO}"
"#
        ),
    )
    .unwrap();
    f
}

fn manifest(id: &str, base_url: &str, order: i32) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "contract": 1, "id": id, "name": id, "version": "0.1.0",
        "base_url": base_url, "health": "/health",
        "menu": [{"label": id, "path": "/", "order": order}]
    }))
    .unwrap()
}

fn setup(name: &str) -> (PathBuf, Registry) {
    let d = dir(name);
    let f = write_file(&d);
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    (d, r)
}

#[test]
fn load_lists_entries_without_manifest() {
    let (_d, r) = setup("load");
    let l = r.list();
    assert_eq!(l.len(), 2);
    assert!(l
        .iter()
        .all(|e| e.manifest.is_none() && e.status == Status::Unknown));
    let maps = r.get("maps").unwrap();
    assert_eq!(maps.base_url, "http://10.10.0.170:8096");
    assert_eq!(maps.token, TOKEN_MAPS);
    assert!(r.get("nope").is_none());
}

#[test]
fn accepts_known_manifest_and_reports_change() {
    let (_d, r) = setup("accept");
    let raw = manifest("maps", "http://10.10.0.170:8096", 70);
    assert_eq!(r.accept_manifest("maps", &raw), Ok(true));
    assert_eq!(
        r.accept_manifest("maps", &raw),
        Ok(false),
        "same manifest: no change"
    );
    assert_eq!(r.get("maps").unwrap().manifest.unwrap().id, "maps");
}

#[test]
fn unknown_id_rejected() {
    let d = dir("unknown");
    let f = d.join("components.toml");
    std::fs::write(&f, "").unwrap();
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    let raw = manifest("maps", "http://10.10.0.170:8096", 70);
    assert!(r.accept_manifest("maps", &raw).is_err());
    assert!(r.list().is_empty());
}

#[test]
fn manifest_id_must_match_topic_id() {
    let (_d, r) = setup("topic-id");
    let raw = manifest("hello", "http://127.0.0.1:9000", 1);
    assert!(r.accept_manifest("maps", &raw).is_err());
    assert!(r.get("maps").unwrap().manifest.is_none());
    assert!(r.get("hello").unwrap().manifest.is_none());
}

#[test]
fn base_url_must_match() {
    let (_d, r) = setup("base-url");
    let raw = manifest("maps", "http://10.0.0.66:8096", 70);
    let err = r.accept_manifest("maps", &raw).unwrap_err();
    assert!(err.contains("base_url"), "{err}");
    assert!(r.get("maps").unwrap().manifest.is_none());
    // Trailing slash is the same address.
    let raw = manifest("maps", "http://10.10.0.170:8096/", 70);
    assert_eq!(r.accept_manifest("maps", &raw), Ok(true));
}

#[test]
fn garbage_keeps_previous_manifest() {
    let (_d, r) = setup("garbage");
    let good = manifest("maps", "http://10.10.0.170:8096", 70);
    r.accept_manifest("maps", &good).unwrap();
    for bad in [
        b"{not json".to_vec(),
        serde_json::to_vec(&json!({"contract": 2, "id": "maps"})).unwrap(),
        vec![b' '; 70_000],
    ] {
        assert!(r.accept_manifest("maps", &bad).is_err());
        assert_eq!(r.get("maps").unwrap().manifest.unwrap().version, "0.1.0");
    }
}

#[test]
fn status_and_clear() {
    let (_d, r) = setup("status");
    r.accept_manifest("maps", &manifest("maps", "http://10.10.0.170:8096", 70))
        .unwrap();
    r.set_status("maps", Status::Online);
    assert_eq!(r.get("maps").unwrap().status, Status::Online);
    r.set_status("nope", Status::Online); // unknown id: no panic, no entry
    assert!(r.get("nope").is_none());
    r.clear("maps");
    let e = r.get("maps").unwrap();
    assert!(e.manifest.is_none());
    assert_eq!(e.token, TOKEN_MAPS, "entry from the file stays");
}

#[test]
fn list_sorted_by_menu_order_then_id() {
    let (_d, r) = setup("order");
    r.accept_manifest("maps", &manifest("maps", "http://10.10.0.170:8096", 70))
        .unwrap();
    r.accept_manifest("hello", &manifest("hello", "http://127.0.0.1:9000", 5))
        .unwrap();
    let ids: Vec<String> = r.list().into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["hello", "maps"]);
    // Equal order → by id.
    r.accept_manifest("hello", &manifest("hello", "http://127.0.0.1:9000", 70))
        .unwrap();
    let ids: Vec<String> = r.list().into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["hello", "maps"]);
}

#[test]
fn cache_restores_manifests_without_tokens() {
    let (d, r) = setup("cache");
    r.accept_manifest("maps", &manifest("maps", "http://10.10.0.170:8096", 70))
        .unwrap();
    r.set_status("maps", Status::Online);
    r.save_cache().unwrap();
    let text = std::fs::read_to_string(d.join("components.json")).unwrap();
    assert!(
        !text.contains(TOKEN_MAPS) && !text.contains(TOKEN_HELLO),
        "{text}"
    );
    assert!(!d.join("components.json.tmp").exists());

    let r2 = Registry::load(&d.join("components.toml"), &d.join("components.json")).unwrap();
    let e = r2.get("maps").unwrap();
    assert_eq!(e.manifest.unwrap().id, "maps");
    assert_eq!(e.status, Status::Unknown);
    assert!(r2.get("hello").unwrap().manifest.is_none());
}

#[test]
fn cache_ignored_for_removed_or_moved_component() {
    let (d, r) = setup("cache-moved");
    r.accept_manifest("maps", &manifest("maps", "http://10.10.0.170:8096", 70))
        .unwrap();
    r.save_cache().unwrap();
    std::fs::write(
        d.join("components.toml"),
        format!("[[component]]\nid = \"maps\"\nbase_url = \"http://10.0.0.5:8096\"\ntoken = \"{TOKEN_MAPS}\"\n"),
    )
    .unwrap();
    let r2 = Registry::load(&d.join("components.toml"), &d.join("components.json")).unwrap();
    assert!(r2.get("maps").unwrap().manifest.is_none());
}

#[test]
fn broken_cache_is_ignored() {
    let d = dir("cache-broken");
    let f = write_file(&d);
    std::fs::write(d.join("components.json"), "{garbage").unwrap();
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    assert_eq!(r.list().len(), 2);
}

#[test]
fn missing_file_is_empty_registry() {
    let d = dir("missing");
    let r = Registry::load(&d.join("components.toml"), &d.join("components.json")).unwrap();
    assert!(r.list().is_empty());
}

#[test]
fn short_token_rejected_at_load() {
    let d = dir("short-token");
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        "[[component]]\nid = \"maps\"\nbase_url = \"http://h:1\"\ntoken = \"short\"\n",
    )
    .unwrap();
    let err = Registry::load(&f, &d.join("components.json"))
        .err()
        .expect("must fail");
    assert!(err.contains("token"), "{err}");
}

#[test]
fn bad_entries_rejected_at_load() {
    let d = dir("bad-entries");
    let f = d.join("components.toml");
    let t = TOKEN_MAPS;
    for body in [
        format!("[[component]]\nid = \"Maps\"\nbase_url = \"http://h:1\"\ntoken = \"{t}\"\n"),
        format!("[[component]]\nid = \"maps\"\nbase_url = \"ftp://h\"\ntoken = \"{t}\"\n"),
        format!(
            "[[component]]\nid = \"maps\"\nbase_url = \"http://h:1\"\ntoken = \"{t}\"\n\
             [[component]]\nid = \"maps\"\nbase_url = \"http://h:2\"\ntoken = \"{t}\"\n"
        ),
        "[[component]]\nid = \"maps\"\n".to_string(),
        "not toml [".to_string(),
    ] {
        std::fs::write(&f, &body).unwrap();
        assert!(
            Registry::load(&f, &d.join("components.json")).is_err(),
            "{body}"
        );
    }
}

fn base_toml() -> String {
    "qdrant_url = \"http://q:6333\"\nembed_model = \"m\"\n[provider]\nbase_url = \"http://p\"\nmodel = \"x\"\n"
        .to_string()
}

#[test]
fn config_component_defaults() {
    let cfg = Config::from_toml_str(&base_toml(), |_| None).unwrap();
    assert_eq!(
        cfg.components_file,
        PathBuf::from("/usr/local/etc/rustmad/components.toml")
    );
    assert_eq!(
        cfg.components_cache,
        PathBuf::from("/var/db/rustmad/components.json")
    );
    assert!(cfg.mqtt.is_none());
}

#[test]
fn config_mqtt_section_defaults() {
    let text = format!(
        "{}[mqtt]\nhost = \"mqtt.home\"\npassword = \"pw\"\n",
        base_toml()
    );
    let cfg = Config::from_toml_str(&text, |_| None).unwrap();
    let m = cfg.mqtt.unwrap();
    assert_eq!(m.host, "mqtt.home");
    assert_eq!(m.port, 1883);
    assert_eq!(m.user, "rustmad");
    assert_eq!(m.password, "pw");
    assert_eq!(m.client_id, "rustmad-core");
}
