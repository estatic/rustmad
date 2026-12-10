//! `fetch.toml` — config of the fetch component.

use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG: &str = "/usr/local/etc/rustmad/fetch.toml";

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Address the core uses; must match `base_url` in the core registry.
    #[serde(default)]
    pub base_url: String,
    /// Component token (≥ 32 characters), shared with the core registry.
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// Storage root: each requester writes into `<root>/<requester>/`.
    #[serde(default = "default_root")]
    pub root: PathBuf,
    /// Queue file and other state.
    #[serde(default = "default_state_dir")]
    pub state_dir: PathBuf,
    #[serde(default = "default_curl")]
    pub curl: PathBuf,
    /// curl `--limit-rate` (for example `2M`); none — full speed.
    #[serde(default)]
    pub limit_rate: Option<String>,
    #[serde(default)]
    pub mqtt: Option<MqttConf>,
    #[serde(default)]
    pub credentials: Vec<Credential>,
    /// Components that may ask for downloads (the installed ones). Others are refused:
    /// a requester name is a folder under `root`, which may hold other data. Empty — none.
    #[serde(default)]
    pub requesters: Vec<String>,
    /// Folder of a requester other than `<root>/<requester>/` (the core library in the
    /// local and Docker modes). Absolute paths.
    #[serde(default)]
    pub sections: std::collections::BTreeMap<String, PathBuf>,
}

/// Login for one host (ftp, sftp, scp, http basic). Secrets live in files (mode 600).
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub host: String,
    pub user: String,
    #[serde(default)]
    pub password_file: Option<PathBuf>,
    #[serde(default)]
    pub key_file: Option<PathBuf>,
    /// Link schemes this login may go over. Empty: only encrypted ones
    /// ([`SECURE_SCHEMES`]); name `http` or `ftp` here to allow plain text.
    #[serde(default)]
    pub schemes: Vec<String>,
}

/// Schemes a login goes over when the credential names none.
pub const SECURE_SCHEMES: &[&str] = &["https", "ftps", "sftp", "scp"];

impl Credential {
    pub fn allows(&self, scheme: &str) -> bool {
        if self.schemes.is_empty() {
            SECURE_SCHEMES.contains(&scheme)
        } else {
            self.schemes.iter().any(|s| s.eq_ignore_ascii_case(scheme))
        }
    }
}

/// The user's existing MQTT broker.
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
            .field("root", &self.root)
            .field("state_dir", &self.state_dir)
            .field("curl", &self.curl)
            .field("limit_rate", &self.limit_rate)
            .field("requesters", &self.requesters)
            .field(
                "mqtt",
                &self.mqtt.as_ref().map(|m| (&m.host, m.port, &m.user)),
            )
            .field(
                "credentials",
                &self.credentials.iter().map(|c| &c.host).collect::<Vec<_>>(),
            )
            .finish()
    }
}

fn default_listen() -> String {
    "0.0.0.0:8097".into()
}
fn default_root() -> PathBuf {
    PathBuf::from("/var/db/rustmad-fetch/data")
}
fn default_state_dir() -> PathBuf {
    PathBuf::from("/var/db/rustmad-fetch")
}
fn default_curl() -> PathBuf {
    PathBuf::from("curl")
}
fn default_mqtt_port() -> u16 {
    1883
}
fn default_mqtt_user() -> String {
    "rustmad".into()
}

impl Config {
    /// The storage folder of a requester.
    pub fn section(&self, requester: &str) -> PathBuf {
        self.sections
            .get(requester)
            .cloned()
            .unwrap_or_else(|| self.root.join(requester))
    }

    pub fn parse(raw: &str) -> Result<Config, String> {
        let mut c: Config = toml::from_str(raw).map_err(|e| format!("fetch.toml: {e}"))?;
        if c.base_url.is_empty() {
            c.base_url = format!("http://{}", c.listen);
        }
        for cr in &c.credentials {
            if cr.password_file.is_some() == cr.key_file.is_some() {
                return Err(format!(
                    "fetch.toml: credentials for {}: set exactly one of password_file, key_file",
                    cr.host
                ));
            }
        }
        Ok(c)
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut c = Self::parse(&raw)?;
        if c.token.is_empty() {
            if let Some(f) = &c.token_file {
                c.token = std::fs::read_to_string(f)
                    .map_err(|e| format!("token_file {}: {e}", f.display()))?
                    .trim()
                    .to_string();
            }
        }
        if c.token.chars().count() < 32 {
            return Err("fetch.toml: token needs at least 32 characters".into());
        }
        Ok(c)
    }
}
