//! Manifest of the mesh component (contract v1).

use rustmad_component::{EventSpec, Manifest, MenuItem, UiPaths, CONTRACT};

pub const ID: &str = "mesh";

pub fn manifest(base_url: &str) -> Manifest {
    let ev = |name: &str, description: &str| EventSpec {
        name: name.into(),
        description: description.into(),
    };
    Manifest {
        contract: CONTRACT,
        id: ID.into(),
        name: "Mesh BBS".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        base_url: base_url.into(),
        health: "/health".into(),
        menu: vec![MenuItem {
            label: "Mesh BBS".into(),
            path: "/".into(),
            key: Some('b'),
            order: 85,
        }],
        ui: Some(UiPaths {
            pages: "/ui".into(),
            r#static: "/static".into(),
        }),
        mcp: None,
        events: vec![
            ev("link", "Link to the node: up (node name) or down (reason)."),
            ev(
                "request",
                "A direct message was handled: node, outcome, packets (no text).",
            ),
        ],
        public: None,
    }
}
