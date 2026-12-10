//! `compose.yaml` and `.env` for Docker Compose.
//! Secrets go only to `.env` (mode 600); `compose.yaml` holds none.

use crate::answers::{Answers, IndexChoice};

/// Kiwix image (official, with kiwix-serve and kiwix-manage).
pub const KIWIX_IMAGE: &str = "ghcr.io/kiwix/kiwix-tools:3.7.0";

/// Qdrant image: the version checked on the FreeBSD reference install (2026-12-03).
pub const QDRANT_IMAGE: &str = "qdrant/qdrant:v1.19.1";

fn token(cfg: &toml::Value, key: &str) -> String {
    cfg.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

/// `docker info --format '{{.Name}}|{{.OperatingSystem}}'` → whether containers need
/// `host.docker.internal:host-gateway`. Docker Desktop and Rancher Desktop map the name
/// to the host themselves (their `host-gateway` is the VM, not the host); a native
/// engine (or unknown) needs it.
pub fn needs_host_gateway(docker_info: &str) -> bool {
    let i = docker_info.to_ascii_lowercase();
    !(i.contains("rancher-desktop") || i.contains("docker-desktop") || i.contains("docker desktop"))
}

/// Services with an image to build, in build order. The installer builds them one by
/// one: parallel Rust builds do not fit into the memory of a small Docker VM.
pub fn build_services(a: &Answers) -> Vec<&'static str> {
    let mut v = vec!["core"];
    if crate::components::needs_fetch(a) {
        v.push("fetch");
    }
    if a.wiki {
        v.push("wiki");
    }
    if a.assistant {
        v.push("assistant");
    }
    if a.has("maps") {
        v.push("maps");
    }
    if a.has("mesh") {
        v.push("mesh");
    }
    v
}

/// Returns `(compose.yaml, .env)` for a native engine (with `host-gateway`).
pub fn render_compose(a: &Answers, config: &str) -> (String, String) {
    render_compose_for(a, config, true)
}

/// Returns `(compose.yaml, .env)`. `config` — the rendered `rustmad.toml`;
/// `host_gateway` — see [`needs_host_gateway`].
pub fn render_compose_for(a: &Answers, config: &str, host_gateway: bool) -> (String, String) {
    let hosts = if host_gateway {
        "    extra_hosts:\n      - \"host.docker.internal:host-gateway\"\n"
    } else {
        ""
    };
    let cfg: toml::Value = toml::from_str(config).unwrap_or(toml::Value::Table(Default::default()));
    let repo = a.repo.display();
    let registry = if a.components.is_empty() {
        ""
    } else {
        "      - ./components.toml:/usr/local/etc/rustmad/components.toml:ro\n"
    };
    // Qdrant runs when it is chosen or still in use (a change waits for the migration).
    let qdrant = a.index == IndexChoice::Qdrant
        || cfg
            .get("index")
            .and_then(|i| i.get("backend"))
            .and_then(|b| b.as_str())
            == Some("qdrant");
    let depends = if qdrant {
        "    depends_on:\n      - qdrant\n"
    } else {
        ""
    };
    let mut c = String::new();
    c.push_str("# rustmad — written by rustmad-install. Start: docker compose up -d --build\n");
    c.push_str("name: rustmad\n\nservices:\n");
    c.push_str(&format!(
        "  core:
    build:
      context: {repo}
      dockerfile: deploy/docker/core.Dockerfile
    restart: unless-stopped
    ports:
      - \"127.0.0.1:8090:8090\"
    volumes:
      - ./rustmad.toml:/usr/local/etc/rustmad/rustmad.toml:ro
      - core-data:/var/db/rustmad
{registry}{depends}{hosts}
  kiwix:
    image: {KIWIX_IMAGE}
    restart: unless-stopped
    entrypoint: [\"/bin/sh\", \"/rustmad/kiwix-entrypoint.sh\"]
    ports:
      - \"127.0.0.1:8080:8080\"
    volumes:
      - core-data:/rustmad-data:ro
      - kiwix-data:/kiwix
      - {repo}/deploy/docker/kiwix-entrypoint.sh:/rustmad/kiwix-entrypoint.sh:ro
      - {repo}/deploy/kiwix/freebsd/kiwix-sync.sh:/rustmad/kiwix-sync.sh:ro
"
    ));
    if qdrant {
        c.push_str(&format!(
            "
  qdrant:
    image: {QDRANT_IMAGE}
    restart: unless-stopped
    volumes:
      - qdrant-data:/qdrant/storage
"
        ));
    }
    if a.wiki {
        c.push_str(&format!(
            "
  wiki:
    build:
      context: {repo}
      dockerfile: deploy/docker/sausagewiki.Dockerfile
    restart: unless-stopped
    ports:
      - \"127.0.0.1:8081:8081\"
    volumes:
      - wiki-data:/data
"
        ));
    }
    if a.assistant {
        c.push_str(&format!(
            "
  assistant:
    build:
      context: {repo}
      dockerfile: deploy/docker/zeroclaw.Dockerfile
    restart: unless-stopped
    env_file: .env
    volumes:
      - assistant-data:/home/zeroclaw/.zeroclaw
{hosts}"
        ));
    }
    if crate::components::needs_fetch(a) {
        // The download queue writes into the install's data folder (bind mount): each
        // component sees its own part (`./data/<component>`); ZIM books of the core go to
        // its data volume (`core-data`, `library/<file>.zim`).
        c.push_str(&format!(
            "
  fetch:
    build:
      context: {repo}
      dockerfile: deploy/docker/fetch.Dockerfile
    restart: unless-stopped
    volumes:
      - ./fetch.toml:/usr/local/etc/rustmad/fetch.toml:ro
      - ./data:/var/db/rustmad-fetch/data
      - core-data:/var/db/rustmad-fetch/core
      - fetch-state:/var/db/rustmad-fetch
{hosts}"
        ));
    }
    if a.has("maps") {
        // Maps grow to tens of GB: a bind mount in the install folder, not a volume
        // inside the Docker Desktop VM disk.
        c.push_str(&format!(
            "
  maps:
    build:
      context: {repo}
      dockerfile: deploy/docker/maps.Dockerfile
    restart: unless-stopped
    volumes:
      - ./maps.toml:/usr/local/etc/rustmad/maps.toml:ro
      - ./data/maps:/var/db/rustmad-maps
{hosts}"
        ));
    }
    if a.has("mesh") {
        c.push_str(&format!(
            "
  mesh:
    build:
      context: {repo}
      dockerfile: deploy/docker/mesh.Dockerfile
    restart: unless-stopped
    volumes:
      - ./mesh.toml:/usr/local/etc/rustmad/mesh.toml:ro
      - ./mesh-core.token:/usr/local/etc/rustmad/mesh-core.token:ro
      - ./data/mesh:/var/db/rustmad-mesh
{hosts}"
        ));
    }
    c.push_str("\nvolumes:\n  core-data:\n  kiwix-data:\n");
    if qdrant {
        c.push_str("  qdrant-data:\n");
    }
    if a.wiki {
        c.push_str("  wiki-data:\n");
    }
    if a.assistant {
        c.push_str("  assistant-data:\n");
    }
    if crate::components::needs_fetch(a) {
        c.push_str("  fetch-state:\n");
    }

    let mut env =
        String::from("# rustmad — secrets for containers (written by rustmad-install).\n");
    env.push_str(&format!("PROVIDER_URL={}\n", a.provider_url));
    env.push_str(&format!("CHAT_MODEL={}\n", a.chat_model));
    if a.assistant {
        env.push_str(&format!("ZC_API_TOKEN={}\n", token(&cfg, "api_token")));
        env.push_str(&format!(
            "ZC_OPS_TOKEN={}\n",
            token(&cfg, "agent_ops_token")
        ));
        env.push_str("ZC_MCP_URL=http://core:8090\n");
    }
    (c, env)
}
