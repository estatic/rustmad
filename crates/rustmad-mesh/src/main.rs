//! `rustmad-mesh [config]` — the mesh BBS service of rustmad.

use rustmad_mesh::answer::Answerer;
use rustmad_mesh::bbs::Bbs;
use rustmad_mesh::config::{self, Config, TransportKind};
use rustmad_mesh::core_client::CoreClient;
use rustmad_mesh::journal::Journal;
use rustmad_mesh::settings::Store;
use rustmad_mesh::transport::http::HttpTransport;
use rustmad_mesh::transport::serial::SerialTransport;
use rustmad_mesh::transport::{run_reader, LinkStatus, ReaderTiming, Transport};
use rustmad_mesh::{http, mqtt, AppState};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("rustmad-mesh: {e}");
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("RUSTMAD_MESH_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(config::DEFAULT_CONFIG));
    let cfg = Arc::new(Config::load(&path).unwrap_or_else(|e| fail(e)));
    if let Err(e) = std::fs::create_dir_all(&cfg.state_dir) {
        fail(format!("{}: {e}", cfg.state_dir.display()));
    }
    let settings = Arc::new(Store::open(&cfg.state_dir));
    let journal = Arc::new(
        Journal::open(&cfg.state_dir, settings.get().log_days).unwrap_or_else(|e| fail(e)),
    );
    let transport: Arc<dyn Transport> = match cfg.node.transport {
        TransportKind::Http => Arc::new(HttpTransport::new(&cfg.node.http_url)),
        TransportKind::Serial => match &cfg.node.serial_path {
            Some(p) => Arc::new(SerialTransport::new(p)),
            None => fail("node.serial_path is required for transport = \"serial\""),
        },
    };
    let (link_tx, link) = watch::channel(LinkStatus::Down("connecting".into()));
    let (in_tx, in_rx) = mpsc::channel(64);
    tokio::spawn(run_reader(
        transport.clone(),
        in_tx,
        link_tx,
        ReaderTiming::default(),
    ));

    let presence = mqtt::start(&cfg).await.unwrap_or_else(|e| fail(e));
    if let Some(p) = &presence {
        mqtt::wire_events(p.clone(), &journal, link.clone());
    }
    let lang_src = presence.clone();
    let lang: rustmad_mesh::bbs::LangFn =
        Arc::new(move || lang_src.as_ref().map_or_else(|| "en".into(), |p| p.lang()));
    let core = match &cfg.core.ca_file {
        None => CoreClient::new(&cfg.core.url, &cfg.core.token),
        Some(p) => {
            let pem = std::fs::read(p).unwrap_or_else(|e| fail(format!("{}: {e}", p.display())));
            CoreClient::with_ca(&cfg.core.url, &cfg.core.token, &pem)
                .unwrap_or_else(|e| fail(format!("{}: {e}", p.display())))
        }
    };
    let answers = Arc::new(Answerer::new(core));
    let bbs = Bbs::new(
        transport,
        answers,
        settings.clone(),
        lang,
        journal.clone(),
        link.clone(),
    );
    tokio::spawn(bbs.run(in_rx));

    let listener = tokio::net::TcpListener::bind(&cfg.listen)
        .await
        .unwrap_or_else(|e| fail(format!("listen {}: {e}", cfg.listen)));
    eprintln!("rustmad-mesh: listening on {}", cfg.listen);
    let state = Arc::new(AppState {
        cfg: cfg.clone(),
        settings,
        journal,
        link,
        presence,
    });
    let served = axum::serve(listener, http::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    if let Err(e) = served {
        eprintln!("rustmad-mesh: {e}");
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
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
