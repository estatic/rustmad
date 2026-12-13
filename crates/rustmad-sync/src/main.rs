//! `rustmad-sync serve [config]` — the sync service of rustmad.

use rustmad_sync::{config, http, AppState};
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|a| a.to_str()) {
        Some("serve") => serve(args.next().map(PathBuf::from)).await,
        _ => {
            eprintln!("usage: rustmad-sync serve [config]");
            std::process::exit(2);
        }
    }
}

async fn serve(path: Option<PathBuf>) {
    let path = path
        .or_else(|| std::env::var_os("RUSTMAD_SYNC_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(config::DEFAULT_CONFIG));
    let cfg = match config::Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rustmad-sync: {e}");
            std::process::exit(2);
        }
    };
    let listen = cfg.listen.clone();
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("rustmad-sync: listen {listen}: {e}");
            std::process::exit(2);
        }
    };
    eprintln!("rustmad-sync: listening on {listen}");
    let state = Arc::new(AppState::new(cfg));
    let served = axum::serve(listener, http::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    if let Err(e) = served {
        eprintln!("rustmad-sync: {e}");
        std::process::exit(1);
    }
}

async fn shutdown_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {},
        _ = tokio::signal::ctrl_c() => {},
    }
}
