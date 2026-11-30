use rustmad_maps::manifest::manifest;

#[test]
fn manifest_passes_contract_parser() {
    let m = manifest("http://10.10.0.190:8096");
    let raw = serde_json::to_vec(&m).unwrap();
    let parsed = rustmad_component::parse(&raw).unwrap();
    assert_eq!(parsed.id, "maps");
    assert_eq!(parsed.menu[0].key, Some('m'));
    assert_eq!(parsed.public.as_deref(), Some("/public"));
    assert_eq!(parsed.mcp.unwrap().path, "/mcp");
    let events: Vec<_> = parsed.events.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(events, ["progress", "done", "failed"]);
}
