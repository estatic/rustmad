mod common;
use common::{serve, TOKEN};
use rustmad_sync::pair::{Codes, PairError, ALPHABET};
use std::time::{Duration, Instant};

#[test]
fn code_alphabet_and_length() {
    let c = Codes::default();
    for _ in 0..50 {
        let code = c.issue(Instant::now());
        assert_eq!(code.len(), 8);
        assert!(code.chars().all(|ch| ALPHABET.contains(ch)), "{code}");
    }
}

#[test]
fn code_expires_after_10_minutes() {
    let c = Codes::default();
    let t = Instant::now();
    let code = c.issue(t);
    assert_eq!(
        c.redeem(&code, t + Duration::from_secs(601)),
        Err(PairError::Expired)
    );
}

#[test]
fn code_works_once() {
    let c = Codes::default();
    let t = Instant::now();
    let code = c.issue(t);
    assert_eq!(c.redeem(&code, t), Ok(()));
    assert_eq!(c.redeem(&code, t), Err(PairError::NoCode));
}

#[test]
fn five_wrong_tries_burn_the_code() {
    let c = Codes::default();
    let t = Instant::now();
    let code = c.issue(t);
    for _ in 0..4 {
        assert_eq!(c.redeem("WRONGXYZ", t), Err(PairError::Wrong));
    }
    assert_eq!(c.redeem("WRONGXYZ", t), Err(PairError::TooManyTries));
    assert_eq!(c.redeem(&code, t), Err(PairError::NoCode));
}

#[test]
fn lowercase_and_spaces_are_accepted() {
    let c = Codes::default();
    let t = Instant::now();
    let code = c.issue(t);
    let typed = format!(" {} {} ", code[..4].to_lowercase(), &code[4..]);
    assert_eq!(c.redeem(&typed, t), Ok(()));
}

async fn new_code(base: &str) -> String {
    let r = reqwest::Client::new()
        .post(format!("{base}/api/pair/code"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["expires_in"], 600);
    v["code"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn pair_stores_peer_mode_600() {
    let n = serve("home").await;
    let code = new_code(&n.base).await;
    let r = reqwest::Client::new()
        .post(format!("{}/sync/pair", n.base))
        .json(&serde_json::json!({"code": code, "name": "laptop", "url": "https://10.0.0.7"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["name"], "home");
    let key = v["key"].as_str().unwrap();
    assert_eq!(key.len(), 64);
    let p = rustmad_sync::peer::load(&n.state.cfg.peer_file).unwrap();
    assert_eq!(p.name, "laptop");
    assert_eq!(p.url, "https://10.0.0.7");
    assert_eq!(p.key_hex(), key);
    assert_eq!(p.cert_sha256, None);
    assert_eq!(p.role, rustmad_sync::peer::Role::Issuer);
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&n.state.cfg.peer_file)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    // v1: one peer — a second pair is refused.
    let code = new_code(&n.base).await;
    let r = reqwest::Client::new()
        .post(format!("{}/sync/pair", n.base))
        .json(&serde_json::json!({"code": code, "name": "other", "url": "https://10.0.0.8"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
}

#[tokio::test]
async fn pair_with_wrong_code_is_401_and_stores_nothing() {
    let n = serve("home").await;
    let _ = new_code(&n.base).await;
    let r = reqwest::Client::new()
        .post(format!("{}/sync/pair", n.base))
        .json(&serde_json::json!({"code": "AAAAAAAA", "name": "x", "url": "https://10.0.0.9"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["error"], "wrong");
    assert!(rustmad_sync::peer::load(&n.state.cfg.peer_file).is_none());
}

#[tokio::test]
async fn code_endpoint_needs_token() {
    let n = serve("home").await;
    let r = reqwest::Client::new()
        .post(format!("{}/api/pair/code", n.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

/// A TLS server that answers one fixed HTTP response on every connection.
async fn tls_server() -> (String, [u8; 32]) {
    use sha2::Digest;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let der = ck.cert.der().to_vec();
    let fp: [u8; 32] = sha2::Sha256::digest(&der).into();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(ck.signing_key.serialize_der().into());
    let cfg = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![der.into()], key)
    .unwrap();
    let acc = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(cfg));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (s, _) = l.accept().await.unwrap();
            let acc = acc.clone();
            tokio::spawn(async move {
                if let Ok(mut t) = acc.accept(s).await {
                    let mut buf = [0u8; 2048];
                    let _ = t.read(&mut buf).await;
                    let body = "{\"ok\":true}";
                    let _ = t
                        .write_all(
                            format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
                                .as_bytes(),
                        )
                        .await;
                    let _ = t.shutdown().await;
                }
            });
        }
    });
    (format!("https://{a}"), fp)
}

#[tokio::test]
async fn pinned_client_refuses_other_cert() {
    let (url, fp) = tls_server().await;
    // No pin: any certificate, and its fingerprint is recorded.
    let (c, seen) = rustmad_sync::tls::client(None);
    assert_eq!(c.get(&url).send().await.unwrap().status(), 200);
    assert_eq!(*seen.lock().unwrap(), Some(fp));
    // The right pin passes.
    let (c, _) = rustmad_sync::tls::client(Some(fp));
    assert_eq!(c.get(&url).send().await.unwrap().status(), 200);
    // Another pin is refused.
    let (c, _) = rustmad_sync::tls::client(Some([7u8; 32]));
    assert!(c.get(&url).send().await.is_err());
}

/// The test nodes speak plain HTTP: the debug-only test switch allows it.
fn bin() -> std::process::Command {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_rustmad-sync"));
    c.env("RUSTMAD_SYNC_TEST_HTTP", "1");
    c
}

fn bin_strict() -> std::process::Command {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_rustmad-sync"));
    c.env_remove("RUSTMAD_SYNC_TEST_HTTP");
    c
}

#[tokio::test]
async fn plain_http_is_refused_and_nothing_is_sent() {
    let n = serve("home").await;
    let code = new_code(&n.base).await;
    let of = n.dir.path().join("p.json");
    let (base, of2, code2) = (n.base.clone(), of.clone(), code.clone());
    let out = tokio::task::spawn_blocking(move || {
        bin_strict()
            .args(["pair", &base, &code2, "--out"])
            .arg(&of2)
            .args(["--name", "laptop", "--self-url", "https://10.0.0.7"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(!of.exists());
    // The code was not sent: it still works.
    assert!(rustmad_sync::peer::load(&n.state.cfg.peer_file).is_none());
    let r = reqwest::Client::new()
        .post(format!("{}/sync/pair", n.base))
        .json(&serde_json::json!({"code": code, "name": "x", "url": "https://10.0.0.9"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let base = n.base.clone();
    let out =
        tokio::task::spawn_blocking(move || bin_strict().args(["check", &base]).output().unwrap())
            .await
            .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn target_url_schemes() {
    use rustmad_sync::cli::target_url;
    assert_eq!(target_url("10.0.0.5", false), Ok("https://10.0.0.5".into()));
    assert_eq!(target_url("https://h/", false), Ok("https://h".into()));
    assert!(target_url("http://h", false).is_err());
    assert!(target_url("ftp://h", true).is_err());
    assert_eq!(target_url("http://h", true), Ok("http://h".into()));
}

/// A plain HTTP server with one JSON answer on every path.
async fn json_server(body: &'static str) -> String {
    let app = axum::Router::new()
        .fallback(move || async move { ([("content-type", "application/json")], body) });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{a}")
}

#[tokio::test]
async fn check_exit_codes() {
    let n = serve("home").await;
    let base = n.base.clone();
    let out = tokio::task::spawn_blocking(move || bin().args(["check", &base]).output().unwrap())
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["name"], "home");

    let other = json_server("{\"hello\":1}").await;
    let out = tokio::task::spawn_blocking(move || bin().args(["check", &other]).output().unwrap())
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(3));

    let old = json_server("{\"app\":\"rustmad\",\"name\":\"x\",\"version\":\"0.0.1\"}").await;
    let out = tokio::task::spawn_blocking(move || bin().args(["check", &old]).output().unwrap())
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(4));
}

#[tokio::test]
async fn cli_pair_writes_peer_file() {
    let n = serve("home").await;
    let code = new_code(&n.base).await;
    let out_file = n.dir.path().join("laptop-peer.json");
    let (base, of) = (n.base.clone(), out_file.clone());
    let out = tokio::task::spawn_blocking(move || {
        bin()
            .args(["pair", &base, &code, "--out"])
            .arg(&of)
            .args(["--name", "laptop", "--self-url", "https://10.0.0.7"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mine = rustmad_sync::peer::load(&out_file).unwrap();
    let theirs = rustmad_sync::peer::load(&n.state.cfg.peer_file).unwrap();
    assert_eq!(mine.name, "home");
    assert_eq!(mine.url, n.base);
    assert_eq!(mine.key_hex(), theirs.key_hex());
    assert_eq!(mine.role, rustmad_sync::peer::Role::Joiner);
    assert_eq!(theirs.role, rustmad_sync::peer::Role::Issuer);
    // A wrong code (a fresh node): exit 5, no file.
    let n = serve("home2").await;
    let _ = new_code(&n.base).await;
    let (base, of) = (n.base.clone(), n.dir.path().join("x.json"));
    let of2 = of.clone();
    let out = tokio::task::spawn_blocking(move || {
        bin()
            .args(["pair", &base, "AAAAAAAA", "--out"])
            .arg(&of2)
            .args(["--name", "laptop", "--self-url", "https://10.0.0.7"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(out.status.code(), Some(5));
    assert!(!of.exists());
}

#[tokio::test]
async fn pair_refuses_a_node_with_the_same_name() {
    let n = serve("rustmad").await;
    let code = new_code(&n.base).await;
    let r = reqwest::Client::new()
        .post(format!("{}/sync/pair", n.base))
        .json(&serde_json::json!({"code": code, "name": "RustMad", "url": "https://10.0.0.7"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["error"], "same-name");
}

#[test]
fn config_needs_a_node_name() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("sync.toml");
    std::fs::write(&p, format!("token = \"{TOKEN}\"\n")).unwrap();
    assert!(rustmad_sync::config::Config::load(&p).is_err());
    std::fs::write(&p, format!("token = \"{TOKEN}\"\nnode_name = \"home\"\n")).unwrap();
    assert!(rustmad_sync::config::Config::load(&p).is_ok());
}
