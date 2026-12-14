//! Host commands for the installer: `check` and `pair`.

use crate::peer::{self, Peer};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// Exit codes the installer reads.
pub const EXIT_NOT_RUSTMAD: i32 = 3;
pub const EXIT_OLD_VERSION: i32 = 4;
pub const EXIT_WRONG_CODE: i32 = 5;
pub const EXIT_CODE_GONE: i32 = 6;
pub const EXIT_PAIRED: i32 = 7;

pub const EXIT_USAGE: i32 = 2;

/// `10.0.0.5` → `https://10.0.0.5`. Only `https` is accepted: the pair code and the key
/// travel in this connection. `allow_http` is the test switch ([`allow_http`]).
pub fn target_url(t: &str, allow_http: bool) -> Result<String, String> {
    let t = t.trim().trim_end_matches('/');
    match t.split_once("://") {
        None => Ok(format!("https://{t}")),
        Some(("https", _)) => Ok(t.to_string()),
        Some(("http", _)) if allow_http => Ok(t.to_string()),
        Some((scheme, _)) => Err(format!("{t}: only https is allowed, not {scheme}")),
    }
}

/// Plain HTTP for the tests only: a debug build with `RUSTMAD_SYNC_TEST_HTTP=1`.
/// A release build never allows it.
pub fn allow_http() -> bool {
    cfg!(debug_assertions) && std::env::var_os("RUSTMAD_SYNC_TEST_HTTP").is_some_and(|v| v == "1")
}

/// The discovery answer of `url`, or the exit code that tells why not.
pub async fn probe(c: &reqwest::Client, url: &str, timeout: Duration) -> Result<Value, i32> {
    let r = c
        .get(format!("{url}{}", crate::http::WELL_KNOWN))
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| EXIT_NOT_RUSTMAD)?;
    let v: Value = r.json().await.map_err(|_| EXIT_NOT_RUSTMAD)?;
    if v["app"] != "rustmad" {
        return Err(EXIT_NOT_RUSTMAD);
    }
    if v["sync"].as_u64() != Some(crate::SYNC_PROTOCOL as u64) {
        return Err(EXIT_OLD_VERSION);
    }
    Ok(v)
}

pub async fn check(target: &str) -> i32 {
    let url = match target_url(target, allow_http()) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("{e}");
            return EXIT_USAGE;
        }
    };
    let (c, _) = crate::tls::client(None);
    match probe(&c, &url, Duration::from_secs(3)).await {
        Ok(mut v) => {
            v["url"] = url.into();
            println!("{v}");
            0
        }
        Err(code) => {
            match code {
                EXIT_OLD_VERSION => {
                    eprintln!("{url}: rustmad without sync (an old version): update it first")
                }
                _ => eprintln!("{url}: no rustmad node here"),
            }
            code
        }
    }
}

pub struct PairArgs {
    pub target: String,
    pub code: String,
    pub out: PathBuf,
    pub name: String,
    pub self_url: String,
}

pub async fn pair(a: PairArgs) -> i32 {
    let url = match target_url(&a.target, allow_http()) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("{e}");
            return EXIT_USAGE;
        }
    };
    let (c, seen) = crate::tls::client(None);
    let r = c
        .post(format!("{url}/sync/pair"))
        .timeout(Duration::from_secs(10))
        .json(&serde_json::json!({"code": a.code, "name": a.name, "url": a.self_url}))
        .send()
        .await;
    let r = match r {
        Ok(r) => r,
        Err(_) => {
            eprintln!("{url}: no answer");
            return EXIT_NOT_RUSTMAD;
        }
    };
    let status = r.status().as_u16();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    match (status, v["error"].as_str()) {
        (200, _) => {}
        (401, Some("wrong")) => {
            eprintln!("wrong code");
            return EXIT_WRONG_CODE;
        }
        (400, Some("same-name")) => {
            eprintln!("this node has the same name as the home node: give it another host name");
            return EXIT_USAGE;
        }
        (401, _) => {
            eprintln!("the code is expired or used: ask a new code on the home node");
            return EXIT_CODE_GONE;
        }
        (409, _) => {
            eprintln!("the home node is already paired with another node");
            return EXIT_PAIRED;
        }
        (s, _) => {
            eprintln!("pair: HTTP {s}");
            return 1;
        }
    }
    let key = v["key"]
        .as_str()
        .and_then(crate::unhex)
        .and_then(|k| <[u8; 32]>::try_from(k).ok());
    let (Some(key), Some(name)) = (key, v["name"].as_str()) else {
        eprintln!("pair: a bad answer");
        return 1;
    };
    let cert = *seen.lock().unwrap();
    // Over https a certificate was seen; without it there is nothing to pin.
    if cert.is_none() && !url.starts_with("http://") {
        eprintln!("pair: no certificate to pin");
        return 1;
    }
    let p = Peer {
        name: name.to_string(),
        url,
        key,
        cert_sha256: cert,
        paired_at: peer::now_secs(),
        role: peer::Role::Joiner,
    };
    if let Err(e) = peer::save(&a.out, &p) {
        eprintln!("pair: {}: {e}", a.out.display());
        return 1;
    }
    0
}

/// `rustmad-sync run --config <cfg> [--kinds a,b] [--first]`: one run in the
/// foreground (the installer). `first`: only pull, do not ask the peer to pull back.
/// Prints progress lines on stderr and the report as JSON on stdout. Exit 0 or 1.
pub async fn run(cfg: &std::path::Path, kinds: Option<Vec<String>>, first: bool) -> i32 {
    let c = match crate::config::Config::load(cfg) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rustmad-sync: {e}");
            return EXIT_USAGE;
        }
    };
    let state = std::sync::Arc::new(crate::AppState::new(c));
    if first {
        // The kinds of the migration stay the default of the scheduled runs.
        if let Err(e) = crate::run::save_default_kinds(&state.cfg.data_dir, kinds.as_deref()) {
            eprintln!("rustmad-sync: kinds not saved: {e}");
        }
    }
    let rep = crate::run::run_once(&state, kinds, !first).await;
    println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_default());
    if rep.error.is_some() {
        1
    } else {
        0
    }
}

/// `rustmad-sync discover [--timeout N] [--hosts a,b]`: one JSON line per node found.
/// `hosts` (a test seam and a manual list) replaces mDNS and the scan. Exit 0, or
/// [`EXIT_NOT_RUSTMAD`] when nothing was found.
pub async fn discover(timeout: u64, hosts: Option<Vec<String>>) -> i32 {
    let t = Duration::from_secs(timeout.clamp(1, 30));
    let found = match hosts {
        Some(h) => {
            let mut urls = Vec::new();
            for x in h {
                match target_url(&x, allow_http()) {
                    Ok(u) => urls.push(u),
                    Err(e) => {
                        eprintln!("{e}");
                        return EXIT_USAGE;
                    }
                }
            }
            crate::discover::scan(&urls, t).await
        }
        None => crate::discover::find(t).await,
    };
    for v in &found {
        println!("{v}");
    }
    if found.is_empty() {
        eprintln!("no rustmad node found");
        EXIT_NOT_RUSTMAD
    } else {
        0
    }
}

/// All kinds a migration can take, in the order of the first-boot checklist.
pub const PLAN_KINDS: [&str; 6] = ["books", "uploads", "index", "maps", "models", "wiki"];

/// `rustmad-sync plan <peer.json> [--kinds a,b] [--summary]`: what the paired node offers
/// (JSON on stdout; `--summary`: [`crate::plan::summary`] lines). Exit 0, or 1 when the node does not answer.
pub async fn plan(peer_file: &std::path::Path, kinds: Option<Vec<String>>, summary: bool) -> i32 {
    let Some(p) = peer::load(peer_file) else {
        eprintln!("plan: no paired node in {}", peer_file.display());
        return EXIT_USAGE;
    };
    let kinds = kinds.unwrap_or_else(|| PLAN_KINDS.iter().map(|k| k.to_string()).collect());
    let conn = match crate::run::conn_to(&p, 0).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("plan: {e}");
            return 1;
        }
    };
    let v = crate::plan::plan(&conn, &kinds).await;
    if summary {
        print!("{}", crate::plan::summary(&v));
    } else {
        println!("{v}");
    }
    0
}
