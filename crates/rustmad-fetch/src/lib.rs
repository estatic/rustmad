//! rustmad fetch: one download queue for the whole project. Components ask over MQTT for
//! a download (`curl`, one at a time) or for a turn on the channel; the task state comes
//! back as a retained MQTT message.

pub mod config;
pub mod curl;
pub mod http;
pub mod manifest;
pub mod mcp;
pub mod mqtt;
pub mod queue;
pub mod runner;
pub mod store;
pub mod task;
pub mod ui;

use std::sync::Arc;

pub struct AppState {
    pub cfg: Arc<config::Config>,
    pub svc: Arc<runner::Service>,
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
