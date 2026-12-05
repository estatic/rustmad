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

#[test]
fn reviewer_agent_is_read_only() {
    let t = template();
    let agent = &t["agents"]["reviewer"];
    assert_eq!(agent["risk_profile"].as_str(), Some("reviewer"));
    let rp = &t["risk_profiles"]["reviewer"];
    let allowed = names(&rp["allowed_tools"]);
    let expected: BTreeSet<String> = [
        "rustmad__maps_route_report",
        "rustmad__maps_find_place",
        "rustmad__maps_blockages",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(allowed, expected);
    assert_eq!(names(&rp["auto_approve"]), allowed);
    for t in &allowed {
        for bad in ["block_add", "block_remove", "ingest", "ops_"] {
            assert!(!t.contains(bad), "{t}");
        }
    }
    let excluded = names(&rp["excluded_tools"]);
    for t in [
        "rustmad__maps_route",
        "rustmad__maps_block_add",
        "rustmad__maps_block_remove",
        "rustmad__library_ingest",
    ] {
        assert!(excluded.contains(t), "{t} not excluded");
    }
    assert!(names(&agent["skill_bundles"]).contains("review"));
    assert!(t["skill_bundles"].get("review").is_some());
}

#[test]
fn reviewer_skill_states_the_json_contract() {
    let s = std::fs::read_to_string(root().join("agent/skills/reviewer.md")).unwrap();
    for needle in [
        "\"points\"",
        "\"settings\"",
        "\"why\"",
        "[lon, lat]",
        "maps_route_report",
    ] {
        assert!(s.contains(needle), "skill lacks {needle}");
    }
}

#[test]
fn reviewer_skill_states_safety_rules() {
    let s = std::fs::read_to_string(root().join("agent/skills/reviewer.md")).unwrap();
    for needle in [
        "Keep every point of the user",
        "Never set a level lower than the user's",
        "No numbers in `why`",
        "never place names",
    ] {
        assert!(s.contains(needle), "skill lacks {needle:?}");
    }
    assert!(
        !s.contains("41 → 18"),
        "the example must not teach numbers in why"
    );
}

/// Live finding (2026-12-05): `allowed_tools` does not hide MCP tools; a visible tool that
/// is not auto-approved stops the turn with an approval request. The reviewer must see
/// only its own tools: every other tool of the public `/mcp` is excluded.
#[test]
fn reviewer_hides_every_other_public_tool() {
    let t = template();
    let excluded = names(&t["risk_profiles"]["reviewer"]["excluded_tools"]);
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
        "maps_sea_check",
        "maps_sea_places",
    ] {
        let full = format!("rustmad__{tool}");
        assert!(excluded.contains(&full), "{full} not excluded");
    }
}

#[test]
fn reviewer_skill_limits_new_points() {
    let s = std::fs::read_to_string(root().join("agent/skills/reviewer.md")).unwrap();
    assert!(
        s.contains("At most 3 new points"),
        "skill lacks the point limit"
    );
    assert!(
        s.contains("only when the wish names a place"),
        "skill lacks the find_place rule"
    );
}
