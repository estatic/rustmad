//! `rustmad.toml` for Docker Compose and local services.

use crate::answers::{Answers, IndexChoice, Mode};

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

fn prev_index(previous: Option<&str>) -> Option<IndexChoice> {
    let v: toml::Value = toml::from_str(previous?).ok()?;
    IndexChoice::parse(v.get("index")?.get("backend")?.as_str()?).ok()
}

/// The previous config has another `[index] backend` than the answer: `(from, to)`.
/// The written config keeps `from`; `migrate-index` switches after its quality gate.
pub fn index_change(a: &Answers, previous: Option<&str>) -> Option<(IndexChoice, IndexChoice)> {
    let from = prev_index(previous)?;
    (from != a.index).then_some((from, a.index))
}

/// Commands that move the index from `from` to `to` (shown, not run: a migration of
/// millions of points takes hours to days).
pub fn index_steps(a: &Answers, from: IndexChoice, to: IndexChoice) -> Vec<String> {
    let dir = match (from, to) {
        (IndexChoice::Qdrant, IndexChoice::Disk) => "--from-qdrant",
        (IndexChoice::Disk, IndexChoice::Qdrant) => "--to-qdrant",
        _ => return Vec::new(),
    };
    let cfg = a.dir.join("rustmad.toml").display().to_string();
    let mut v = Vec::new();
    match a.mode {
        Mode::Docker => {
            if to == IndexChoice::Qdrant {
                v.push("docker compose up -d qdrant".to_string());
                // The core holds the disk index open (one process per redb database).
                v.push("docker compose stop core".to_string());
            }
            v.push(format!(
                "docker compose run --rm core rustmad-core migrate-index {dir} /usr/local/etc/rustmad/rustmad.toml"
            ));
            v.push(format!(
                "{cfg}: [index] backend = \"{}\" (the container mounts it read-only)",
                to.as_str()
            ));
            v.push("docker compose up -d".to_string());
        }
        _ => {
            if to == IndexChoice::Qdrant {
                v.push("stop the rustmad core service".to_string());
            }
            v.push(format!("rustmad-core migrate-index {dir} --switch {cfg}"));
            v.push("start (or restart) the rustmad core service".to_string());
        }
    }
    v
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
    // The config needs qdrant_url also with the disk index (unused then).
    let qdrant = match (a.index, a.mode) {
        (IndexChoice::Qdrant, Mode::Docker) => "http://qdrant:6333".to_string(),
        (IndexChoice::Qdrant, _) => a
            .qdrant_url
            .clone()
            .unwrap_or_else(|| crate::answers::DEFAULT_QDRANT_URL.into()),
        _ => crate::answers::DEFAULT_QDRANT_URL.into(),
    };
    out.push_str(&format!("qdrant_url = {}\n", q(&qdrant)));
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
    // A change of the index keeps the old backend until the migration switches it.
    let backend = prev_index(previous).unwrap_or(a.index);
    out.push_str(&format!("[index]\nbackend = {}\n", q(backend.as_str())));
    out.push_str(&format!("dir = {}\n", q(&format!("{data}/index"))));
    if a.has("mesh") {
        out.push_str(&format!(
            "\n[mesh]\ntoken_file = {}\n",
            q(&crate::components::mesh_core_token_path(a))
        ));
    }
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
