//! Manifest of the maps component (contract v1).

use rustmad_component::{EventSpec, Manifest, McpPath, MenuItem, UiPaths, CONTRACT};

pub const ID: &str = "maps";

pub fn manifest(base_url: &str) -> Manifest {
    let ev = |name: &str, description: &str| EventSpec {
        name: name.into(),
        description: description.into(),
    };
    Manifest {
        contract: CONTRACT,
        id: ID.into(),
        name: "Maps".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        base_url: base_url.into(),
        health: "/health".into(),
        menu: vec![MenuItem {
            label: "Maps".into(),
            path: "/".into(),
            key: Some('m'),
            order: 10,
        }],
        ui: Some(UiPaths {
            pages: "/ui".into(),
            r#static: "/static".into(),
        }),
        mcp: Some(McpPath {
            path: "/mcp".into(),
        }),
        events: vec![
            ev(
                "progress",
                "Download progress: regions, bytes, percent, ETA.",
            ),
            ev("done", "Download finished."),
            ev("failed", "Download failed, with the reason."),
        ],
        public: Some("/public".into()),
    }
}
