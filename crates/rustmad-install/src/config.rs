//! `rustmad.toml` for Docker Compose and local services.

use crate::answers::{Answers, Mode};

/// 64 hex characters from two random UUIDs.
pub fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn kept(previous: Option<&toml::Value>, key: &str) -> String {
    previous
        .and_then(|p| p.get(key))
        .and_then(|v| v.as_str())
        .filter(|t| t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
        .unwrap_or_else(new_token)
}

fn q(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// Paths of data inside the core: fixed in the container, under the install
/// folder for local services.
pub fn data_dir(a: &Answers) -> String {
    match a.mode {
        Mode::Docker => "/var/db/rustmad".into(),
        _ => a.dir.join("data").display().to_string(),
    }
}

/// Renders `rustmad.toml`. `previous` — the current file: its tokens are kept.
pub fn render_config(a: &Answers, previous: Option<&str>) -> String {
    render_config_with(a, previous, None)
}

/// Like [`render_config`], with the MQTT password (none — keep the previous one).
pub fn render_config_with(
    a: &Answers,
    previous: Option<&str>,
    mqtt_password: Option<&str>,
) -> String {
    let prev: Option<toml::Value> = previous.and_then(|p| toml::from_str(p).ok());
    let prev = prev.as_ref();
    let (host, listen, hosts) = match a.mode {
        Mode::Docker => (
            [
                "http://kiwix:8080",
                "http://wiki:8081",
                "http://assistant:42617",
            ],
            "0.0.0.0:8090",
            r#"["localhost", "127.0.0.1"]"#,
        ),
        _ => (
            [
                "http://localhost:8080",
                "http://localhost:8081",
                "http://localhost:42617",
            ],
            "127.0.0.1:8090",
            r#"["localhost", "127.0.0.1"]"#,
        ),
    };
    let data = data_dir(a);
    let mut out = String::new();
    out.push_str("# rustmad-core — written by rustmad-install.\n");
    out.push_str(&format!("listen = {}\n", q(listen)));
    out.push_str(&format!("allowed_hosts = {hosts}\n"));
    for k in ["api_token", "ops_token", "agent_ops_token"] {
        out.push_str(&format!("{k} = {}\n", q(&kept(prev, k))));
    }
    out.push_str(&format!(
        "library_dir = {}\n\n",
        q(&format!("{data}/library"))
    ));
    // The disk index is used; qdrant_url is required by the config but unused.
    out.push_str("qdrant_url = \"http://localhost:6333\"\n");
    out.push_str(&format!("kiwix_url = {}\n", q(host[0])));
    if a.wiki {
        out.push_str(&format!("wiki_url = {}\n", q(host[1])));
    }
    if a.assistant {
        out.push_str(&format!("zeroclaw_url = {}\n", q(host[2])));
    }
    out.push_str(&format!("embed_model = {}\n", q(&a.embed_model)));
    if a.mode == Mode::Local && !a.components.is_empty() {
        out.push_str(&format!(
            "components_file = {}\n",
            q(&a.dir.join("components.toml").display().to_string())
        ));
        out.push_str(&format!(
            "components_cache = {}\n",
            q(&format!("{data}/components.json"))
        ));
    }
    out.push('\n');
    out.push_str("[provider]\n");
    out.push_str(&format!("base_url = {}\n", q(&a.provider_url)));
    out.push_str(&format!("model = {}\n\n", q(&a.chat_model)));
    out.push_str("[ui]\n");
    out.push_str(&format!("lang = {}\n", q(&a.lang)));
    let themes = match a.mode {
        Mode::Docker => "/usr/local/share/rustmad/themes".to_string(),
        _ => a.repo.join("themes").display().to_string(),
    };
    out.push_str(&format!("themes_dir = {}\n\n", q(&themes)));
    out.push_str("[index]\nbackend = \"disk\"\n");
    out.push_str(&format!("dir = {}\n", q(&format!("{data}/index"))));
    if let Some(m) = &a.mqtt {
        let password = mqtt_password.map(str::to_string).unwrap_or_else(|| {
            prev.and_then(|p| p.get("mqtt"))
                .and_then(|m| m.get("password"))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string()
        });
        out.push_str("\n[mqtt]\n");
        out.push_str(&format!(
            "host = {}\n",
            q(&crate::components::broker_host(a, &m.host))
        ));
        out.push_str(&format!("port = {}\n", m.port));
        out.push_str(&format!("user = {}\n", q(&m.user)));
        out.push_str(&format!("password = {}\n", q(&password)));
        // A unique client id per install: the broker drops an older session with the same id.
        let client_id = prev
            .and_then(|p| p.get("mqtt"))
            .and_then(|m| m.get("client_id"))
            .and_then(|v| v.as_str())
            .filter(|c| c.starts_with("rustmad-core-"))
            .map(str::to_string)
            .unwrap_or_else(|| format!("rustmad-core-{}", &new_token()[..12]));
        out.push_str(&format!("client_id = {}\n", q(&client_id)));
    }
    out
}
