#![allow(dead_code)]
pub mod fake_core;
pub mod fake_maps;
pub mod fake_wiki;
use rustmad_sync::config::Config;
use rustmad_sync::AppState;
use std::sync::Arc;

pub const TOKEN: &str = "sync-secret-token-0123456789abcdef";

pub struct Node {
    pub base: String,
    pub state: Arc<AppState>,
    pub dir: tempfile::TempDir,
}

pub async fn serve(name: &str) -> Node {
    serve_with(name, "").await
}

/// `extra`: more TOML (for example `[[kinds]]`); `{dir}` is replaced by the temp dir.
pub async fn serve_with(name: &str, extra: &str) -> Node {
    let d = tempfile::tempdir().unwrap();
    let extra = extra.replace("{dir}", &d.path().display().to_string());
    let mut cfg = Config::parse(&format!("node_name = \"{name}\"\n{extra}")).unwrap();
    cfg.token = TOKEN.into();
    cfg.data_dir = d.path().join("data");
    cfg.peer_file = d.path().join("data/peer.json");
    let state = Arc::new(AppState::new(cfg));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    let app = rustmad_sync::http::router(state.clone());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Node {
        base: format!("http://{a}"),
        state,
        dir: d,
    }
}

pub const KEY: [u8; 32] = [9u8; 32];

/// Pairs the node with a fixed key (no code): for tests of the signed API.
pub fn pair_fixed(n: &Node) -> rustmad_sync::peer::Peer {
    let p = rustmad_sync::peer::Peer {
        name: "laptop".into(),
        url: "https://10.0.0.7".into(),
        key: KEY,
        cert_sha256: None,
        paired_at: 1,
        role: rustmad_sync::peer::Role::Issuer,
    };
    rustmad_sync::peer::save(&n.state.cfg.peer_file, &p).unwrap();
    p
}
