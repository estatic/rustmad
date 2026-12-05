//! Manifest of the fetch component (contract v1).

use rustmad_component::{EventSpec, Manifest, McpPath, MenuItem, UiPaths, CONTRACT};

pub const ID: &str = "fetch";

pub fn manifest(base_url: &str) -> Manifest {
    let ev = |name: &str, description: &str| EventSpec {
        name: name.into(),
        description: description.into(),
    };
    Manifest {
        contract: CONTRACT,
        id: ID.into(),
        name: "Downloads".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        base_url: base_url.into(),
        health: "/health".into(),
        menu: vec![MenuItem {
            label: "Downloads".into(),
            path: "/".into(),
            key: Some('d'),
            order: 80,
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
                "The running task: bytes done/total, percent, ETA.",
            ),
            ev(
                "queue",
                "The queue changed: tasks waiting, the running one.",
            ),
        ],
        public: None,
    }
}
