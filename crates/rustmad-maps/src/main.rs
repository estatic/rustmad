//! `rustmad-maps [config]` — the maps component service.

use rustmad_component::presence::Presence;
use rustmad_maps::job::{EventSink, NoEvents};
use rustmad_maps::{config, http, manifest, AppState};
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("RUSTMAD_MAPS_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(config::DEFAULT_CONFIG));
    let cfg = match config::Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rustmad-maps: {e}");
            std::process::exit(2);
        }
    };
    let presence = match cfg.mqtt.clone() {
        Some(m) => match rustmad_component::presence::start(
            m.to_presence(),
            manifest::manifest(&cfg.base_url),
        )
        .await
        {
            Ok(p) => Some(Arc::new(p)),
            Err(e) => {
                eprintln!("rustmad-maps: presence: {e}");
                std::process::exit(2);
            }
        },
        None => {
            eprintln!("rustmad-maps: no [mqtt] broker: the core will not show Maps in its menu");
            None
        }
    };
    let listener = match tokio::net::TcpListener::bind(&cfg.listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("rustmad-maps: listen {}: {e}", cfg.listen);
            std::process::exit(2);
        }
    };
    eprintln!("rustmad-maps: listening on {}", cfg.listen);
    let sink: Arc<dyn EventSink> = match &presence {
        Some(p) => Arc::new(PresenceSink(p.clone())),
        None => Arc::new(NoEvents),
    };
    let state = Arc::new(AppState::with_sink(cfg, sink));
    state.tiles.reload(&state.cfg.dir).await;
    let state_guard = state.clone();
    let app = http::router(state);
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    drop(state_guard);
    if let Some(p) = presence.and_then(|p| Arc::try_unwrap(p).ok()) {
        p.shutdown().await;
    }
    if let Err(e) = served {
        eprintln!("rustmad-maps: {e}");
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

/// Job events → MQTT `rustmad/maps/events/<name>` (QoS 0, never blocks the job).
struct PresenceSink(Arc<Presence>);

impl EventSink for PresenceSink {
    fn publish(&self, name: &str, data: serde_json::Value) {
        let p = self.0.clone();
        let name = name.to_string();
        tokio::spawn(async move {
            if let Err(e) = p.publish_event(&name, data).await {
                eprintln!("rustmad-maps: event {name}: {e}");
            }
        });
    }
}
