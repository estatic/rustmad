//! `rustmad-maps [config]` — the maps component service.
//! `rustmad-maps fetch-assets [config]` — download the map client assets (needs internet).
//! `rustmad-maps build-graph --mem-limit <bytes> --out <dir> <pbf>...` — the routing graph
//! build (a child of the service; see `buildproc`).
//! `rustmad-maps build-sea --mem-limit <bytes> --out <dir> <pbf>...` — sea objects and
//! the coastline (a child of the service).

use rustmad_maps::job::{EventSink, NoEvents, PresenceSink};
use rustmad_maps::{config, http, manifest, AppState};
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // The graph build in a child process (spawned by the job): no config, no runtime use.
    if args.first().is_some_and(|a| a == "build-graph") {
        std::process::exit(rustmad_maps::buildproc::run_child(&args[1..]));
    }
    if args.first().is_some_and(|a| a == "build-sea") {
        std::process::exit(rustmad_maps::buildproc::run_sea_child(&args[1..]));
    }
    let fetch = args.first().is_some_and(|a| a == "fetch-assets");
    if fetch {
        args.remove(0);
    }
    let path = args
        .first()
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("RUSTMAD_MAPS_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(config::DEFAULT_CONFIG));
    let loaded = if fetch {
        config::Config::load_for_assets(&path)
    } else {
        config::Config::load(&path)
    };
    let cfg = match loaded {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rustmad-maps: {e}");
            std::process::exit(2);
        }
    };
    if fetch {
        match rustmad_maps::assets::fetch_assets(&cfg.dir).await {
            Ok(()) => {
                eprintln!(
                    "rustmad-maps: assets ready in {}",
                    cfg.dir.join("assets").display()
                );
                return;
            }
            Err(e) => {
                eprintln!("rustmad-maps: fetch-assets: {e}");
                std::process::exit(1);
            }
        }
    }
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
    // All downloads of the job go through the project's download queue.
    let fetch = match &presence {
        Some(p) => match rustmad_maps::fetch::connect("maps", p.clone()) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("rustmad-maps: download queue: {e}");
                std::process::exit(2);
            }
        },
        None => rustmad_maps::fetch::FetchClient::offline("maps"),
    };
    let state = Arc::new(AppState::with_sink(cfg, sink, fetch));
    state.tiles.reload(&state.cfg.dir).await;
    if let Some(p) = presence.clone() {
        // The core publishes the application language; follow it.
        let st = state.clone();
        tokio::spawn(async move {
            loop {
                st.set_lang(&p.lang());
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        });
    }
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
