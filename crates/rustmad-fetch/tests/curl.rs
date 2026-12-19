mod common;
use rustmad_fetch::config::Credential;
use rustmad_fetch::curl;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const CURL: &str = "curl";

#[test]
fn config_has_no_secret_on_args() {
    let d = tempfile::tempdir().unwrap();
    let pw = d.path().join("pw");
    std::fs::write(&pw, "s3cr\"et\n").unwrap();
    let c = Credential {
        host: "h".into(),
        user: "u".into(),
        password_file: Some(pw),
        key_file: None,
        schemes: vec![],
    };
    let text = curl::config_text("sftp://h/a", &[c], Some("2M")).unwrap();
    assert!(text.contains("url = \"sftp://h/a\""), "{text}");
    assert!(text.contains("user = \"u:s3cr\\\"et\""), "{text}");
    assert!(text.contains("limit-rate = \"2M\""), "{text}");
    let args = curl::args(Path::new("/x/a.part"));
    assert!(args.iter().all(|a| !a.contains("s3cr")));
    assert!(args.windows(2).any(|w| w == ["-K", "-"]));
    // Another host: no login.
    let other = curl::config_text("https://other/a", &[], None).unwrap();
    assert!(!other.contains("user"));
}

#[test]
fn key_login_uses_key() {
    let c = Credential {
        host: "h".into(),
        user: "u".into(),
        password_file: None,
        key_file: Some("/k/id".into()),
        schemes: vec![],
    };
    let text = curl::config_text("sftp://u2@h:22/a", &[c], None).unwrap();
    assert!(
        text.contains("user = \"u:\"") && text.contains("key = \"/k/id\""),
        "{text}"
    );
}

#[tokio::test]
async fn probe_reads_length() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("f.bin"), common::bytes(300_000)).unwrap();
    let s = common::serve(d.path()).await;
    let cfg = curl::config_text(&format!("{}/f.bin", s.base), &[], None).unwrap();
    assert_eq!(
        curl::probe(Path::new(CURL), &cfg, Duration::from_secs(10))
            .await
            .unwrap(),
        Some(300_000)
    );
}

#[tokio::test]
async fn download_then_finish() {
    let d = tempfile::tempdir().unwrap();
    let data = common::bytes(300_000);
    std::fs::write(d.path().join("f.bin"), &data).unwrap();
    let s = common::serve(d.path()).await;
    let out = tempfile::tempdir().unwrap();
    let target = out.path().join("f.bin");
    let part = rustmad_fetch::store::part(&target);
    let cfg = curl::config_text(&format!("{}/f.bin", s.base), &[], None).unwrap();
    curl::download(Path::new(CURL), &cfg, &part, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        curl::finish(&part, &target, Some(300_000)).unwrap(),
        300_000
    );
    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert!(!part.exists());
}

#[tokio::test]
async fn resume_from_part() {
    let d = tempfile::tempdir().unwrap();
    let data = common::bytes(300_000);
    std::fs::write(d.path().join("f.bin"), &data).unwrap();
    let s = common::serve(d.path()).await;
    let out = tempfile::tempdir().unwrap();
    let target = out.path().join("f.bin");
    let part = rustmad_fetch::store::part(&target);
    std::fs::write(&part, &data[..100_000]).unwrap();
    let cfg = curl::config_text(&format!("{}/f.bin", s.base), &[], None).unwrap();
    curl::download(Path::new(CURL), &cfg, &part, &CancellationToken::new())
        .await
        .unwrap();
    curl::finish(&part, &target, Some(300_000)).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert!(s
        .ranges
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.starts_with("bytes=100000-")));
}

#[test]
fn short_file_is_not_done() {
    let out = tempfile::tempdir().unwrap();
    let target = out.path().join("f.bin");
    let part = rustmad_fetch::store::part(&target);
    std::fs::write(&part, b"abc").unwrap();
    assert!(curl::finish(&part, &target, Some(10)).is_err());
    assert!(part.exists() && !target.exists());
    // Unknown total: any size is accepted.
    assert_eq!(curl::finish(&part, &target, None).unwrap(), 3);
}

#[tokio::test]
async fn cancel_kills() {
    let d = tempfile::tempdir().unwrap();
    let s = common::serve(d.path()).await;
    let out = tempfile::tempdir().unwrap();
    let part = out.path().join("slow.part");
    let cfg = curl::config_text(&format!("{}/slow", s.base), &[], None).unwrap();
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c2.cancel();
    });
    let t = Instant::now();
    let e = curl::download(Path::new(CURL), &cfg, &part, &cancel)
        .await
        .unwrap_err();
    assert_eq!(e, "cancelled");
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn http_error_fails() {
    let d = tempfile::tempdir().unwrap();
    let s = common::serve(d.path()).await;
    let out = tempfile::tempdir().unwrap();
    let part = out.path().join("x.part");
    let cfg = curl::config_text(&format!("{}/missing", s.base), &[], None).unwrap();
    assert!(
        curl::download(Path::new(CURL), &cfg, &part, &CancellationToken::new())
            .await
            .is_err()
    );
}

fn cred(host: &str, schemes: &[&str]) -> Credential {
    // One path per call: the tests of this file run in parallel in one process.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("rustmad-fetch-pw-{}-{n}", std::process::id()));
    std::fs::write(&d, "pw").unwrap();
    Credential {
        host: host.into(),
        user: "u".into(),
        password_file: Some(d),
        key_file: None,
        schemes: schemes.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn login_not_sent_to_a_disguised_host() {
    let c = [cred("trusted", &[])];
    for url in [
        "https://evil?@trusted/a",
        "https://evil#@trusted/a",
        "https://evil/?x@trusted",
    ] {
        let t = curl::config_text(url, &c, None);
        assert!(
            t.as_ref().map_or(true, |t| !t.contains("user")),
            "{url}: {t:?}"
        );
    }
    assert!(curl::config_text("https://evil\\@trusted/a", &c, None).is_err());
    assert_eq!(
        curl::host("https://u@trusted:8443/a?b#c").as_deref(),
        Some("trusted")
    );
}

#[test]
fn password_only_over_allowed_schemes() {
    let secure = [cred("h", &[])];
    assert!(curl::config_text("https://h/a", &secure, None)
        .unwrap()
        .contains("user"));
    assert!(curl::config_text("sftp://h/a", &secure, None)
        .unwrap()
        .contains("user"));
    assert!(!curl::config_text("http://h/a", &secure, None)
        .unwrap()
        .contains("user"));
    assert!(!curl::config_text("ftp://h/a", &secure, None)
        .unwrap()
        .contains("user"));
    let ftp = [cred("h", &["ftp"])];
    assert!(curl::config_text("ftp://h/a", &ftp, None)
        .unwrap()
        .contains("user"));
    assert!(!curl::config_text("https://h/a", &ftp, None)
        .unwrap()
        .contains("user"));
}

#[tokio::test]
async fn probe_gives_up_on_a_silent_server() {
    let d = tempfile::tempdir().unwrap();
    let s = common::serve(d.path()).await;
    let cfg = curl::config_text(&format!("{}/hang", s.base), &[], None).unwrap();
    let t = Instant::now();
    assert!(curl::probe(Path::new(CURL), &cfg, Duration::from_secs(1))
        .await
        .is_err());
    assert!(t.elapsed() < Duration::from_secs(5));
}
