//! MQTT side: the listener (requests, component status) and the bus (task states, events).

use crate::config::Config;
use crate::queue::Queue;
use crate::runner::{Bus, Service};
use rustmad_component::presence::Presence;
use serde_json::{json, Value};
use std::sync::Arc;

pub const REQUESTS: &str = "rustmad/fetch/requests/+";
pub const STATUS: &str = "rustmad/components/+/status";

pub fn task_topic(requester: &str, r: &str) -> String {
    format!("rustmad/fetch/tasks/{requester}/{r}")
}

/// Task states (retained, QoS 1) and contract events through the presence connection.
pub struct PresenceBus(pub Arc<Presence>);

impl Bus for PresenceBus {
    fn task_state(&self, requester: &str, r: &str, body: Option<Value>) {
        let body = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
        if let Err(e) = self.0.publish_now(&task_topic(requester, r), body, 1, true) {
            eprintln!("rustmad-fetch: {e}");
        }
    }
    fn event(&self, name: &str, data: Value) {
        let _ = self.0.publish_event_now(name, data);
    }
}

/// The running service: keep it alive.
pub struct App {
    pub presence: Arc<Presence>,
    pub svc: Arc<Service>,
    pub cfg: Arc<Config>,
}

/// Connect, open the queue, start the runner and the listener.
pub async fn start(cfg: Config) -> Result<App, String> {
    let m = cfg
        .mqtt
        .clone()
        .ok_or("no [mqtt] broker: requests come only over MQTT")?;
    let presence = Arc::new(
        rustmad_component::presence::start(
            m.to_presence(),
            crate::manifest::manifest(&cfg.base_url),
        )
        .await?,
    );
    let queue = Queue::open(&cfg.state_dir)?;
    let cfg = Arc::new(cfg);
    let svc = Service::new(cfg.clone(), queue, Arc::new(PresenceBus(presence.clone())));
    // A queue from before a restart: publish the current states again.
    for t in svc.snapshot() {
        PresenceBus(presence.clone()).task_state(
            &t.requester,
            &t.r#ref,
            Some(crate::task::state_message(&t)),
        );
    }
    let mut req = presence.subscribe(REQUESTS)?;
    let mut status = presence.subscribe(STATUS)?;
    tokio::spawn(svc.clone().run());
    if cfg.requesters.is_empty() {
        eprintln!("rustmad-fetch: `requesters` is empty in fetch.toml: every request is refused");
    }
    let s = svc.clone();
    let p = presence.clone();
    let c = cfg.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                Some((topic, body)) = req.recv() => on_request(&s, &c, &p, &topic, &body),
                Some((topic, body)) = status.recv() => {
                    if let Some(id) = topic.split('/').nth(2) {
                        match body.as_slice() {
                            b"offline" => s.requester_offline(id),
                            b"online" => s.requester_online(id),
                            _ => {}
                        }
                    }
                }
                else => break,
            }
        }
    });
    Ok(App { presence, svc, cfg })
}

fn on_request(svc: &Service, cfg: &Config, p: &Presence, topic: &str, body: &[u8]) {
    let Some(requester) = topic.split('/').nth(3) else {
        return;
    };
    let checked = if cfg.requesters.iter().any(|r| r == requester) {
        crate::task::parse_request(requester, body)
    } else {
        Err(format!(
            "{requester:?} is not in `requesters` of fetch.toml"
        ))
    };
    match checked {
        Ok(r) => svc.handle(requester, r),
        Err(e) => {
            eprintln!("rustmad-fetch: request from {requester:?}: {e}");
            // Tell the requester when its ref is readable.
            let r = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|v| v["ref"].as_str().map(String::from))
                .filter(|r| crate::task::valid_ref(r));
            if let (Some(r), true) = (r, rustmad_component::manifest::is_component_id(requester)) {
                let m = json!({"ref": r, "state": "failed", "reason": e,
                    "ts": rustmad_component::events::now_rfc3339()});
                let _ = p.publish_now(
                    &task_topic(requester, &r),
                    m.to_string().into_bytes(),
                    1,
                    true,
                );
            }
        }
    }
}
