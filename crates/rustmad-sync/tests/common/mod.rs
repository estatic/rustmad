#![allow(dead_code)]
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
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::parse(&format!("node_name = \"{name}\"")).unwrap();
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
