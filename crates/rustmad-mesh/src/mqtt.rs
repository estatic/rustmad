//! MQTT side: presence (manifest, status, language) and the contract events.

use crate::config::Config;
use crate::journal::Journal;
use crate::transport::LinkStatus;
use rustmad_component::presence::Presence;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::watch;

/// Connects to the broker and publishes the manifest. No `[mqtt]` — `None`.
pub async fn start(cfg: &Config) -> Result<Option<Arc<Presence>>, String> {
    let Some(m) = &cfg.mqtt else {
        eprintln!("rustmad-mesh: no [mqtt] broker: the core uses its cached manifest, language en");
        return Ok(None);
    };
    let p = rustmad_component::presence::start(
        m.to_presence(),
        crate::manifest::manifest(&cfg.base_url),
    )
    .await?;
    Ok(Some(Arc::new(p)))
}

/// `request` events (no message text) and `link` events on every link change.
pub fn wire_events(p: Arc<Presence>, journal: &Journal, mut link: watch::Receiver<LinkStatus>) {
    let pj = p.clone();
    journal.set_listener(Box::new(move |e| {
        let _ = pj.publish_event_now(
            "request",
            json!({"from": e.from, "allowed": e.allowed, "outcome": e.outcome, "packets": e.packets, "ms": e.ms}),
        );
    }));
    tokio::spawn(async move {
        while link.changed().await.is_ok() {
            let data = match &*link.borrow_and_update() {
                LinkStatus::Up(i) => json!({"state": "up", "node": i.num, "name": i.long_name}),
                LinkStatus::Down(e) => json!({"state": "down", "reason": e}),
            };
            let _ = p.publish_event_now("link", data);
        }
    });
}
