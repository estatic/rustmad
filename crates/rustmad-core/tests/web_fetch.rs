//! Защищённая загрузка страниц: внутренние адреса, порты, перенаправления, размер, тип.

use rustmad_core::config::WebCfg;
use rustmad_core::web::fetch::{
    is_public_ip, redirect_allowed, FetchError, Fetcher, Net, PageKind,
};
use std::net::IpAddr;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

fn cfg() -> WebCfg {
    WebCfg {
        searxng_url: "http://searx.invalid".into(),
        ..WebCfg::default()
    }
}

#[test]
fn public_ip_table() {
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.20.0.1",
        "10.10.0.212",
        "169.254.1.1",
        "100.64.0.1",
        "0.0.0.0",
        "255.255.255.255",
        "224.0.0.1",
        "192.0.2.1",
        "::1",
        "::",
        "fd00::1",
        "fe80::1",
        "::ffff:10.10.0.1",
        "::ffff:127.0.0.1",
        // NAT64 и 6to4 со встроенным внутренним IPv4, Teredo, служебные диапазоны.
        "64:ff9b::c0a8:101",
        "64:ff9b::7f00:1",
        "64:ff9b:1::1",
        "2002:c0a8:101::1",
        "2002:7f00:1::1",
        "2001:0:4136:e378::1",
        "2001:10::1",
        "fec0::1",
        "100::1",
    ] {
        assert!(
            !is_public_ip(ip.parse::<IpAddr>().unwrap()),
            "{ip} must be blocked"
        );
    }
    for ip in [
        "1.1.1.1",
        "93.184.216.34",
        "2606:4700::1111",
        "::ffff:1.1.1.1",
        "64:ff9b::101:101",
        "2002:101:101::1",
    ] {
        assert!(
            is_public_ip(ip.parse::<IpAddr>().unwrap()),
            "{ip} must pass"
        );
    }
}

#[test]
fn redirect_target_rules() {
    let u = |s: &str| reqwest::Url::parse(s).unwrap();
    assert!(!redirect_allowed(&u("http://127.0.0.1/"), Net::Public));
    assert!(!redirect_allowed(&u("http://10.10.0.1/"), Net::Public));
    assert!(!redirect_allowed(&u("http://[::1]/"), Net::Public));
    assert!(!redirect_allowed(
        &u("https://example.com:8443/"),
        Net::Public
    ));
    assert!(!redirect_allowed(&u("ftp://example.com/"), Net::Public));
    assert!(!redirect_allowed(&u("file:///etc/passwd"), Net::Public));
    assert!(redirect_allowed(&u("https://example.com/"), Net::Public));
    assert!(redirect_allowed(&u("http://example.com:80/x"), Net::Public));
}

#[tokio::test]
async fn literal_private_is_refused() {
    let e = Fetcher::new(&cfg(), Net::Public)
        .fetch("http://127.0.0.1/")
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::Blocked(_)), "{e:?}");
}

#[tokio::test]
async fn port_other_than_80_443_is_refused() {
    let e = Fetcher::new(&cfg(), Net::Public)
        .fetch("http://example.com:8080/")
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::Blocked(_)), "{e:?}");
}

#[tokio::test]
async fn bad_url_is_refused() {
    let e = Fetcher::new(&cfg(), Net::Public)
        .fetch("not a url")
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::BadUrl), "{e:?}");
}

#[tokio::test]
async fn name_resolving_to_private_is_refused() {
    // `localhost` разрешается в 127.0.0.1: резолвер отбрасывает адрес.
    let e = Fetcher::new(&cfg(), Net::Public)
        .fetch("http://localhost/")
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::Blocked(_)), "{e:?}");
}

#[tokio::test]
async fn six_redirects_are_refused() {
    // Цели перенаправлений (внутренние адреса, порты) — `redirect_target_rules`.
    let srv = MockServer::start().await;
    for i in 0..7 {
        Mock::given(path(format!("/r{i}")))
            .respond_with(
                ResponseTemplate::new(302).insert_header("location", format!("/r{}", i + 1)),
            )
            .mount(&srv)
            .await;
    }
    let e = Fetcher::new(&cfg(), Net::AnyForTests)
        .fetch(&format!("{}/r0", srv.uri()))
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::Blocked(_)), "{e:?}");
}

#[tokio::test]
async fn five_redirects_are_followed() {
    let srv = MockServer::start().await;
    for i in 0..5 {
        Mock::given(path(format!("/r{i}")))
            .respond_with(
                ResponseTemplate::new(302).insert_header("location", format!("/r{}", i + 1)),
            )
            .mount(&srv)
            .await;
    }
    Mock::given(path("/r5"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<p>ok</p>", "text/html"))
        .mount(&srv)
        .await;
    let p = Fetcher::new(&cfg(), Net::AnyForTests)
        .fetch(&format!("{}/r0", srv.uri()))
        .await
        .unwrap();
    assert!(p.final_url.ends_with("/r5"));
}

#[tokio::test]
async fn fetch_html_ok() {
    let srv = MockServer::start().await;
    Mock::given(path("/p"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("<h1>Voron</h1>", "text/html; charset=utf-8"),
        )
        .mount(&srv)
        .await;
    let p = Fetcher::new(&cfg(), Net::AnyForTests)
        .fetch(&format!("{}/p", srv.uri()))
        .await
        .unwrap();
    assert_eq!(p.kind, PageKind::Html);
    assert_eq!(p.body, b"<h1>Voron</h1>");
}

#[tokio::test]
async fn fetch_too_large() {
    let srv = MockServer::start().await;
    Mock::given(path("/big"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(vec![b'a'; 4096], "text/html"))
        .mount(&srv)
        .await;
    let c = WebCfg {
        fetch_max_bytes: 1024,
        ..cfg()
    };
    let e = Fetcher::new(&c, Net::AnyForTests)
        .fetch(&format!("{}/big", srv.uri()))
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::TooLarge), "{e:?}");
}

#[tokio::test]
async fn fetch_pdf_kind_without_body() {
    let srv = MockServer::start().await;
    Mock::given(path("/doc.pdf"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(vec![b'%'; 100], "application/pdf"))
        .mount(&srv)
        .await;
    let p = Fetcher::new(&cfg(), Net::AnyForTests)
        .fetch(&format!("{}/doc.pdf", srv.uri()))
        .await
        .unwrap();
    assert_eq!(p.kind, PageKind::Pdf);
    assert!(p.body.is_empty());
}

#[tokio::test]
async fn fetch_http_error() {
    let srv = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&srv)
        .await;
    let e = Fetcher::new(&cfg(), Net::AnyForTests)
        .fetch(&format!("{}/x", srv.uri()))
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::Http(404)), "{e:?}");
}

#[test]
fn page_kinds() {
    use rustmad_core::web::fetch::page_kind;
    assert_eq!(page_kind("text/html; charset=utf-8"), PageKind::Html);
    assert_eq!(page_kind("application/xhtml+xml"), PageKind::Html);
    assert_eq!(page_kind("application/pdf"), PageKind::Pdf);
    assert_eq!(page_kind("video/mp4"), PageKind::Media);
    assert_eq!(page_kind("audio/mpeg"), PageKind::Media);
    assert_eq!(page_kind("image/png"), PageKind::Other("image/png".into()));
}

#[tokio::test]
async fn public_mode_ignores_env_proxy() {
    // Прокси из окружения обошёл бы резолвер: в публичном режиме прокси нет.
    std::env::set_var("HTTP_PROXY", "http://127.0.0.1:9");
    std::env::set_var("http_proxy", "http://127.0.0.1:9");
    let e = Fetcher::new(&cfg(), Net::Public)
        .fetch("http://localhost/")
        .await
        .unwrap_err();
    std::env::remove_var("HTTP_PROXY");
    std::env::remove_var("http_proxy");
    assert!(matches!(e, FetchError::Blocked(_)), "{e:?}");
}
