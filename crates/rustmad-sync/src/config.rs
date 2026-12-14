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
    /// Seconds a `/sync/manifest` request waits for the hashing of its kind; after that
    /// it answers 503 `hashing` and the hashing goes on in the background.
    #[serde(default = "default_manifest_wait")]
    pub manifest_wait_secs: u64,
    /// Receive limit in Mbit/s; 0 — none.
    #[serde(default)]
    pub rate_limit_mbps: u64,
    /// Files that hold the tokens (the installer writes them; a value inline wins).
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    #[serde(default)]
    pub core_token_file: Option<PathBuf>,
    #[serde(default)]
    pub maps_token_file: Option<PathBuf>,
    /// Address the core uses for this component (the manifest's base_url).
    #[serde(default = "default_base_url")]
    pub base_url: String,
    /// The broker for presence (the core shows "Sync" in its menu only with it).
    #[serde(default)]
    pub mqtt: Option<MqttConf>,
}

fn default_base_url() -> String {
    "http://127.0.0.1:8098".into()
}

#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MqttConf {
    pub host: String,
    #[serde(default = "default_mqtt_port")]
    pub port: u16,
    #[serde(default = "default_mqtt_user")]
    pub user: String,
    pub password: String,
}

fn default_mqtt_port() -> u16 {
    1883
}

fn default_mqtt_user() -> String {
    "rustmad".into()
}

impl MqttConf {
    pub fn to_presence(&self) -> rustmad_component::presence::MqttCfg {
        rustmad_component::presence::MqttCfg {
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            password: self.password.clone(),
        }
    }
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
fn default_manifest_wait() -> u64 {
    20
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
        let mut cfg = Self::parse(&text)?;
        let read = |f: &Option<PathBuf>, what: &str| -> Result<Option<String>, String> {
            match f {
                None => Ok(None),
                Some(p) => std::fs::read_to_string(p)
                    .map(|t| Some(t.trim().to_string()))
                    .map_err(|e| format!("config: {what} {}: {e}", p.display())),
            }
        };
        if cfg.token.is_empty() {
            cfg.token = read(&cfg.token_file, "token_file")?.unwrap_or_default();
        }
        if cfg.core_token.is_empty() {
            cfg.core_token = read(&cfg.core_token_file, "core_token_file")?.unwrap_or_default();
        }
        if cfg.maps_token.is_empty() {
            cfg.maps_token = read(&cfg.maps_token_file, "maps_token_file")?.unwrap_or_default();
        }
        if cfg.node_name.trim().is_empty() {
            return Err("config: node_name is empty".into());
        }
        if cfg.token.len() < 32 {
            return Err("config: token must have at least 32 characters".into());
        }
        Ok(cfg)
    }
}
