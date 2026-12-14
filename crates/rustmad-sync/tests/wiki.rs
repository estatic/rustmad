mod common;
use common::fake_wiki::{self, Shared};
use common::{pair_fixed, serve_with, KEY};
use rustmad_sync::merge::three_way;
use rustmad_sync::peer::Role;
use rustmad_sync::sign::Conn;
use rustmad_sync::wiki::{self, PeerWiki, WikiClient};
use std::path::PathBuf;

struct Pair {
    local: WikiClient,
    ld: Shared,
    peer: PeerWiki,
    pd: Shared,
    data: PathBuf,
    _n: common::Node,
}

async fn pair() -> Pair {
    let (lu, ld) = fake_wiki::start().await;
    let (pu, pd) = fake_wiki::start().await;
    let n = serve_with("home", &format!("wiki_url = \"{pu}\"\n")).await;
    pair_fixed(&n);
    let conn = Conn {
        client: reqwest::Client::new(),
        base: n.base.clone(),
        key: KEY,
        from: Role::Joiner,
        offset: 0,
    };
    Pair {
        local: WikiClient::new(reqwest::Client::new(), &lu),
        ld,
        peer: PeerWiki::new(conn),
        pd,
        data: tempfile::tempdir().unwrap().keep(),
        _n: n,
    }
}

async fn run(p: &Pair) -> wiki::WikiReport {
    wiki::sync(&p.local, &p.peer, "laptop", "home", &p.data)
        .await
        .unwrap()
}

#[test]
fn merge_clean_and_conflict() {
    let m = three_way("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n", "home", "laptop");
    assert_eq!((m.text.as_str(), m.conflict), ("A\nb\nC\n", false));
    let m = three_way("a\nb\n", "x\nb\n", "y\nb\n", "home", "laptop");
    assert!(m.conflict);
    assert!(
        m.text.contains("> **Version from home:**\n> x\n"),
        "{}",
        m.text
    );
    assert!(
        m.text.contains("> **Version from laptop:**\n> y\n"),
        "{}",
        m.text
    );
    assert!(m.text.ends_with("b\n"), "{}", m.text);
    assert!(!m.text.contains("<<<<<<<"));
}

#[tokio::test]
async fn first_sync_copies_pages_both_ways() {
    let p = pair().await;
    p.ld.lock().unwrap().set("mine", "m\n");
    p.pd.lock().unwrap().set("theirs", "t\n");
    let r = run(&p).await;
    assert_eq!(r.copied, 2);
    assert_eq!(p.ld.lock().unwrap().body("theirs"), "t\n");
    assert_eq!(p.pd.lock().unwrap().body("mine"), "m\n");
}

#[tokio::test]
async fn one_side_changed_copies_revision() {
    let p = pair().await;
    p.ld.lock().unwrap().set("x", "a\n");
    run(&p).await;
    let peer_rev = p.pd.lock().unwrap().rev("x");
    p.ld.lock().unwrap().set("x", "a\nb\n");
    let r = run(&p).await;
    assert_eq!(r.copied, 1);
    assert_eq!(p.pd.lock().unwrap().body("x"), "a\nb\n");
    assert_eq!(p.pd.lock().unwrap().rev("x"), peer_rev + 1);
    // Nothing changed since: nothing written.
    let puts = (p.ld.lock().unwrap().puts, p.pd.lock().unwrap().puts);
    let r = run(&p).await;
    assert_eq!((r.copied, r.merged), (0, 0));
    assert_eq!(puts, (p.ld.lock().unwrap().puts, p.pd.lock().unwrap().puts));
}

#[tokio::test]
async fn clean_merge_makes_one_revision_on_both() {
    let p = pair().await;
    p.ld.lock().unwrap().set("x", "a\nb\nc\n");
    run(&p).await;
    let (lr, pr) = (p.ld.lock().unwrap().rev("x"), p.pd.lock().unwrap().rev("x"));
    p.ld.lock().unwrap().set("x", "A\nb\nc\n");
    p.pd.lock().unwrap().set("x", "a\nb\nC\n");
    let r = run(&p).await;
    assert_eq!(r.merged, 1);
    assert!(r.conflicts.is_empty());
    assert_eq!(p.ld.lock().unwrap().body("x"), "A\nb\nC\n");
    assert_eq!(p.pd.lock().unwrap().body("x"), "A\nb\nC\n");
    assert_eq!(p.ld.lock().unwrap().rev("x"), lr + 2);
    assert_eq!(p.pd.lock().unwrap().rev("x"), pr + 2);
    assert!(p
        .ld
        .lock()
        .unwrap()
        .identities
        .iter()
        .any(|i| i == "merged from home"));
}

#[tokio::test]
async fn conflict_keeps_both_and_lists_page() {
    let p = pair().await;
    p.ld.lock().unwrap().set("x", "a\nb\n");
    run(&p).await;
    p.ld.lock().unwrap().set("x", "mine\nb\n");
    p.pd.lock().unwrap().set("x", "theirs\nb\n");
    let r = run(&p).await;
    assert_eq!(r.conflicts, ["x"]);
    let body = p.ld.lock().unwrap().body("x");
    assert!(body.contains("mine") && body.contains("theirs"), "{body}");
    assert_eq!(body, p.pd.lock().unwrap().body("x"));
    let check = std::fs::read_to_string(p.data.join("wiki-check.json")).unwrap();
    assert!(check.contains("\"x\""), "{check}");
}

#[tokio::test]
async fn same_slug_created_on_both_merges_with_empty_base() {
    let p = pair().await;
    p.ld.lock().unwrap().set("x", "mine\n");
    p.pd.lock().unwrap().set("x", "theirs\n");
    p.ld.lock().unwrap().set("same", "s\n");
    p.pd.lock().unwrap().set("same", "s\n");
    let r = run(&p).await;
    assert_eq!(r.conflicts, ["x"]);
    let body = p.ld.lock().unwrap().body("x");
    assert!(body.contains("mine") && body.contains("theirs"), "{body}");
    // Equal pages are not written again.
    assert_eq!(p.ld.lock().unwrap().rev("same"), 1);
    assert_eq!(p.pd.lock().unwrap().rev("same"), 1);
}

#[tokio::test]
async fn base_not_advanced_when_peer_put_fails() {
    let p = pair().await;
    p.ld.lock().unwrap().set("x", "a\n");
    run(&p).await;
    p.ld.lock().unwrap().set("x", "a\nb\n");
    p.pd.lock().unwrap().fail_put = true;
    let r = run(&p).await;
    assert_eq!(r.failed, ["x"]);
    p.pd.lock().unwrap().fail_put = false;
    let r = run(&p).await;
    assert_eq!(r.copied, 1);
    assert_eq!(p.pd.lock().unwrap().body("x"), "a\nb\n");
}

#[tokio::test]
async fn html_in_pages_survives_the_trip() {
    let p = pair().await;
    p.ld.lock().unwrap().set("x", "<b>&amp; \"q\" 'a'</b>\n");
    run(&p).await;
    assert_eq!(p.pd.lock().unwrap().body("x"), "<b>&amp; \"q\" 'a'</b>\n");
}

#[tokio::test]
async fn peer_wiki_routes_need_signature() {
    let p = pair().await;
    let r = reqwest::get(format!("{}/sync/wiki/pages", p._n.base))
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

/// A node with its own wiki, and a signed conn to it.
async fn wiki_node(name: &str) -> (common::Node, Shared, WikiClient, PeerWiki) {
    let (u, d) = fake_wiki::start().await;
    let n = serve_with(name, &format!("wiki_url = \"{u}\"\n")).await;
    pair_fixed(&n);
    let conn = Conn {
        client: reqwest::Client::new(),
        base: n.base.clone(),
        key: KEY,
        from: Role::Joiner,
        offset: 0,
    };
    (
        n,
        d,
        WikiClient::new(reqwest::Client::new(), &u),
        PeerWiki::new(conn),
    )
}

#[tokio::test]
async fn edit_after_the_other_node_merged_is_a_copy_not_a_conflict() {
    let (laptop, ld, lw, to_laptop) = wiki_node("laptop").await;
    let (home, hd, hw, to_home) = wiki_node("home").await;
    hd.lock().unwrap().set("x", "a\nb\nc\n");
    // The laptop pulls the page (only the laptop keeps a base), then edits it.
    let r = wiki::sync(&lw, &to_home, "laptop", "home", &laptop.state.cfg.data_dir)
        .await
        .unwrap();
    assert_eq!(r.copied, 1);
    ld.lock().unwrap().set("x", "a\nB\nc\n");
    // The home node runs next: no base of its own, the laptop's base says what was agreed.
    let r = wiki::sync(&hw, &to_laptop, "home", "laptop", &home.state.cfg.data_dir)
        .await
        .unwrap();
    assert!(r.conflicts.is_empty(), "{r:?}");
    assert_eq!(r.copied, 1, "{r:?}");
    assert_eq!(hd.lock().unwrap().body("x"), "a\nB\nc\n");
}

#[tokio::test]
async fn peer_wiki_base_route_needs_signature() {
    let (n, _d, _w, _c) = wiki_node("home").await;
    let r = reqwest::get(format!("{}/sync/wiki/base?slug=x", n.base))
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}
