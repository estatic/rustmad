//! `maps.toml` — config of the maps component.

use crate::error::MapsError;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG: &str = "/usr/local/etc/rustmad/maps.toml";
/// All regions are cut from one dated planet: border tiles then match.
pub const PLANET_URL: &str =
    "https://download.versatiles.org/osm-vector/osm-vector.20261027.versatiles";
pub const CATALOG_URL: &str = "https://download.geofabrik.de/index-v1.json";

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
    /// File with the token (FreeBSD installer: written by `component_register`).
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// Node sync's token (rustmad-sync): opens only `/api/sync/*`. None — only `token`.
    #[serde(default)]
    pub sync_token_file: Option<PathBuf>,
    #[serde(skip)]
    pub sync_token: Option<String>,
    #[serde(default = "default_dir")]
    pub dir: PathBuf,
    #[serde(default = "default_catalog")]
    pub catalog_url: String,
    #[serde(default = "default_versatiles")]
    pub versatiles: PathBuf,
    #[serde(default = "default_planet")]
    pub planet_url: String,
    /// Base of the PBF downloads (catalog links are rewritten onto it).
    #[serde(default = "default_geofabrik")]
    pub geofabrik_url: String,
    /// Bytes per km² of bounding box for each max zoom (from the spike).
    #[serde(default = "default_ratio")]
    pub ratio: BTreeMap<u8, f64>,
    #[serde(default)]
    pub mqtt: Option<MqttConf>,
    /// Memory limit of the routing graph build, GB (default: 75 % of physical memory).
    #[serde(default)]
    pub graph_memory_gb: Option<f64>,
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

fn default_mqtt_port() -> u16 {
    1883
}
fn default_mqtt_user() -> String {
    "rustmad".into()
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("listen", &self.listen)
            .field("base_url", &self.base_url)
            .field("token", &"<hidden>")
            .field("token_file", &self.token_file)
            .field("dir", &self.dir)
            .field("catalog_url", &self.catalog_url)
            .field("versatiles", &self.versatiles)
            .field("planet_url", &self.planet_url)
            .field("geofabrik_url", &self.geofabrik_url)
            .field("ratio", &self.ratio)
            .field(
                "mqtt",
                &self.mqtt.as_ref().map(|m| (&m.host, m.port, &m.user)),
            )
            .field("graph_memory_gb", &self.graph_memory_gb)
            .finish()
    }
}

fn default_listen() -> String {
    "0.0.0.0:8096".into()
}
fn default_dir() -> PathBuf {
    PathBuf::from("/var/db/rustmad-maps")
}
fn default_catalog() -> String {
    CATALOG_URL.into()
}
fn default_versatiles() -> PathBuf {
    PathBuf::from("versatiles")
}
fn default_geofabrik() -> String {
    "https://download.geofabrik.de/".into()
}
fn default_planet() -> String {
    PLANET_URL.into()
}
fn default_ratio() -> BTreeMap<u8, f64> {
    BTreeMap::from([
        (10, 900.0),
        (11, 1_600.0),
        (12, 3_300.0),
        (13, 8_000.0),
        (14, 19_000.0),
    ])
}

impl Config {
    /// Config for `fetch-assets`: the token is not needed (it may not exist yet).
    pub fn load_for_assets(path: &Path) -> Result<Config, MapsError> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| MapsError::Io(format!("{}: {e}", path.display())))?;
        let mut c: Config =
            toml::from_str(&raw).map_err(|e| MapsError::Invalid(format!("maps.toml: {e}")))?;
        if c.base_url.is_empty() {
            c.base_url = format!("http://{}", c.listen);
        }
        Ok(c)
    }

    pub fn load(path: &Path) -> Result<Config, MapsError> {
        let mut c = Self::load_for_assets(path)?;
        if c.token.is_empty() {
            if let Some(f) = &c.token_file {
                c.token = std::fs::read_to_string(f)
                    .map_err(|e| MapsError::Io(format!("token_file {}: {e}", f.display())))?
                    .trim()
                    .to_string();
            }
        }
        if let Some(f) = &c.sync_token_file {
            let t = std::fs::read_to_string(f)
                .map_err(|e| MapsError::Io(format!("sync_token_file {}: {e}", f.display())))?
                .trim()
                .to_string();
            if t.chars().count() < 32 || t == c.token {
                return Err(MapsError::Invalid(
                    "maps.toml: the sync token needs at least 32 characters and must differ from token".into(),
                ));
            }
            c.sync_token = Some(t);
        }
        if c.token.chars().count() < 32 {
            return Err(MapsError::Invalid(
                "maps.toml: token needs at least 32 characters".into(),
            ));
        }
        if c.base_url.is_empty() {
            c.base_url = format!("http://{}", c.listen);
        }
        Ok(c)
    }
}
