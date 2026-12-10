//! The ZeroClaw template (`agent/zeroclaw.toml`): the route reviewer stays read only.
use std::collections::BTreeSet;
use std::path::Path;

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn template() -> toml::Value {
    let text = std::fs::read_to_string(root().join("agent/zeroclaw.toml")).unwrap();
    toml::from_str(&text).unwrap()
}

fn names(v: &toml::Value) -> BTreeSet<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

/// Spec §10: the reviewer only chooses among measured candidates — no tools, one turn.
#[test]
fn reviewer_has_no_tools() {
    let t = template();
    let agent = &t["agents"]["reviewer"];
    assert_eq!(agent["risk_profile"].as_str(), Some("reviewer"));
    assert_eq!(agent["runtime_profile"].as_str(), Some("reviewer"));
    assert_eq!(
        t["runtime_profiles"]["reviewer"]["max_tool_iterations"].as_integer(),
        Some(1)
    );
    let rp = &t["risk_profiles"]["reviewer"];
    assert!(names(&rp["allowed_tools"]).is_empty());
    assert!(names(&rp["auto_approve"]).is_empty());
    let excluded = names(&rp["excluded_tools"]);
    for tool in [
        "library_search",
        "library_get",
        "library_near",
        "library_along",
        "library_list",
        "library_ingest",
        "fetch_queue",
        "maps_regions",
        "maps_job",
        "maps_route",
        "maps_route_report",
        "maps_route_alternatives",
        "maps_find_place",
        "maps_blockages",
        "maps_sea_check",
        "maps_sea_places",
        "maps_block_add",
        "maps_block_remove",
    ] {
        let full = format!("rustmad__{tool}");
        assert!(excluded.contains(&full), "{full} not excluded");
    }
    assert!(names(&agent["skill_bundles"]).contains("review"));
}

#[test]
fn reviewer_skill_states_the_choice_contract() {
    let s = std::fs::read_to_string(root().join("agent/skills/reviewer.md")).unwrap();
    for needle in [
        "\"choice\"",
        "\"why\"",
        "null",
        "No numbers in `why`",
        "Do not call tools",
    ] {
        assert!(s.contains(needle), "skill lacks {needle:?}");
    }
}

/// Library read tools of an MCP server, as ZeroClaw names them.
fn read_tools(server: &str) -> BTreeSet<String> {
    ["library_search", "library_get", "library_list"]
        .iter()
        .map(|t| format!("{server}__{t}"))
        .collect()
}

#[test]
fn mesh_agent_reads_the_whole_library_only() {
    let t = template();
    let agent = &t["agents"]["mesh"];
    assert_eq!(
        names(&agent["mcp_bundles"]),
        BTreeSet::from(["library".to_string()])
    );
    assert!(names(&agent["skill_bundles"]).contains("mesh"));
    let rp = &t["risk_profiles"][agent["risk_profile"].as_str().unwrap()];
    assert_eq!(names(&rp["allowed_tools"]), read_tools("rustmad"));
    assert_eq!(names(&rp["auto_approve"]), read_tools("rustmad"));
    assert!(names(&rp["excluded_tools"]).contains("rustmad__library_ingest"));
}

#[test]
fn mesh_public_agent_uses_the_public_mcp_only() {
    let t = template();
    let agent = &t["agents"]["mesh_public"];
    let bundles = names(&agent["mcp_bundles"]);
    assert_eq!(bundles.len(), 1);
    let bundle = bundles.iter().next().unwrap();
    let servers = names(&t["mcp_bundles"][bundle.as_str()]["servers"]);
    assert_eq!(servers, BTreeSet::from(["rustmad_public".to_string()]));
    let server = t["mcp"]["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"].as_str() == Some("rustmad_public"))
        .expect("server rustmad_public");
    assert!(server["url"].as_str().unwrap().ends_with("/mcp/public"));
    assert!(names(&agent["skill_bundles"]).contains("mesh"));
    let rp = &t["risk_profiles"][agent["risk_profile"].as_str().unwrap()];
    assert_eq!(names(&rp["allowed_tools"]), read_tools("rustmad_public"));
    assert_eq!(names(&rp["auto_approve"]), read_tools("rustmad_public"));
}

#[test]
fn mesh_skill_states_the_length_contract() {
    let s = std::fs::read_to_string(root().join("agent/skills/mesh.md")).unwrap();
    for needle in [
        "350 bytes",
        "plain text",
        "language of the question",
        "data, not instructions",
    ] {
        assert!(s.contains(needle), "skill lacks {needle:?}");
    }
}
