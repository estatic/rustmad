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

/// `10.0.0.5` → `https://10.0.0.5`; a full URL stays.
pub fn target_url(t: &str) -> String {
    let t = t.trim().trim_end_matches('/');
    if t.contains("://") {
        t.to_string()
    } else {
        format!("https://{t}")
    }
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
    let url = target_url(target);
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
    let url = target_url(&a.target);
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
    let p = Peer {
        name: name.to_string(),
        url,
        key,
        cert_sha256: *seen.lock().unwrap(),
        paired_at: peer::now_secs(),
    };
    if let Err(e) = peer::save(&a.out, &p) {
        eprintln!("pair: {}: {e}", a.out.display());
        return 1;
    }
    0
}
