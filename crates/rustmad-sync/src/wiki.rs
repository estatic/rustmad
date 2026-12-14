//! The wiki part of a sync run: pages of both sausagewiki instances are matched by slug
//! and merged three-way against the text both nodes last agreed on (the base, kept in
//! `<data_dir>/wiki-base/<slug>.json`). A base moves only after both nodes hold the
//! result. Pages with a conflict keep both versions and are listed in
//! `<data_dir>/wiki-check.json`. Nothing is deleted.

use crate::merge::three_way;
use crate::sign::Conn;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub slug: String,
    pub title: String,
    pub revision: i32,
    pub body: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PutResult {
    pub slug: String,
    pub revision: i32,
}

/// A page edit: `base_revision` None creates the page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Put {
    pub base_revision: Option<i32>,
    pub title: String,
    pub body: String,
    pub identity: String,
}

pub trait Wiki {
    fn list(&self) -> impl Future<Output = Result<Vec<String>, String>> + Send;
    fn get(&self, slug: &str) -> impl Future<Output = Result<Page, String>> + Send;
    fn put(&self, slug: &str, p: &Put) -> impl Future<Output = Result<PutResult, String>> + Send;
    /// The base this side keeps for its page `slug` (only the peer side answers).
    fn base(&self, _slug: &str) -> impl Future<Output = Result<Option<Base>, String>> + Send {
        async { Ok(None) }
    }
}

/// A sausagewiki slug: `a-z 0-9 -`, at most 200; empty is the front page.
pub fn valid_slug(s: &str) -> bool {
    s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#x2F;", "/")
        .replace("&amp;", "&")
}

/// The text after `start` up to `end`.
fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)?;
    Some(&s[i..i + j])
}

/// The own sausagewiki (plain HTTP inside the node).
#[derive(Clone)]
pub struct WikiClient {
    client: reqwest::Client,
    url: String,
}

impl WikiClient {
    pub fn new(client: reqwest::Client, url: &str) -> WikiClient {
        WikiClient {
            client,
            url: url.trim_end_matches('/').to_string(),
        }
    }

    async fn text(&self, path: &str) -> Result<String, String> {
        let r = self
            .client
            .get(format!("{}{path}", self.url))
            .send()
            .await
            .map_err(|e| format!("wiki: {e}"))?;
        if !r.status().is_success() {
            return Err(format!("wiki: HTTP {} for {path}", r.status()));
        }
        r.text().await.map_err(|e| format!("wiki: {e}"))
    }
}

impl Wiki for WikiClient {
    async fn list(&self) -> Result<Vec<String>, String> {
        let html = self.text("/_sitemap").await?;
        let mut out = BTreeSet::new();
        for part in html.split("<li><a href=\"").skip(1) {
            let Some(end) = part.find('"') else { continue };
            let link = unescape(&part[..end]);
            let slug = if link == "." { String::new() } else { link };
            if valid_slug(&slug) {
                out.insert(slug);
            }
        }
        Ok(out.into_iter().collect())
    }

    async fn get(&self, slug: &str) -> Result<Page, String> {
        let html = self.text(&format!("/{slug}?edit")).await?;
        let bad = || format!("wiki: page {slug:?}: unexpected HTML");
        let title = between(&html, "name=title value=\"", "\"").ok_or_else(bad)?;
        let rev = between(&html, "name=base_revision value=\"", "\"").ok_or_else(bad)?;
        let after = html.split_once("name=body").ok_or_else(bad)?.1;
        let body = between(after, ">", "</textarea>").ok_or_else(bad)?;
        Ok(Page {
            slug: slug.to_string(),
            title: unescape(title),
            revision: rev.parse().map_err(|_| bad())?,
            body: unescape(body),
        })
    }

    async fn put(&self, slug: &str, p: &Put) -> Result<PutResult, String> {
        let base = p.base_revision.map_or("NEW".to_string(), |r| r.to_string());
        let form = [
            ("base_revision", base.as_str()),
            ("title", &p.title),
            ("body", &p.body),
        ];
        let r = self
            .client
            .put(format!("{}/{slug}", self.url))
            .header("x-identity", &p.identity)
            .form(&form)
            .send()
            .await
            .map_err(|e| format!("wiki: {e}"))?;
        if !r.status().is_success() {
            return Err(format!("wiki: HTTP {} for a put of {slug:?}", r.status()));
        }
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            conflict: bool,
            slug: String,
            revision: i32,
        }
        let a: A = r.json().await.map_err(|e| format!("wiki: {e}"))?;
        if a.conflict {
            return Err(format!("wiki: page {slug:?} changed meanwhile"));
        }
        Ok(PutResult {
            slug: a.slug,
            revision: a.revision,
        })
    }
}

/// The peer's wiki through its signed `/sync/wiki/*` routes.
pub struct PeerWiki {
    conn: Conn,
}

impl PeerWiki {
    pub fn new(conn: Conn) -> PeerWiki {
        PeerWiki { conn }
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &[u8],
    ) -> Result<T, String> {
        let r = self
            .conn
            .req(method, path, body)
            .send()
            .await
            .map_err(|e| format!("peer: {e}"))?;
        if !r.status().is_success() {
            let code = r.status();
            let t = r.text().await.unwrap_or_default();
            return Err(format!(
                "peer: HTTP {code}: {}",
                t.chars().take(200).collect::<String>()
            ));
        }
        r.json().await.map_err(|e| format!("peer: {e}"))
    }
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

impl Wiki for PeerWiki {
    async fn list(&self) -> Result<Vec<String>, String> {
        let v: Vec<String> = self
            .call(reqwest::Method::GET, "/sync/wiki/pages", b"")
            .await?;
        Ok(v.into_iter().filter(|s| valid_slug(s)).collect())
    }

    async fn get(&self, slug: &str) -> Result<Page, String> {
        let p: Page = self
            .call(
                reqwest::Method::GET,
                &format!("/sync/wiki/page?slug={}", enc(slug)),
                b"",
            )
            .await?;
        if p.slug != slug {
            return Err(format!("peer: asked {slug:?}, got {:?}", p.slug));
        }
        Ok(p)
    }

    async fn put(&self, slug: &str, p: &Put) -> Result<PutResult, String> {
        let body = serde_json::to_vec(p).map_err(|e| e.to_string())?;
        let r: PutResult = self
            .call(
                reqwest::Method::PUT,
                &format!("/sync/wiki/page?slug={}", enc(slug)),
                &body,
            )
            .await?;
        if !valid_slug(&r.slug) {
            return Err("peer: a bad slug".into());
        }
        Ok(r)
    }

    async fn base(&self, slug: &str) -> Result<Option<Base>, String> {
        let b: Option<Base> = self
            .call(
                reqwest::Method::GET,
                &format!("/sync/wiki/base?slug={}", enc(slug)),
                b"",
            )
            .await?;
        Ok(b.filter(|b| valid_slug(&b.peer_slug)))
    }
}

/// What both nodes last agreed on for one page (key: the local slug).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Base {
    pub title: String,
    pub body: String,
    pub local_rev: i32,
    pub peer_slug: String,
    pub peer_rev: i32,
}

impl Base {
    /// The same agreement seen from the other node.
    fn mirrored(self, their_slug: &str) -> Base {
        Base {
            title: self.title,
            body: self.body,
            local_rev: self.peer_rev,
            peer_slug: their_slug.to_string(),
            peer_rev: self.local_rev,
        }
    }
}

/// The base kept in `data_dir` for the local page `slug` (the `/sync/wiki/base` answer).
pub fn read_base(data_dir: &Path, slug: &str) -> Option<Base> {
    let b = std::fs::read(base_path(&data_dir.join("wiki-base"), slug)).ok()?;
    serde_json::from_slice(&b).ok()
}

fn base_path(dir: &Path, slug: &str) -> PathBuf {
    let name = if slug.is_empty() { "_front" } else { slug };
    dir.join(format!("{name}.json"))
}

fn load_bases(dir: &Path) -> BTreeMap<String, Base> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = n.strip_suffix(".json") else {
            continue;
        };
        let slug = if stem == "_front" { "" } else { stem };
        if !valid_slug(slug) {
            continue;
        }
        if let Some(b) = std::fs::read(e.path())
            .ok()
            .and_then(|r| serde_json::from_slice(&r).ok())
        {
            out.insert(slug.to_string(), b);
        }
    }
    out
}

fn save_base(dir: &Path, slug: &str, b: &Base) -> Result<(), String> {
    let p = base_path(dir, slug);
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(b).map_err(|e| e.to_string())?)
        .and_then(|_| std::fs::rename(&tmp, &p))
        .map_err(|e| format!("wiki base: {e}"))
}

#[derive(Debug, Default)]
pub struct WikiReport {
    /// Pages copied to one side (new, or changed on one side only).
    pub copied: usize,
    /// Pages changed on both sides and merged without a conflict.
    pub merged: usize,
    /// Pages merged with a conflict (both versions kept).
    pub conflicts: Vec<String>,
    /// Pages left for the next run (an error on either side).
    pub failed: Vec<String>,
}

/// One entry of `wiki-check.json`.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Check {
    pub slug: String,
    pub peer: String,
    pub at: u64,
}

struct Ctx<'a, L, P> {
    local: &'a L,
    peer: &'a P,
    our: &'a str,
    their: &'a str,
    dir: &'a Path,
}

enum Outcome {
    Same,
    Copied,
    Merged,
    Conflict(String),
}

impl<L: Wiki, P: Wiki> Ctx<'_, L, P> {
    async fn page(
        &self,
        l: Option<&str>,
        p: Option<&str>,
        base: Option<&Base>,
    ) -> Result<Outcome, String> {
        let to_peer = |title: &str, body: &str, rev| Put {
            base_revision: rev,
            title: title.into(),
            body: body.into(),
            identity: format!("merged from {}", self.our),
        };
        let to_local = |title: &str, body: &str, rev| Put {
            base_revision: rev,
            title: title.into(),
            body: body.into(),
            identity: format!("merged from {}", self.their),
        };
        let save = |ls: &str, b: Base| save_base(self.dir, ls, &b);
        match (l, p) {
            (Some(ls), None) => {
                let lp = self.local.get(ls).await?;
                let r = self
                    .peer
                    .put(ls, &to_peer(&lp.title, &lp.body, None))
                    .await?;
                save(
                    ls,
                    Base {
                        title: lp.title,
                        body: lp.body,
                        local_rev: lp.revision,
                        peer_slug: r.slug,
                        peer_rev: r.revision,
                    },
                )?;
                Ok(Outcome::Copied)
            }
            (None, Some(ps)) => {
                let pp = self.peer.get(ps).await?;
                let r = self
                    .local
                    .put(ps, &to_local(&pp.title, &pp.body, None))
                    .await?;
                save(
                    &r.slug,
                    Base {
                        title: pp.title,
                        body: pp.body,
                        local_rev: r.revision,
                        peer_slug: ps.to_string(),
                        peer_rev: pp.revision,
                    },
                )?;
                Ok(Outcome::Copied)
            }
            (Some(ls), Some(ps)) => {
                let lp = self.local.get(ls).await?;
                let pp = self.peer.get(ps).await?;
                let lc = base.is_none_or(|b| b.local_rev != lp.revision);
                let pc = base.is_none_or(|b| b.peer_rev != pp.revision);
                if !lc && !pc {
                    return Ok(Outcome::Same);
                }
                let agreed = |local_rev, peer_rev, title: String, body: String| Base {
                    title,
                    body,
                    local_rev,
                    peer_slug: ps.to_string(),
                    peer_rev,
                };
                if lp.body == pp.body {
                    save(ls, agreed(lp.revision, pp.revision, lp.title, lp.body))?;
                    return Ok(Outcome::Same);
                }
                if lc && !pc && base.is_some() {
                    let r = self
                        .peer
                        .put(ps, &to_peer(&lp.title, &lp.body, Some(pp.revision)))
                        .await?;
                    save(ls, agreed(lp.revision, r.revision, lp.title, lp.body))?;
                    return Ok(Outcome::Copied);
                }
                if pc && !lc && base.is_some() {
                    let r = self
                        .local
                        .put(ls, &to_local(&pp.title, &pp.body, Some(lp.revision)))
                        .await?;
                    save(ls, agreed(r.revision, pp.revision, pp.title, pp.body))?;
                    return Ok(Outcome::Copied);
                }
                let (bt, bb) = base.map_or(("", ""), |b| (b.title.as_str(), b.body.as_str()));
                let m = three_way(bb, &lp.body, &pp.body, self.our, self.their);
                let title = if base.is_some() && pp.title != bt && lp.title == bt {
                    pp.title.clone()
                } else {
                    lp.title.clone()
                };
                let lr = self
                    .local
                    .put(ls, &to_local(&title, &m.text, Some(lp.revision)))
                    .await?;
                let pr = self
                    .peer
                    .put(ps, &to_peer(&title, &m.text, Some(pp.revision)))
                    .await?;
                save(ls, agreed(lr.revision, pr.revision, title, m.text))?;
                Ok(if m.conflict {
                    Outcome::Conflict(ls.to_string())
                } else {
                    Outcome::Merged
                })
            }
            (None, None) => Ok(Outcome::Same),
        }
    }
}

/// `our`/`their`: node names (shown in conflict blocks and as the edit author).
pub async fn sync<L: Wiki, P: Wiki>(
    local: &L,
    peer: &P,
    our: &str,
    their: &str,
    data_dir: &Path,
) -> Result<WikiReport, String> {
    let dir = data_dir.join("wiki-base");
    std::fs::create_dir_all(&dir).map_err(|e| format!("wiki base: {e}"))?;
    let bases = load_bases(&dir);
    let ls: BTreeSet<String> = local.list().await?.into_iter().collect();
    let ps: BTreeSet<String> = peer.list().await?.into_iter().collect();
    // Pairs (local slug, peer slug): a base remembers a peer slug that differs.
    let mut pairs: Vec<(Option<String>, Option<String>)> = Vec::new();
    let mut used: BTreeSet<String> = BTreeSet::new();
    for l in &ls {
        let p = bases.get(l).map_or(l.clone(), |b| b.peer_slug.clone());
        if ps.contains(&p) && used.insert(p.clone()) {
            pairs.push((Some(l.clone()), Some(p)));
        } else {
            pairs.push((Some(l.clone()), None));
        }
    }
    for p in &ps {
        if !used.contains(p) && !bases.values().any(|b| &b.peer_slug == p && ls.contains(p)) {
            pairs.push((None, Some(p.clone())));
        }
    }
    let cx = Ctx {
        local,
        peer,
        our,
        their,
        dir: &dir,
    };
    let mut rep = WikiReport::default();
    for (l, p) in pairs {
        let name = l.clone().or(p.clone()).unwrap_or_default();
        let mut base = l.as_ref().and_then(|l| bases.get(l)).cloned();
        if let (Some(ls), Some(ps), None) = (&l, &p, &base) {
            // Only the node that merged keeps a base: take its view of the agreement.
            // A peer without the route (older) or an error: no base, as before.
            if let Ok(Some(b)) = peer.base(ps).await {
                if &b.peer_slug == ls {
                    base = Some(b.mirrored(ps));
                }
            }
        }
        match cx.page(l.as_deref(), p.as_deref(), base.as_ref()).await {
            Ok(Outcome::Same) => {}
            Ok(Outcome::Copied) => rep.copied += 1,
            Ok(Outcome::Merged) => rep.merged += 1,
            Ok(Outcome::Conflict(s)) => rep.conflicts.push(s),
            Err(e) => {
                eprintln!("rustmad-sync: wiki {name:?}: {e}");
                rep.failed.push(name);
            }
        }
    }
    if !rep.conflicts.is_empty() {
        let path = data_dir.join("wiki-check.json");
        let mut list: Vec<Check> = std::fs::read(&path)
            .ok()
            .and_then(|r| serde_json::from_slice(&r).ok())
            .unwrap_or_default();
        let at = crate::peer::now_secs();
        for s in &rep.conflicts {
            if !list.iter().any(|c| &c.slug == s) {
                list.push(Check {
                    slug: s.clone(),
                    peer: their.to_string(),
                    at,
                });
            }
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?,
        )
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("wiki check: {e}"))?;
    }
    Ok(rep)
}
