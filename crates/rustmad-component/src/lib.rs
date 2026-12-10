//! Контракт компонентов rustmad, версия 1.
//! Спека: `docs/superpowers/specs/2026-11-19-components-contract-design.md`.
//!
//! - [`manifest`] — манифест, проверки, темы MQTT;
//! - [`presence`] — присутствие по MQTT (манифест, `online`, LWT `offline`, события);
//! - [`auth`] — слой токена ядра;
//! - [`mcp`] — каркас MCP-сервера;
//! - [`events`] — тело события `{"ts", "data"}`;
//! - [`fetch`] — клиент очереди загрузок (`rustmad-fetch`).

pub mod auth;
pub mod events;
#[cfg(feature = "example")]
pub mod example;
pub mod fetch;
pub mod manifest;
pub mod mcp;
pub mod presence;

pub use manifest::{
    is_component_id, parse, parse_topic, topic_event, topic_manifest, topic_status, EventSpec,
    Manifest, ManifestError, McpPath, MenuItem, Topic, UiPaths, CONTRACT,
};
