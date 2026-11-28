use rustmad_component::manifest::{
    is_component_id, parse, parse_topic, topic_event, topic_manifest, topic_status, Topic, CONTRACT,
};
use serde_json::{json, Value};

fn spec_example() -> Value {
    json!({
      "contract": 1,
      "id": "maps",
      "name": "Карты",
      "version": "0.1.0",
      "base_url": "http://10.10.0.170:8096",
      "health": "/health",
      "menu": [{ "label": "Карты", "path": "/", "key": "m", "order": 70 }],
      "ui": { "pages": "/ui", "static": "/static" },
      "mcp": { "path": "/mcp" },
      "events": [{ "name": "state", "description": "состояние загрузки карт" }],
      "public": "/public"
    })
}

fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

#[test]
fn parses_spec_example() {
    let m = parse(&bytes(&spec_example())).expect("spec example is valid");
    assert_eq!(CONTRACT, 1);
    assert_eq!(m.contract, 1);
    assert_eq!(m.id, "maps");
    assert_eq!(m.name, "Карты");
    assert_eq!(m.version, "0.1.0");
    assert_eq!(m.base_url, "http://10.10.0.170:8096");
    assert_eq!(m.health, "/health");
    assert_eq!(m.menu.len(), 1);
    assert_eq!(m.menu[0].label, "Карты");
    assert_eq!(m.menu[0].path, "/");
    assert_eq!(m.menu[0].key, Some('m'));
    assert_eq!(m.menu[0].order, 70);
    let ui = m.ui.as_ref().unwrap();
    assert_eq!(ui.pages, "/ui");
    assert_eq!(ui.r#static, "/static");
    assert_eq!(m.mcp.as_ref().unwrap().path, "/mcp");
    assert_eq!(m.events.len(), 1);
    assert_eq!(m.events[0].name, "state");
    assert_eq!(m.events[0].description, "состояние загрузки карт");
    assert_eq!(m.public.as_deref(), Some("/public"));
    // `static` keeps its JSON name on the way out.
    let out = serde_json::to_value(&m).unwrap();
    assert_eq!(out["ui"]["static"], "/static");
}

#[test]
fn minimal_manifest_has_defaults() {
    let v = json!({"contract":1,"id":"hello","name":"Hello","version":"1",
                   "base_url":"https://h.home","health":"/health"});
    let m = parse(&bytes(&v)).unwrap();
    assert!(m.menu.is_empty() && m.events.is_empty());
    assert!(m.ui.is_none() && m.mcp.is_none() && m.public.is_none());
}

#[test]
fn rejects_bad_manifests() {
    fn with(path: &str, val: Value) -> Value {
        let mut v = spec_example();
        let mut cur = &mut v;
        let parts: Vec<&str> = path.split('.').collect();
        for p in &parts[..parts.len() - 1] {
            cur = match p.parse::<usize>() {
                Ok(i) => &mut cur[i],
                Err(_) => &mut cur[*p],
            };
        }
        cur[parts[parts.len() - 1]] = val;
        v
    }
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("not json", b"{not json".to_vec()),
        ("too big", {
            let mut v = spec_example();
            v["pad"] = json!("x".repeat(65_536));
            bytes(&v)
        }),
        ("contract 2", bytes(&with("contract", json!(2)))),
        ("id upper", bytes(&with("id", json!("Maps")))),
        ("id digit first", bytes(&with("id", json!("1maps")))),
        ("id empty", bytes(&with("id", json!("")))),
        (
            "id 33 chars",
            bytes(&with("id", json!(format!("a{}", "b".repeat(32))))),
        ),
        ("id underscore", bytes(&with("id", json!("my_maps")))),
        ("base_url ftp", bytes(&with("base_url", json!("ftp://x")))),
        (
            "base_url bare",
            bytes(&with("base_url", json!("10.10.0.170:8096"))),
        ),
        ("health relative", bytes(&with("health", json!("health")))),
        ("menu path", bytes(&with("menu.0.path", json!("x")))),
        ("ui pages", bytes(&with("ui.pages", json!("ui")))),
        ("ui static", bytes(&with("ui.static", json!("static")))),
        ("mcp path", bytes(&with("mcp.path", json!("mcp")))),
        ("public", bytes(&with("public", json!("public")))),
        ("label empty", bytes(&with("menu.0.label", json!("")))),
        (
            "label 41",
            bytes(&with("menu.0.label", json!("я".repeat(41)))),
        ),
        ("missing id", {
            let mut v = spec_example();
            v.as_object_mut().unwrap().remove("id");
            bytes(&v)
        }),
    ];
    for (name, raw) in cases {
        let err = parse(&raw)
            .err()
            .unwrap_or_else(|| panic!("{name}: must be rejected"));
        assert!(!err.to_string().is_empty(), "{name}: error text");
    }
    let err = parse(&bytes(&with("contract", json!(2)))).unwrap_err();
    assert!(err.to_string().contains("contract"), "{err}");
    // Label of exactly 40 characters is fine.
    assert!(parse(&bytes(&with("menu.0.label", json!("я".repeat(40))))).is_ok());
}

#[test]
fn ignores_unknown_fields() {
    let mut v = spec_example();
    v["future"] = json!({"x": 1});
    v["menu"][0]["icon"] = json!("map");
    let m = parse(&bytes(&v)).unwrap();
    assert_eq!(m.id, "maps");
}

#[test]
fn component_id_rule() {
    assert!(is_component_id("a"));
    assert!(is_component_id("maps-2"));
    assert!(is_component_id(&format!("a{}", "b".repeat(31))));
    assert!(!is_component_id(&format!("a{}", "b".repeat(32))));
    assert!(!is_component_id(""));
    assert!(!is_component_id("-a"));
    assert!(!is_component_id("Ab"));
    assert!(!is_component_id("a/b"));
}

#[test]
fn topics_roundtrip() {
    assert_eq!(topic_manifest("maps"), "rustmad/components/maps/manifest");
    assert_eq!(topic_status("maps"), "rustmad/components/maps/status");
    assert_eq!(topic_event("maps", "state"), "rustmad/maps/events/state");
    assert_eq!(
        parse_topic(&topic_event("maps", "state")),
        Some(Topic::Event {
            id: "maps".into(),
            name: "state".into()
        })
    );
    assert_eq!(
        parse_topic(&topic_manifest("maps")),
        Some(Topic::Manifest("maps".into()))
    );
    assert_eq!(
        parse_topic(&topic_status("maps")),
        Some(Topic::Status("maps".into()))
    );
    assert_eq!(parse_topic("rustmad/other/x"), None);
    assert_eq!(parse_topic("rustmad/components/BAD/manifest"), None);
    assert_eq!(parse_topic("rustmad/components/maps/other"), None);
    assert_eq!(parse_topic("rustmad/maps/events/"), None);
    assert_eq!(parse_topic("rustmad/maps/events/a/b"), None);
    assert_eq!(parse_topic("homeassistant/components/maps/manifest"), None);
}

/// Пример манифеста из `docs/component-contract.md` (между метками `<!-- manifest-example -->`)
/// разбирается и проходит проверку: документ не расходится с кодом.
#[test]
fn doc_example_parses() {
    let doc = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/component-contract.md"
    ))
    .expect("docs/component-contract.md");
    let mark = "<!-- manifest-example -->";
    let mut parts = doc.split(mark);
    let block = parts.nth(1).expect("example between marks");
    assert!(parts.next().is_some(), "closing mark");
    let json = block
        .split("```json")
        .nth(1)
        .and_then(|b| b.split("```").next())
        .expect("```json block");
    let m = rustmad_component::parse(json.as_bytes()).expect("doc example is a valid manifest");
    assert_eq!(m.id, "hello");
    assert_eq!(m.menu[0].key, Some('h'));
    assert!(m.mcp.is_some() && m.ui.is_some() && m.public.is_some());
    assert_eq!(m.events[0].name, "tick");
}
