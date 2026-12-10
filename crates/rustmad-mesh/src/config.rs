//! `mesh.toml` — config of the mesh component. Runtime settings (BBS on/off, mode,
//! allow list, limits) live in `settings.json` (see `settings`).

use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG: &str = "/usr/local/etc/rustmad/mesh.toml";

/// Shortest accepted token.
const MIN_TOKEN: usize = 32;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Address the core uses; must match `base_url` in the core registry.
    #[serde(default)]
    pub base_url: String,
    /// Component token (core → component), shared with the core registry.
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// `settings.json`, `bbs.log`.
    #[serde(default = "default_state_dir")]
    pub state_dir: PathBuf,
    #[serde(default)]
    pub mqtt: Option<MqttConf>,
    pub core: CoreConf,
    pub node: NodeConf,
}

/// The core: `/mesh/search`, `/mesh/ask` with the mesh token (component → core).
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreConf {
    pub url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// PEM certificate to trust for an `https` core behind a self-signed proxy.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeConf {
    pub transport: TransportKind,
    /// Base URL of the node's HTTP API (`transport = "http"`).
    #[serde(default)]
    pub http_url: String,
    /// Serial device of the node (`transport = "serial"`), e.g. `/dev/cuaU0`.
    #[serde(default)]
    pub serial_path: Option<PathBuf>,
}

/// How the component reaches the node. Bluetooth may come later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransportKind {
    Http,
    Serial,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MqttConf {
    pub host: String,
    #[serde(default = "default_mqtt_port")]
    pub port: u16,
    #[serde(default = "default_mqtt_user")]
    pub user: String,
    pub password: String,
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

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("listen", &self.listen)
            .field("base_url", &self.base_url)
            .field("token", &"<hidden>")
            .field("state_dir", &self.state_dir)
            .field("core", &self.core.url)
            .field("node", &(self.node.transport, &self.node.http_url))
            .field(
                "mqtt",
                &self.mqtt.as_ref().map(|m| (&m.host, m.port, &m.user)),
            )
            .finish()
    }
}

fn default_listen() -> String {
    "0.0.0.0:8098".into()
}
fn default_state_dir() -> PathBuf {
    PathBuf::from("/var/db/rustmad-mesh")
}
fn default_mqtt_port() -> u16 {
    1883
}
fn default_mqtt_user() -> String {
    "rustmad-mesh".into()
}

fn read_token(inline: &str, file: Option<&Path>, what: &str) -> Result<String, String> {
    let t = match (inline.is_empty(), file) {
        (true, Some(f)) => std::fs::read_to_string(f)
            .map_err(|e| format!("mesh.toml: {what} token_file {}: {e}", f.display()))?
            .trim()
            .to_string(),
        _ => inline.to_string(),
    };
    if t.chars().count() < MIN_TOKEN {
        return Err(format!(
            "mesh.toml: {what} token needs at least {MIN_TOKEN} characters"
        ));
    }
    Ok(t)
}

impl Config {
    pub fn parse(raw: &str) -> Result<Config, String> {
        let mut c: Config = toml::from_str(raw).map_err(|e| format!("mesh.toml: {e}"))?;
        if c.base_url.is_empty() {
            c.base_url = format!("http://{}", c.listen);
        }
        if c.node.transport == TransportKind::Http && c.node.http_url.trim().is_empty() {
            return Err("mesh.toml: node.http_url is required for transport = \"http\"".into());
        }
        if c.node.transport == TransportKind::Serial && c.node.serial_path.is_none() {
            return Err(
                "mesh.toml: node.serial_path is required for transport = \"serial\"".into(),
            );
        }
        Ok(c)
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut c = Self::parse(&raw)?;
        c.token = read_token(&c.token, c.token_file.as_deref(), "component")?;
        c.core.token = read_token(&c.core.token, c.core.token_file.as_deref(), "core")?;
        Ok(c)
    }
}
