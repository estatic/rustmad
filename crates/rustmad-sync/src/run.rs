//! A sync run. This node **pulls** what it lacks from the peer, kind by kind, then asks
//! the peer to pull from it (`POST /sync/run`), so a run is two-way. Nothing is deleted
//! anywhere. One run at a time; progress at `/api/state` and in the log every 5 %.

use crate::index::{self, Core};
use crate::manifest::Item;
use crate::maps::{self, Maps};
use crate::receive::{fetch_item, peer_items, ReceiveError};
use crate::sign::Conn;
use crate::wiki::{self, PeerWiki, WikiClient};
use crate::AppState;
use serde::Serialize;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The fixed part of a run, in order; configured kinds beyond these follow.
pub const ORDER: [&str; 6] = ["models", "books", "uploads", "index", "maps", "wiki"];
/// Free space kept after a kind is copied.
pub const RESERVE: u64 = 256 << 20;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Progress {
    /// `idle`, `running`, `done`, `failed`.
    pub state: String,
    pub kind: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub percent: f64,
    pub eta_secs: Option<u64>,
    pub error: Option<String>,
    /// End of the last run (unix seconds).
    pub last_run: Option<u64>,
    pub last_report: Option<RunReport>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct KindReport {
    pub kind: String,
    pub copied: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RunReport {
    pub kinds: Vec<KindReport>,
    pub index: Option<String>,
    pub maps: Option<String>,
    pub wiki: Option<String>,
    /// Pages with a wiki conflict.
    pub wiki_check: Vec<String>,
    /// `started`, `busy`, or the error, when the peer was asked to pull.
    pub peer_asked: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct Busy;

pub struct Runner {
    busy: AtomicBool,
    /// `data_dir/run.lock`, held while a run is busy: one run per node, the CLI included.
    lock: Mutex<Option<std::fs::File>>,
    progress: Mutex<Progress>,
    /// Test hook: the free bytes the disk check sees.
    pub free_override: Mutex<Option<u64>>,
}

impl Default for Runner {
    fn default() -> Self {
        Runner {
            busy: AtomicBool::new(false),
            lock: Mutex::new(None),
            progress: Mutex::new(Progress {
                state: "idle".into(),
                ..Default::default()
            }),
            free_override: Mutex::new(None),
        }
    }
}

impl Runner {
    pub fn progress(&self) -> Progress {
        self.progress.lock().unwrap().clone()
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    fn take(&self, data_dir: &std::path::Path) -> Result<(), Busy> {
        use fs4::fs_std::FileExt;
        self.busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| Busy)?;
        // Another process (the installer's migration, or the daemon) may run on the same data.
        let f = std::fs::create_dir_all(data_dir)
            .and_then(|_| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(data_dir.join("run.lock"))
            })
            .and_then(|f| f.try_lock_exclusive().map(|ok| ok.then_some(f)));
        match f {
            Ok(Some(f)) => {
                *self.lock.lock().unwrap() = Some(f);
                Ok(())
            }
            _ => {
                self.busy.store(false, Ordering::SeqCst);
                Err(Busy)
            }
        }
    }

    /// Starts a run in the background. `kinds`: None — all.
    pub fn start(
        &self,
        state: Arc<AppState>,
        kinds: Option<Vec<String>>,
        ask_peer: bool,
    ) -> Result<(), Busy> {
        self.take(&state.cfg.data_dir)?;
        self.begin();
        tokio::spawn(async move {
            run_taken(&state, kinds, ask_peer).await;
        });
        Ok(())
    }

    fn begin(&self) {
        let mut p = self.progress.lock().unwrap();
        let (last_run, last_report) = (p.last_run, p.last_report.take());
        *p = Progress {
            state: "running".into(),
            last_run,
            last_report,
            ..Default::default()
        };
    }

    fn set(&self, f: impl FnOnce(&mut Progress)) {
        f(&mut self.progress.lock().unwrap());
    }

    fn free(&self, dir: &std::path::Path) -> u64 {
        if let Some(f) = *self.free_override.lock().unwrap() {
            return f;
        }
        let mut d = dir.to_path_buf();
        // The folder may not exist yet: ask its nearest parent.
        while !d.exists() {
            if !d.pop() {
                return 0;
            }
        }
        fs4::available_space(&d).unwrap_or(0)
    }
}

/// Runs once and waits (the CLI and tests). A busy runner gives an error report.
pub async fn run_once(
    state: &Arc<AppState>,
    kinds: Option<Vec<String>>,
    ask_peer: bool,
) -> RunReport {
    if state.runner.take(&state.cfg.data_dir).is_err() {
        return RunReport {
            error: Some("a sync run is busy".into()),
            ..Default::default()
        };
    }
    state.runner.begin();
    run_taken(state, kinds, ask_peer).await
}

/// Clears the busy flag on every exit, a panic included.
struct Release<'a>(&'a Runner);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        // Closing the file drops the lock.
        self.0.lock.lock().unwrap().take();
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

async fn run_taken(state: &Arc<AppState>, kinds: Option<Vec<String>>, ask_peer: bool) -> RunReport {
    let _release = Release(&state.runner);
    let rep = run_inner(state, kinds, ask_peer).await;
    let now = crate::peer::now_secs();
    state.runner.set(|p| {
        p.state = if rep.error.is_some() {
            "failed"
        } else {
            "done"
        }
        .into();
        p.error = rep.error.clone();
        p.eta_secs = None;
        p.last_run = Some(now);
        p.last_report = Some(rep.clone());
    });
    match &rep.error {
        Some(e) => eprintln!("sync: run failed: {e}"),
        None => eprintln!("sync: run done"),
    }
    rep
}

/// A connection to the paired peer with the clock offset learned.
pub async fn connect(state: &AppState) -> Result<Conn, String> {
    connect_from(state, 0).await
}

/// As [`connect`], starting from `offset` seconds (tests).
pub async fn connect_from(state: &AppState, offset: i64) -> Result<Conn, String> {
    let p = crate::peer::load(&state.cfg.peer_file).ok_or("no paired node")?;
    conn_to(&p, offset).await
}

/// A connection to `p` (its pinned certificate), the clock offset learned by a ping.
pub async fn conn_to(p: &crate::peer::Peer, offset: i64) -> Result<Conn, String> {
    let (client, _) = crate::tls::client(p.cert_sha256);
    let mut c = Conn {
        client,
        base: p.url.trim_end_matches('/').to_string(),
        key: p.key,
        from: p.role,
        offset,
    };
    for _ in 0..2 {
        let r = c
            .req(reqwest::Method::GET, "/sync/ping", b"")
            .send()
            .await
            .map_err(|e| format!("peer {}: {e}", p.name))?;
        if r.status().is_success() {
            return Ok(c);
        }
        let code = r.status();
        let v: serde_json::Value = r.json().await.unwrap_or_default();
        match (v["error"].as_str(), v["now"].as_i64()) {
            (Some("clock"), Some(now)) => c.offset = now - crate::sign::now(),
            _ => return Err(format!("peer {}: HTTP {code} {}", p.name, v["error"])),
        }
    }
    Err(format!("peer {}: the clocks do not agree", p.name))
}

/// Asks the peer to pull from this node (it does not ask back).
pub async fn ask_peer_to_run(state: &AppState) -> String {
    let c = match connect(state).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    match c.req(reqwest::Method::POST, "/sync/run", b"").send().await {
        Ok(r) if r.status().is_success() => "started".into(),
        Ok(r) if r.status() == reqwest::StatusCode::CONFLICT => "busy".into(),
        Ok(r) => format!("HTTP {}", r.status()),
        Err(e) => e.to_string(),
    }
}

fn steps(state: &AppState) -> Vec<String> {
    let mut out: Vec<String> = ORDER.iter().map(|s| s.to_string()).collect();
    for k in &state.cfg.kinds {
        if !out.contains(&k.kind) {
            out.push(k.kind.clone());
        }
    }
    out
}

async fn run_inner(state: &Arc<AppState>, kinds: Option<Vec<String>>, ask_peer: bool) -> RunReport {
    let mut rep = RunReport::default();
    let all = steps(state);
    let kinds = kinds.or_else(|| default_kinds(&state.cfg.data_dir));
    let want: Vec<String> = match kinds {
        None => all.clone(),
        Some(k) => {
            if let Some(bad) = k.iter().find(|k| !all.contains(k)) {
                rep.error = Some(format!("unknown kind: {bad}"));
                return rep;
            }
            all.iter().filter(|s| k.contains(s)).cloned().collect()
        }
    };
    let conn = match connect(state).await {
        Ok(c) => c,
        Err(e) => {
            rep.error = Some(e);
            return rep;
        }
    };
    let peer_name = crate::peer::load(&state.cfg.peer_file)
        .map(|p| p.name)
        .unwrap_or_default();
    for step in &want {
        state.runner.set(|p| {
            p.kind = step.clone();
            p.done_bytes = 0;
            p.total_bytes = 0;
            p.percent = 0.0;
            p.eta_secs = None;
        });
        let r = match step.as_str() {
            "index" => index_step(state, &conn).await.map(|s| rep.index = s),
            "maps" => maps_step(state, &conn).await.map(|s| rep.maps = s),
            "wiki" => wiki_step(state, &conn, &peer_name).await.map(|s| {
                if let Some((text, check)) = s {
                    rep.wiki = Some(text);
                    rep.wiki_check = check;
                }
            }),
            kind => match pull_kind(state, &conn, kind).await {
                Ok(Some((kr, got))) => {
                    rep.kinds.push(kr);
                    // Kept until the core adopted them, over any number of runs.
                    if matches!(kind, "books" | "uploads") && !got.is_empty() {
                        let mut p = Pending::load(&state.cfg.data_dir);
                        p.add(kind, got);
                        p.save(&state.cfg.data_dir)
                            .map_err(|e| format!("adopt list not saved: {e}"))
                    } else {
                        Ok(())
                    }
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            },
        };
        if let Err(e) = r {
            rep.error = Some(format!("{step}: {e}"));
            return rep;
        }
    }
    // A run without the index step still hands the received files to the core.
    if !want.iter().any(|s| s == "index") {
        if let Err(e) = adopt_new(state).await {
            rep.error = Some(format!("index: {e}"));
            return rep;
        }
    }
    if ask_peer {
        rep.peer_asked = Some(ask_peer_to_run(state).await);
    }
    rep
}

/// Copies the items of `kind` this node lacks. None: the kind is not configured here.
async fn pull_kind(
    state: &AppState,
    conn: &Conn,
    kind: &str,
) -> Result<Option<(KindReport, Vec<String>)>, String> {
    let Some(k) = state.cfg.kinds.iter().find(|k| k.kind == kind).cloned() else {
        return Ok(None);
    };
    let theirs = peer_items(conn, kind).await?;
    let cache = state.cfg.data_dir.join(format!("hash-cache-{kind}.json"));
    let k2 = k.clone();
    let ours = tokio::task::spawn_blocking(move || crate::http::list_kind(&k2, &cache))
        .await
        .map_err(|e| e.to_string())?
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(vec![])
            } else {
                Err(e)
            }
        })
        .map_err(|e| format!("scan: {e}"))?;
    let have: BTreeSet<String> = ours.into_iter().map(|i| i.id).collect();
    let need: Vec<Item> = theirs
        .into_iter()
        .filter(|i| !have.contains(&i.id))
        .collect();
    let total: u64 = need.iter().fold(0u64, |a, i| a.saturating_add(i.size));
    let free = state.runner.free(&k.dir);
    if total > 0 && total.saturating_add(RESERVE) > free {
        return Err(format!(
            "not enough disk space: need {} MB, free {} MB",
            total.saturating_add(RESERVE) >> 20,
            free >> 20
        ));
    }
    let started = Instant::now();
    let mut done = 0u64;
    let mut last_log = 0u64;
    let mut got = Vec::new();
    state.runner.set(|p| p.total_bytes = total);
    for it in &need {
        match fetch_item(conn, it, &k.dir, state.cfg.rate_limit_mbps).await {
            Ok(_) => got.push(it.id.clone()),
            Err(ReceiveError::Exists) => continue,
            Err(e) => {
                if matches!(e, ReceiveError::DiskFull) {
                    let _ = std::fs::remove_file(format!("{}.part", k.dir.join(&it.id).display()));
                }
                return Err(format!("{}: {e}", it.id));
            }
        }
        done = done.saturating_add(it.size).min(total);
        let pct = if total == 0 {
            100.0
        } else {
            done as f64 * 100.0 / total as f64
        };
        let secs = started.elapsed().as_secs_f64();
        let eta =
            (done > 0).then(|| (total.saturating_sub(done) as f64 * secs / done as f64) as u64);
        state.runner.set(|p| {
            p.done_bytes = done;
            p.percent = (pct * 10.0).round() / 10.0;
            p.eta_secs = eta;
        });
        if pct as u64 >= last_log + 5 || done == total {
            last_log = pct as u64;
            eprintln!(
                "sync: {kind} {done}/{total} {:.0}% ETA {}s",
                pct,
                eta.unwrap_or(0)
            );
        }
    }
    if total == 0 {
        state.runner.set(|p| p.percent = 100.0);
    }
    let kr = KindReport {
        kind: kind.to_string(),
        copied: got.len(),
        bytes: done,
    };
    Ok(Some((kr, got)))
}

/// Received books and uploads not yet adopted by the core (`data_dir/adopt-pending.json`).
#[derive(Default, Serialize, serde::Deserialize)]
struct Pending {
    books: Vec<String>,
    uploads: Vec<String>,
}

const PENDING: &str = "adopt-pending.json";

impl Pending {
    fn load(dir: &std::path::Path) -> Pending {
        std::fs::read(dir.join(PENDING))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn add(&mut self, kind: &str, got: Vec<String>) {
        let v = if kind == "books" {
            &mut self.books
        } else {
            &mut self.uploads
        };
        for g in got {
            if !v.contains(&g) {
                v.push(g);
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.books.is_empty() && self.uploads.is_empty()
    }

    fn save(&self, dir: &std::path::Path) -> std::io::Result<()> {
        let p = dir.join(PENDING);
        if self.is_empty() {
            return match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::create_dir_all(dir)?;
        let t = dir.join(format!("{PENDING}.tmp"));
        std::fs::write(&t, serde_json::to_vec(self).unwrap_or_default())?;
        std::fs::rename(t, p)
    }
}

fn core_of(state: &AppState) -> Option<Core> {
    (!state.cfg.core_url.is_empty()).then(|| {
        Core::new(
            state.http.clone(),
            &state.cfg.core_url,
            &state.cfg.core_token,
        )
    })
}

/// Adopts the pending files as new (the core indexes them), then clears the list.
async fn adopt_new(state: &AppState) -> Result<(), String> {
    let Some(core) = core_of(state) else {
        return Ok(());
    };
    let p = Pending::load(&state.cfg.data_dir);
    for f in p.books.iter().chain(&p.uploads) {
        core.adopt(f, false).await?;
    }
    Pending::default()
        .save(&state.cfg.data_dir)
        .map_err(|e| format!("adopt list not cleared: {e}"))
}

async fn index_step(state: &AppState, conn: &Conn) -> Result<Option<String>, String> {
    let Some(core) = core_of(state) else {
        return Ok(None);
    };
    let p = Pending::load(&state.cfg.data_dir);
    let r = index::sync(conn, &core, &p.uploads).await?;
    // Points of received books come only with the same model: else index them here.
    if r.skipped.is_some() {
        for b in &p.books {
            core.adopt(b, false).await?;
        }
    }
    Pending::default()
        .save(&state.cfg.data_dir)
        .map_err(|e| format!("adopt list not cleared: {e}"))?;
    Ok(Some(match &r.skipped {
        Some(why) => why.clone(),
        None => format!(
            "{} series, {} points new, {} merged",
            r.series_copied, r.points_inserted, r.points_merged
        ),
    }))
}

async fn maps_step(state: &AppState, conn: &Conn) -> Result<Option<String>, String> {
    let Some(k) = state.cfg.kinds.iter().find(|k| k.kind == "maps") else {
        return Ok(None);
    };
    if state.cfg.maps_url.is_empty() {
        return Ok(None);
    }
    let m = Maps::new(
        state.http.clone(),
        &state.cfg.maps_url,
        &state.cfg.maps_token,
    );
    let r = maps::sync(conn, &m, &k.dir, state.cfg.rate_limit_mbps).await?;
    let mut s = match &r.skipped {
        Some(why) => why.clone(),
        None => format!("{} regions copied", r.regions_copied.len()),
    };
    if !r.regions_without_road_data.is_empty() {
        s.push_str(&format!(
            "; maps differ: no road data for {}",
            r.regions_without_road_data.join(", ")
        ));
    }
    Ok(Some(s))
}

async fn wiki_step(
    state: &AppState,
    conn: &Conn,
    peer_name: &str,
) -> Result<Option<(String, Vec<String>)>, String> {
    if state.cfg.wiki_url.is_empty() {
        return Ok(None);
    }
    let local = WikiClient::new(state.http.clone(), &state.cfg.wiki_url);
    let peer = PeerWiki::new(conn.clone());
    let r = wiki::sync(
        &local,
        &peer,
        &state.cfg.node_name,
        peer_name,
        &state.cfg.data_dir,
    )
    .await?;
    let mut s = format!("{} copied, {} merged", r.copied, r.merged);
    if !r.failed.is_empty() {
        s.push_str(&format!(", {} left for the next run", r.failed.len()));
    }
    Ok(Some((s, r.conflicts)))
}

/// One schedule step: start a run when the paired peer answers `/.well-known/rustmad`
/// within 2 s with its own name. Returns `no peer`, `unreachable`, `another node`,
/// `busy` or `started`.
pub async fn tick(state: &Arc<AppState>) -> &'static str {
    let Some(p) = crate::peer::load(&state.cfg.peer_file) else {
        return "no peer";
    };
    let (client, _) = crate::tls::client(p.cert_sha256);
    let url = p.url.trim_end_matches('/');
    match crate::cli::probe(&client, url, std::time::Duration::from_secs(2)).await {
        Ok(v) if v["name"].as_str() == Some(p.name.as_str()) => {}
        Ok(_) => return "another node",
        Err(_) => return "unreachable",
    }
    match state.runner.start(state.clone(), None, true) {
        Ok(()) => "started",
        Err(Busy) => "busy",
    }
}

/// Runs [`tick`] every `schedule_mins` (0: off).
pub async fn schedule(state: Arc<AppState>) {
    let mins = state.cfg.schedule_mins;
    if mins == 0 {
        return;
    }
    let mut every = tokio::time::interval(std::time::Duration::from_secs(mins * 60));
    every.tick().await;
    loop {
        every.tick().await;
        let r = tick(&state).await;
        if r != "no peer" {
            eprintln!("sync: schedule: {r}");
        }
    }
}

const DEFAULT_KINDS: &str = "kinds.json";

/// Keeps the kinds chosen at the migration as the default of later runs
/// (`None` — all kinds). Written in `data_dir`.
pub fn save_default_kinds(dir: &std::path::Path, kinds: Option<&[String]>) -> std::io::Result<()> {
    let p = dir.join(DEFAULT_KINDS);
    match kinds {
        None => match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
        Some(k) => {
            std::fs::create_dir_all(dir)?;
            std::fs::write(&p, serde_json::to_vec(k).unwrap_or_default())
        }
    }
}

/// The kinds saved by [`save_default_kinds`]; None — all.
fn default_kinds(dir: &std::path::Path) -> Option<Vec<String>> {
    let b = std::fs::read(dir.join(DEFAULT_KINDS)).ok()?;
    serde_json::from_slice(&b).ok()
}
