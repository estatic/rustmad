//! Runtime settings of the BBS (`<state_dir>/settings.json`). The UI changes them; the BBS
//! reads them on every message, so a change needs no restart.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Who gets an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Only nodes from the allow list.
    Allowlist,
    /// Every node; nodes outside the list search public sources only.
    Open,
}

/// Meshtastic node number, written `!0a1b2c3d`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl std::fmt::Display for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "!{:08x}", self.0)
    }
}

impl std::str::FromStr for NodeId {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s
            .strip_prefix('!')
            .filter(|h| h.len() == 8)
            .ok_or_else(|| format!("node id {s:?}: expected !xxxxxxxx"))?;
        u32::from_str_radix(hex, 16)
            .map(NodeId)
            .map_err(|_| format!("node id {s:?}: expected !xxxxxxxx"))
    }
}

impl Serialize for NodeId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for NodeId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub mode: Mode,
    pub allow: Vec<NodeId>,
    /// Public key (hex) of each allowed node, pinned on its first PKI message.
    pub pins: std::collections::BTreeMap<NodeId, String>,
    pub per_node_interval_secs: u64,
    pub packets_per_min: u32,
    pub max_packets: usize,
    pub packet_gap_secs: u64,
    pub packet_bytes: usize,
    pub session_ttl_secs: u64,
    pub log_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: Mode::Allowlist,
            allow: Vec::new(),
            pins: std::collections::BTreeMap::new(),
            per_node_interval_secs: 30,
            packets_per_min: 6,
            max_packets: 3,
            packet_gap_secs: 5,
            packet_bytes: 200,
            session_ttl_secs: 1800,
            log_days: 30,
        }
    }
}

/// Settings in memory and on disk.
pub struct Store {
    path: PathBuf,
    current: RwLock<Settings>,
}

impl Store {
    /// No file — defaults. A broken file — defaults and a warning.
    pub fn open(state_dir: &Path) -> Store {
        let path = state_dir.join("settings.json");
        let current = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                eprintln!("rustmad-mesh: {}: {e}; using defaults", path.display());
                Settings::default()
            }),
            Err(_) => Settings::default(),
        };
        Store {
            path,
            current: RwLock::new(current),
        }
    }

    pub fn get(&self) -> Settings {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replaces the settings (see [`Store::update`]).
    pub fn set(&self, s: Settings) -> std::io::Result<()> {
        self.update(|cur| *cur = s).map(|_| ())
    }

    /// Reads, changes and saves the settings under one write lock, so two writers
    /// (the page and a key pin) never lose each other's change. The file is written
    /// atomically (temp file + rename) before the new settings switch on.
    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> std::io::Result<Settings> {
        let mut cur = self.current.write().unwrap_or_else(|e| e.into_inner());
        let mut next = cur.clone();
        f(&mut next);
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&next)?)?;
        std::fs::rename(&tmp, &self.path)?;
        *cur = next.clone();
        Ok(next)
    }
}
