//! `sync.toml` — config of the sync component.

use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG: &str = "/usr/local/etc/rustmad/sync.toml";

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Component token (≥ 32 characters), shared with the core registry.
    #[serde(default)]
    pub token: String,
    /// The name other nodes see (the host name).
    #[serde(default)]
    pub node_name: String,
    /// State: hash cache, wiki merge bases, run state.
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    /// The pair with the peer (mode 600).
    #[serde(default = "default_peer_file")]
    pub peer_file: PathBuf,
    #[serde(default)]
    pub kinds: Vec<KindCfg>,
    #[serde(default)]
    pub core_url: String,
    /// `sync_ops_token` of the core: opens only `/ops/sync/*`.
    #[serde(default)]
    pub core_token: String,
    #[serde(default)]
    pub wiki_url: String,
    #[serde(default)]
    pub maps_url: String,
    #[serde(default)]
    pub maps_token: String,
    /// Minutes between scheduled runs; 0 — only on request.
    #[serde(default = "default_schedule")]
    pub schedule_mins: u64,
    /// Receive limit in Mbit/s; 0 — none.
    #[serde(default)]
    pub rate_limit_mbps: u64,
}

/// One kind of synced data and its folder.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindCfg {
    pub kind: String,
    pub dir: PathBuf,
    /// Models only: an Ollama store to export from (a peer on Ollama).
    #[serde(default)]
    pub ollama_dir: Option<PathBuf>,
    #[serde(default)]
    pub chat_models: Vec<String>,
    #[serde(default)]
    pub embed_models: Vec<String>,
}

fn default_listen() -> String {
    "0.0.0.0:8098".into()
}
fn default_data_dir() -> PathBuf {
    PathBuf::from("/var/db/rustmad-sync")
}
fn default_peer_file() -> PathBuf {
    PathBuf::from("/var/db/rustmad-sync/peer.json")
}
fn default_schedule() -> u64 {
    60
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| format!("config: {e}"))
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("config {}: {e}", path.display()))?;
        let cfg = Self::parse(&text)?;
        if cfg.node_name.trim().is_empty() {
            return Err("config: node_name is empty".into());
        }
        if cfg.token.len() < 32 {
            return Err("config: token must have at least 32 characters".into());
        }
        Ok(cfg)
    }
}
