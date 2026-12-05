//! `rustmad-fetch [config]` — the download queue service of rustmad.

use rustmad_fetch::{config, http, mqtt, AppState};
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("RUSTMAD_FETCH_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(config::DEFAULT_CONFIG));
    let cfg = match config::Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rustmad-fetch: {e}");
            std::process::exit(2);
        }
    };
    let listen = cfg.listen.clone();
    let app = match mqtt::start(cfg).await {
        Ok(a) => a,
        Err(e) => {
            eprintln!("rustmad-fetch: {e}");
            std::process::exit(2);
        }
    };
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("rustmad-fetch: listen {listen}: {e}");
            std::process::exit(2);
        }
    };
    eprintln!("rustmad-fetch: listening on {listen}");
    let state = Arc::new(AppState {
        cfg: app.cfg.clone(),
        svc: app.svc.clone(),
        presence: Some(app.presence.clone()),
    });
    let served = axum::serve(listener, http::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    if let Err(e) = served {
        eprintln!("rustmad-fetch: {e}");
        std::process::exit(1);
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler");
        tokio::select! {
            _ = term.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
