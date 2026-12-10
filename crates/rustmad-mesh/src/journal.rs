//! `bbs.log`: one JSON line per direct message — who, what, what came of it.
//! Entries older than `keep_days` are dropped on open and once a day.

use crate::gate::Reason;
use crate::settings::NodeId;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const DAY: u64 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Llm,
    Search,
    Nothing,
    CoreDown,
    Help,
    Empty,
    More,
    Continue,
    NoSession,
    Ignored(Reason),
    RateLimited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds.
    pub ts: u64,
    pub from: NodeId,
    /// The node is on the allow list.
    pub allowed: bool,
    pub command: String,
    pub outcome: Outcome,
    pub packets: u32,
    pub ms: u64,
}

pub type Listener = Box<dyn Fn(&Entry) + Send + Sync>;

pub struct Journal {
    listener: std::sync::OnceLock<Listener>,
    path: PathBuf,
    keep_days: u32,
    /// Unix seconds of the last prune.
    pruned: Mutex<u64>,
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn read(path: &Path) -> Vec<Entry> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

impl Journal {
    pub fn open(state_dir: &Path, keep_days: u32) -> std::io::Result<Journal> {
        std::fs::create_dir_all(state_dir)?;
        let j = Journal {
            listener: std::sync::OnceLock::new(),
            path: state_dir.join("bbs.log"),
            keep_days,
            pruned: Mutex::new(0),
        };
        j.prune()?;
        Ok(j)
    }

    /// Rewrites the file without old and broken lines.
    fn prune(&self) -> std::io::Result<()> {
        let now = unix_now();
        let cutoff = now.saturating_sub(u64::from(self.keep_days) * DAY);
        let keep: Vec<Entry> = read(&self.path)
            .into_iter()
            .filter(|e| e.ts >= cutoff)
            .collect();
        let mut out = String::new();
        for e in &keep {
            out.push_str(&serde_json::to_string(e).unwrap_or_default());
            out.push('\n');
        }
        let tmp = self.path.with_extension("log.tmp");
        std::fs::write(&tmp, out)?;
        std::fs::rename(&tmp, &self.path)?;
        *self.pruned.lock().unwrap_or_else(|e| e.into_inner()) = now;
        Ok(())
    }

    /// Called after every appended entry (the MQTT `request` event). Set once.
    pub fn set_listener(&self, f: Listener) {
        let _ = self.listener.set(f);
    }

    /// Appends one line. A write error goes to stderr: the BBS keeps working.
    pub fn append(&self, e: &Entry) {
        if let Some(f) = self.listener.get() {
            f(e);
        }
        let due = {
            let last = *self.pruned.lock().unwrap_or_else(|e| e.into_inner());
            unix_now().saturating_sub(last) >= DAY
        };
        if due {
            if let Err(err) = self.prune() {
                eprintln!("rustmad-mesh: journal prune: {err}");
            }
        }
        let line = serde_json::to_string(e).unwrap_or_default();
        let res = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut f| writeln!(f, "{line}"));
        if let Err(err) = res {
            eprintln!("rustmad-mesh: journal {}: {err}", self.path.display());
        }
    }

    /// The last `n` entries, oldest first.
    pub fn tail(&self, n: usize) -> Vec<Entry> {
        let all = read(&self.path);
        let skip = all.len().saturating_sub(n);
        all.into_iter().skip(skip).collect()
    }
}
