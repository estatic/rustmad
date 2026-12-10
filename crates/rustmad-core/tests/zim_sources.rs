//! ZIM sources: built-in and custom sources, collections, the catalog cache, marks.

use rustmad_core::zim_catalog::CatalogEntry;
use rustmad_core::zim_sources::{mark, Mark, SourceKind, Sources, MIRRORS};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const OPDS: &str = include_str!("fixtures/kiwix_catalog_download.xml");

const COLLECTIONS: &str = r#"
[[collection]]
id = "ru"
title_en = "Russian"
title_ru = "Русское"
books = [
  { name = "wikipedia_ru_all", flavour = "nopic" },
  { name = "no_such_book", flavour = "" },
]
"#;

/// A local catalog server; counts the requests.
async fn server(body: &'static str) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let app = axum::Router::new().fallback(move || {
        let h = h.clone();
        async move {
            h.fetch_add(1, Ordering::SeqCst);
            body
        }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}/catalog"), hits)
}

fn dir(tag: &str) -> std::path::PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "rustmad-zimsrc-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const DAY: u64 = 86_400;

#[test]
fn builtin_sources_and_mirrors() {
    let s = Sources::new(dir("list"), COLLECTIONS, "http://127.0.0.1:1/x");
    let ids: Vec<String> = s.list().into_iter().map(|x| x.id).collect();
    assert_eq!(ids, ["kiwix", "collections"]);
    assert!(MIRRORS[0].starts_with("https://download.kiwix.org/"));
    assert!(MIRRORS.len() >= 2);
}

#[test]
fn custom_source_needs_http_url() {
    let s = Sources::new(dir("url"), COLLECTIONS, "http://127.0.0.1:1/x");
    assert!(s.add("x", SourceKind::Opds, "ftp://h/x").is_err());
    assert!(s.add("", SourceKind::Opds, "https://h/x").is_err());
    let a = s.add("my", SourceKind::Dir, "https://h/zim/").unwrap();
    assert!(!a.builtin);
    // Saved: a new instance on the same folder sees it.
    let d = s.state_dir().to_path_buf();
    let s2 = Sources::new(d, COLLECTIONS, "http://127.0.0.1:1/x");
    assert!(s2.list().iter().any(|x| x.id == a.id && x.name == "my"));
    s2.remove(&a.id).unwrap();
    assert_eq!(s2.list().len(), 2);
}

#[test]
fn builtin_source_cannot_be_removed() {
    let s = Sources::new(dir("rm"), COLLECTIONS, "http://127.0.0.1:1/x");
    assert!(s.remove("kiwix").is_err());
    assert!(s.remove("collections").is_err());
}

#[tokio::test]
async fn cache_is_used_within_24h() {
    let (url, hits) = server(OPDS).await;
    let s = Sources::new(dir("cache"), COLLECTIONS, &url);
    let v = s.catalog("kiwix", false, 1000).await;
    assert_eq!(v.entries.len(), 3);
    assert_eq!(v.fetched_at, Some(1000));
    let v = s.catalog("kiwix", false, 1000 + DAY - 1).await;
    assert_eq!(v.entries.len(), 3);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    s.catalog("kiwix", false, 1000 + DAY + 1).await;
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn refresh_skips_the_cache() {
    let (url, hits) = server(OPDS).await;
    let s = Sources::new(dir("refresh"), COLLECTIONS, &url);
    s.catalog("kiwix", false, 1000).await;
    s.catalog("kiwix", true, 1001).await;
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn no_network_no_cache_gives_error_text() {
    let s = Sources::new(dir("nonet"), COLLECTIONS, "http://127.0.0.1:1/x");
    let v = s.catalog("kiwix", false, 1000).await;
    assert!(v.entries.is_empty());
    assert!(v.error.is_some());
    assert_eq!(v.fetched_at, None);
}

#[tokio::test]
async fn stale_cache_is_shown_when_network_fails() {
    let (url, _) = server(OPDS).await;
    let d = dir("stale");
    Sources::new(d.clone(), COLLECTIONS, &url)
        .catalog("kiwix", false, 1000)
        .await;
    let s = Sources::new(d, COLLECTIONS, "http://127.0.0.1:1/x");
    let v = s.catalog("kiwix", true, 1000 + 2 * DAY).await;
    assert_eq!(v.entries.len(), 3);
    assert_eq!(v.fetched_at, Some(1000));
    assert!(v.error.is_some());
}

#[tokio::test]
async fn unknown_source_is_an_error_text() {
    let s = Sources::new(dir("unknown"), COLLECTIONS, "http://127.0.0.1:1/x");
    assert!(s.catalog("nope", false, 1).await.error.is_some());
}

#[tokio::test]
async fn collection_takes_newest_date_and_lists_missing() {
    let (url, _) = server(OPDS).await;
    let s = Sources::new(dir("coll"), COLLECTIONS, &url);
    let v = s.catalog("collections", false, 1000).await;
    assert_eq!(v.groups.len(), 1);
    let g = &v.groups[0];
    assert_eq!(g.title_ru, "Русское");
    assert_eq!(g.files, ["wikipedia_ru_all_nopic_2026-11.zim"]);
    assert_eq!(g.missing, ["no_such_book"]);
    assert_eq!(v.entries.len(), 1);
    assert_eq!(v.entries[0].file, "wikipedia_ru_all_nopic_2026-11.zim");
}

#[tokio::test]
async fn opds_custom_source_is_read() {
    let (url, _) = server(OPDS).await;
    let s = Sources::new(dir("opds"), COLLECTIONS, "http://127.0.0.1:1/x");
    let a = s.add("mine", SourceKind::Opds, &url).unwrap();
    assert_eq!(s.catalog(&a.id, false, 1).await.entries.len(), 3);
}

fn entry(file: &str) -> CatalogEntry {
    let (name, date) = rustmad_core::zim_catalog::book_key(file).unwrap();
    CatalogEntry {
        name,
        title: String::new(),
        language: String::new(),
        category: String::new(),
        flavour: String::new(),
        date,
        size: Some(1),
        url: Some(format!("https://h/{file}")),
        file: file.into(),
    }
}

#[test]
fn mark_have_and_newer() {
    let lib = vec!["x_2026-01.zim".to_string(), "y_2026-11.zim".to_string()];
    assert_eq!(mark(&entry("x_2026-11.zim"), &lib), Mark::Newer);
    assert_eq!(mark(&entry("x_2026-01.zim"), &lib), Mark::Have);
    assert_eq!(mark(&entry("y_2026-05.zim"), &lib), Mark::Have);
    assert_eq!(mark(&entry("z_2026-05.zim"), &lib), Mark::None);
}

#[tokio::test]
async fn embedded_collections_parse() {
    let (url, _) = server(OPDS).await;
    let s = Sources::new(
        dir("embedded"),
        rustmad_core::zim_sources::COLLECTIONS,
        &url,
    );
    let v = s.catalog("collections", false, 1).await;
    let ids: Vec<&str> = v.groups.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(
        ids,
        ["medicine", "survival", "repair", "wikipedia-ru-nopic"]
    );
}
