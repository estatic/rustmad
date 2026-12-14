//! `rustmad-sync serve [config]` — the sync service of rustmad.

use rustmad_sync::{cli, config, http, AppState};
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match a.as_slice() {
        ["serve"] => return serve(None).await,
        ["serve", cfg] => return serve(Some(PathBuf::from(cfg))).await,
        ["check", target] => cli::check(target).await,
        ["plan", peer, rest @ ..] => match plan_args(rest) {
            Some((kinds, summary)) => cli::plan(std::path::Path::new(peer), kinds, summary).await,
            None => usage(),
        },
        ["discover", rest @ ..] => match discover_args(rest) {
            Some((t, hosts)) => cli::discover(t, hosts).await,
            None => usage(),
        },
        ["run", rest @ ..] => match run_args(rest) {
            Some((cfg, kinds, first)) => cli::run(&cfg, kinds, first).await,
            None => usage(),
        },
        ["pair", target, code, rest @ ..] => match pair_args(target, code, rest) {
            Some(p) => cli::pair(p).await,
            None => usage(),
        },
        _ => usage(),
    };
    std::process::exit(code);
}

fn usage() -> i32 {
    eprintln!(
        "usage: rustmad-sync serve [config]\n       rustmad-sync check <ip|url>\n       rustmad-sync discover [--timeout N]\n       rustmad-sync plan <peer.json> [--kinds k1,k2] [--summary]\n       rustmad-sync run --config <file> [--kinds k1,k2] [--first]\n       rustmad-sync pair <ip|url> <code> --out <file> --name <own name> --self-url <own url>"
    );
    2
}

fn run_args(rest: &[&str]) -> Option<(PathBuf, Option<Vec<String>>, bool)> {
    let (mut cfg, mut kinds, mut first) = (None, None, false);
    let mut it = rest.iter();
    while let Some(k) = it.next() {
        match *k {
            "--config" => cfg = Some(PathBuf::from(it.next()?)),
            "--kinds" => kinds = Some(it.next()?.split(',').map(str::to_string).collect()),
            "--first" => first = true,
            _ => return None,
        }
    }
    Some((cfg?, kinds, first))
}

fn plan_args(rest: &[&str]) -> Option<(Option<Vec<String>>, bool)> {
    let (mut kinds, mut summary) = (None, false);
    let mut it = rest.iter();
    while let Some(k) = it.next() {
        match *k {
            "--kinds" => kinds = Some(it.next()?.split(',').map(str::to_string).collect()),
            "--summary" => summary = true,
            _ => return None,
        }
    }
    Some((kinds, summary))
}

fn discover_args(rest: &[&str]) -> Option<(u64, Option<Vec<String>>)> {
    let (mut t, mut hosts) = (3, None);
    let mut it = rest.iter();
    while let Some(k) = it.next() {
        match *k {
            "--timeout" => t = it.next()?.parse().ok()?,
            "--hosts" => hosts = Some(it.next()?.split(',').map(str::to_string).collect()),
            _ => return None,
        }
    }
    Some((t, hosts))
}

fn pair_args(target: &str, code: &str, rest: &[&str]) -> Option<cli::PairArgs> {
    let (mut out, mut name, mut self_url) = (None, None, None);
    let mut it = rest.iter();
    while let Some(k) = it.next() {
        let v = it.next()?.to_string();
        match *k {
            "--out" => out = Some(PathBuf::from(v)),
            "--name" => name = Some(v),
            "--self-url" => self_url = Some(v),
            _ => return None,
        }
    }
    Some(cli::PairArgs {
        target: target.to_string(),
        code: code.to_string(),
        out: out?,
        name: name?,
        self_url: self_url?,
    })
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
    let presence = match cfg.mqtt.clone() {
        Some(m) => match rustmad_component::presence::start(
            m.to_presence(),
            rustmad_sync::component::manifest(&cfg.base_url),
        )
        .await
        {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("rustmad-sync: presence: {e}");
                std::process::exit(2);
            }
        },
        None => {
            eprintln!("rustmad-sync: no [mqtt] broker: the core will not show Sync in its menu");
            None
        }
    };
    let state = Arc::new(AppState::new(cfg));
    tokio::spawn(rustmad_sync::run::schedule(state.clone()));
    let served = axum::serve(listener, http::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    if let Some(p) = presence {
        p.shutdown().await;
    }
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
