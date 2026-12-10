//! rustmad mesh: a BBS over Meshtastic. A direct message from a node is a question; the
//! answer comes from the rustmad library through the core (`/mesh/*`).

pub mod answer;
pub mod bbs;
pub mod command;
pub mod config;
pub mod core_client;
pub mod gate;
pub mod http;
pub mod i18n;
pub mod journal;
pub mod manifest;
pub mod mqtt;
pub mod proto;
pub mod session;
pub mod settings;
pub mod text;
pub mod transport;
pub mod ui;

use std::sync::Arc;

pub struct AppState {
    pub cfg: Arc<config::Config>,
    pub settings: Arc<settings::Store>,
    pub journal: Arc<journal::Journal>,
    pub link: tokio::sync::watch::Receiver<transport::LinkStatus>,
    pub presence: Option<Arc<rustmad_component::presence::Presence>>,
}

impl AppState {
    /// Application language (from the core over MQTT); `en` without a broker.
    pub fn lang(&self) -> String {
        self.presence
            .as_ref()
            .map_or_else(|| "en".into(), |p| p.lang())
    }
}
