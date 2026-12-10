//! Components (contract v1): the core registry `components.toml` and `maps.toml`.
//! The installer does not create a broker: it uses the user's existing MQTT broker.

use crate::answers::{Answers, Mode};
use crate::config::new_token;

pub const MAPS_PORT: u16 = 8096;
pub const FETCH_PORT: u16 = 8097;
pub const MESH_PORT: u16 = 8098;

/// The download queue (`fetch`) comes with any component that downloads (all but `mesh`);
/// it is not a user choice.
pub fn needs_fetch(a: &Answers) -> bool {
    a.components.iter().any(|c| c != "mesh")
}

/// Address of the mesh BBS for the core.
pub fn mesh_base_url(a: &Answers) -> String {
    match a.mode {
        Mode::Docker => format!("http://mesh:{MESH_PORT}"),
        _ => format!("http://127.0.0.1:{MESH_PORT}"),
    }
}

/// The token the mesh BBS shows the core on `/mesh/*` (file `mesh-core.token`).
/// A previous token of 32+ characters is kept.
pub fn mesh_core_token(previous: Option<&str>) -> String {
    previous
        .map(str::trim)
        .filter(|t| t.len() >= 32)
        .map(str::to_string)
        .unwrap_or_else(new_token)
}

/// Path of `mesh-core.token` as the core and the BBS see it.
pub fn mesh_core_token_path(a: &Answers) -> String {
    match a.mode {
        Mode::Docker => "/usr/local/etc/rustmad/mesh-core.token".into(),
        _ => a.dir.join("mesh-core.token").display().to_string(),
    }
}

/// Address of the fetch service for the core.
pub fn fetch_base_url(a: &Answers) -> String {
    match a.mode {
        Mode::Docker => format!("http://fetch:{FETCH_PORT}"),
        _ => format!("http://127.0.0.1:{FETCH_PORT}"),
    }
}

/// Broker host as seen by the services. In Docker, a broker on the host
/// (`localhost`) is reached through `host.docker.internal`.
pub fn broker_host(a: &Answers, host: &str) -> String {
    let local = matches!(host, "localhost" | "127.0.0.1" | "::1");
    if a.mode == Mode::Docker && local {
        "host.docker.internal".into()
    } else {
        host.into()
    }
}

/// Address of the maps service for the core.
pub fn maps_base_url(a: &Answers) -> String {
    match a.mode {
        Mode::Docker => format!("http://maps:{MAPS_PORT}"),
        _ => format!("http://127.0.0.1:{MAPS_PORT}"),
    }
}

fn q(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// Token of `id` in a registry text, if it is long enough.
fn token_of(registry: &str, id: &str) -> Option<String> {
    let doc: toml::Value = toml::from_str(registry).ok()?;
    doc.get("component")?
        .as_array()?
        .iter()
        .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(id))?
        .get("token")?
        .as_str()
        .filter(|t| t.len() >= 32)
        .map(str::to_string)
}

/// The maps token in a rendered registry.
pub fn maps_token(registry: &str) -> Option<String> {
    token_of(registry, "maps")
}

/// The mesh token in a rendered registry.
pub fn mesh_token(registry: &str) -> Option<String> {
    token_of(registry, "mesh")
}

/// The fetch token in a rendered registry.
pub fn fetch_token(registry: &str) -> Option<String> {
    token_of(registry, "fetch")
}

/// `components.toml` for the core (mode 600). Tokens of the previous file are kept.
pub fn render_registry(a: &Answers, previous: Option<&str>) -> String {
    let mut out = String::from("# rustmad component registry — written by rustmad-install.\n");
    if needs_fetch(a) {
        let token = previous
            .and_then(|p| token_of(p, "fetch"))
            .unwrap_or_else(new_token);
        out.push_str(&format!(
            "\n[[component]]\nid = \"fetch\"\nbase_url = {}\ntoken = {}\n",
            q(&fetch_base_url(a)),
            q(&token)
        ));
    }
    if a.has("maps") {
        let token = previous
            .and_then(|p| token_of(p, "maps"))
            .unwrap_or_else(new_token);
        out.push_str(&format!(
            "\n[[component]]\nid = \"maps\"\nbase_url = {}\ntoken = {}\n",
            q(&maps_base_url(a)),
            q(&token)
        ));
    }
    if a.has("mesh") {
        let token = previous
            .and_then(|p| token_of(p, "mesh"))
            .unwrap_or_else(new_token);
        out.push_str(&format!(
            "\n[[component]]\nid = \"mesh\"\nbase_url = {}\ntoken = {}\n",
            q(&mesh_base_url(a)),
            q(&token)
        ));
    }
    out
}

/// `mesh.toml` for the mesh BBS (mode 600). The node address is a placeholder:
/// the user sets `node.http_url` once.
pub fn render_mesh_toml(a: &Answers, token: &str, mqtt_password: &str) -> String {
    let (listen, state, core) = match a.mode {
        Mode::Docker => (
            format!("0.0.0.0:{MESH_PORT}"),
            "/var/db/rustmad-mesh".to_string(),
            "http://core:8090".to_string(),
        ),
        _ => (
            format!("127.0.0.1:{MESH_PORT}"),
            a.dir.join("data").join("mesh").display().to_string(),
            "http://127.0.0.1:8090".to_string(),
        ),
    };
    let mut out = String::from("# rustmad-mesh — written by rustmad-install.\n");
    out.push_str(&format!("listen = {}\n", q(&listen)));
    out.push_str(&format!("base_url = {}\n", q(&mesh_base_url(a))));
    out.push_str(&format!("token = {}\n", q(token)));
    out.push_str(&format!("state_dir = {}\n", q(&state)));
    out.push_str(&format!(
        "\n[core]\nurl = {}\ntoken_file = {}\n",
        q(&core),
        q(&mesh_core_token_path(a))
    ));
    out.push_str("\n# Set the address of your Meshtastic node (its HTTP API).\n");
    out.push_str("[node]\ntransport = \"http\"\nhttp_url = \"http://meshtastic.local\"\n");
    out.push_str(&mqtt_section(a, mqtt_password));
    out
}

fn mqtt_section(a: &Answers, mqtt_password: &str) -> String {
    let Some(m) = &a.mqtt else {
        return String::new();
    };
    format!(
        "\n[mqtt]\nhost = {}\nport = {}\nuser = {}\npassword = {}\n",
        q(&broker_host(a, &m.host)),
        m.port,
        q(&m.user),
        q(mqtt_password)
    )
}

/// `fetch.toml` for the download queue (mode 600). Its storage root is the install's data
/// folder: each component writes into `<root>/<component>/`.
pub fn render_fetch_toml(a: &Answers, token: &str, mqtt_password: &str) -> String {
    let (listen, root, state) = match a.mode {
        Mode::Docker => (
            format!("0.0.0.0:{FETCH_PORT}"),
            "/var/db/rustmad-fetch/data".to_string(),
            "/var/db/rustmad-fetch".to_string(),
        ),
        _ => (
            format!("127.0.0.1:{FETCH_PORT}"),
            a.dir.join("data").display().to_string(),
            a.dir.join("data").join(".fetch").display().to_string(),
        ),
    };
    let mut out = String::from("# rustmad-fetch — written by rustmad-install.\n");
    out.push_str(&format!("listen = {}\n", q(&listen)));
    out.push_str(&format!("base_url = {}\n", q(&fetch_base_url(a))));
    out.push_str(&format!("token = {}\n", q(token)));
    out.push_str(&format!("root = {}\n", q(&root)));
    out.push_str(&format!("state_dir = {}\n", q(&state)));
    out.push_str("curl = \"curl\"\n");
    // Only the installed components and the core (ZIM downloads) may ask: a requester
    // name is a folder under `root`.
    let mut req: Vec<String> = a.components.iter().map(|c| q(c)).collect();
    req.push(q("core"));
    out.push_str(&format!("requesters = [{}]\n", req.join(", ")));
    // The core section is the folder that holds the core library (`library/<file>.zim`).
    let core = match a.mode {
        Mode::Docker => "/var/db/rustmad-fetch/core".to_string(),
        _ => a.dir.join("data").display().to_string(),
    };
    out.push_str(&format!("\n[sections]\ncore = {}\n", q(&core)));
    out.push_str(&mqtt_section(a, mqtt_password));
    out
}

/// `maps.toml` for the maps service (mode 600).
pub fn render_maps_toml(a: &Answers, token: &str, mqtt_password: &str) -> String {
    let (listen, dir, versatiles) = match a.mode {
        Mode::Docker => (
            format!("0.0.0.0:{MAPS_PORT}"),
            "/var/db/rustmad-maps".to_string(),
            "/usr/local/bin/versatiles".to_string(),
        ),
        _ => (
            format!("127.0.0.1:{MAPS_PORT}"),
            a.dir.join("data").join("maps").display().to_string(),
            a.dir.join("bin").join("versatiles").display().to_string(),
        ),
    };
    let mut out = String::from("# rustmad-maps — written by rustmad-install.\n");
    out.push_str(&format!("listen = {}\n", q(&listen)));
    out.push_str(&format!("base_url = {}\n", q(&maps_base_url(a))));
    out.push_str(&format!("token = {}\n", q(token)));
    out.push_str(&format!("dir = {}\n", q(&dir)));
    out.push_str(&format!("versatiles = {}\n", q(&versatiles)));
    if let Some(m) = &a.mqtt {
        out.push_str("\n[mqtt]\n");
        out.push_str(&format!("host = {}\n", q(&broker_host(a, &m.host))));
        out.push_str(&format!("port = {}\n", m.port));
        out.push_str(&format!("user = {}\n", q(&m.user)));
        out.push_str(&format!("password = {}\n", q(mqtt_password)));
    }
    out
}
