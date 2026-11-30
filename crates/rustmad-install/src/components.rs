//! Components (contract v1): the core registry `components.toml` and `maps.toml`.
//! The installer does not create a broker: it uses the user's existing MQTT broker.

use crate::answers::{Answers, Mode};
use crate::config::new_token;

pub const MAPS_PORT: u16 = 8096;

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

/// `components.toml` for the core (mode 600). Tokens of the previous file are kept.
pub fn render_registry(a: &Answers, previous: Option<&str>) -> String {
    let mut out = String::from("# rustmad component registry — written by rustmad-install.\n");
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
