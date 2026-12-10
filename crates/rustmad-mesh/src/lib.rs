//! rustmad mesh: a BBS over Meshtastic. A direct message from a node is a question; the
//! answer comes from the rustmad library through the core (`/mesh/*`).

pub mod answer;
pub mod bbs;
pub mod command;
pub mod config;
pub mod core_client;
pub mod gate;
pub mod i18n;
pub mod journal;
pub mod proto;
pub mod session;
pub mod settings;
pub mod text;
pub mod transport;
