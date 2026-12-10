//! The client side of the download queue (`rustmad-fetch`, spec fetch §7.3), for any
//! requester (maps, core).
//!
//! Keeps the last state of every task of the requester (retained
//! `rustmad/fetch/tasks/<requester>/<ref>`), the progress of its downloads and whether the
//! fetch service is online; sends requests to `rustmad/fetch/requests/<requester>`.

use crate::presence::Presence;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

/// The request topic of a requester.
pub fn requests_topic(requester: &str) -> String {
    format!("rustmad/fetch/requests/{requester}")
}

/// The filter of the task states of a requester.
pub fn tasks_filter(requester: &str) -> String {
    format!("rustmad/fetch/tasks/{requester}/+")
}

pub const PROGRESS: &str = "rustmad/fetch/events/progress";
pub const STATUS: &str = "rustmad/components/fetch/status";

/// Where requests go (MQTT in the service, a list in tests).
pub trait Outbox: Send + Sync {
    fn send(&self, body: Value) -> Result<(), String>;
}

/// No broker: nothing can be sent.
pub struct NoOutbox;

impl Outbox for NoOutbox {
    fn send(&self, _: Value) -> Result<(), String> {
        Err("no broker".into())
    }
}

struct PresenceOutbox(Arc<Presence>, String);

impl Outbox for PresenceOutbox {
    fn send(&self, body: Value) -> Result<(), String> {
        let b = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        self.0.publish_now(&self.1, b, 1, false)
    }
}

/// The state a request waits for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Until {
    Turn,
    Done,
}

/// Why a request waits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Waiting {
    Offline,
    Queue,
}

#[derive(Default)]
struct Inner {
    online: bool,
    /// Goes up on every offline → online change.
    epoch: u64,
    tasks: HashMap<String, (String, Option<String>)>,
    progress: HashMap<String, (u64, Option<u64>)>,
}

pub struct FetchClient {
    requester: String,
    out: Arc<dyn Outbox>,
    inner: Mutex<Inner>,
    version: watch::Sender<u64>,
}

impl FetchClient {
    /// Starts offline.
    pub fn new(requester: &str, out: Arc<dyn Outbox>) -> Arc<Self> {
        Arc::new(FetchClient {
            requester: requester.to_string(),
            out,
            inner: Mutex::new(Inner::default()),
            version: watch::channel(0).0,
        })
    }

    /// No broker: never online.
    pub fn offline(requester: &str) -> Arc<Self> {
        Self::new(requester, Arc::new(NoOutbox))
    }

    pub fn requester(&self) -> &str {
        &self.requester
    }

    fn bump(&self) {
        self.version.send_modify(|v| *v += 1);
    }

    pub fn set_online(&self, on: bool) {
        {
            let mut i = self.inner.lock().unwrap();
            if on && !i.online {
                i.epoch += 1;
            }
            i.online = on;
        }
        self.bump();
    }

    pub fn is_online(&self) -> bool {
        self.inner.lock().unwrap().online
    }

    /// A message of `rustmad/fetch/tasks/<requester>/<ref>`; an empty body forgets the ref.
    pub fn on_task(&self, r#ref: &str, body: &[u8]) {
        {
            let mut i = self.inner.lock().unwrap();
            if body.is_empty() {
                i.tasks.remove(r#ref);
                i.progress.remove(r#ref);
            } else if let Ok(v) = serde_json::from_slice::<Value>(body) {
                let Some(s) = v["state"].as_str() else { return };
                let reason = v["reason"].as_str().map(str::to_string);
                i.tasks.insert(r#ref.to_string(), (s.to_string(), reason));
            }
        }
        self.bump();
    }

    /// A `progress` event of fetch (`{"ts", "data": {requester, ref, done, total}}`).
    pub fn on_progress(&self, body: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(body) else {
            return;
        };
        let d = &v["data"];
        if d["requester"].as_str() != Some(self.requester.as_str()) {
            return;
        }
        let (Some(r), Some(done)) = (d["ref"].as_str(), d["done"].as_u64()) else {
            return;
        };
        self.inner
            .lock()
            .unwrap()
            .progress
            .insert(r.to_string(), (done, d["total"].as_u64()));
        self.bump();
    }

    pub fn state(&self, r#ref: &str) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .tasks
            .get(r#ref)
            .map(|(s, _)| s.clone())
    }

    /// The reason of a failed task, if fetch gave one.
    pub fn reason(&self, r#ref: &str) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .tasks
            .get(r#ref)
            .and_then(|(_, r)| r.clone())
    }

    pub fn progress(&self, r#ref: &str) -> Option<(u64, Option<u64>)> {
        self.inner.lock().unwrap().progress.get(r#ref).copied()
    }

    pub fn send(&self, body: Value) -> Result<(), String> {
        self.out.send(body)
    }

    /// Bumps on any update.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    /// Send `body` and wait for the state `until`. The request is sent again after fetch
    /// comes back online while no state of the ref is known (a QoS 1 message to a topic
    /// nobody listens to is lost; fetch ignores a duplicate of an active ref).
    /// `failed` → `Err(reason)`; `cancelled` → `Err("cancelled in Downloads")`.
    pub async fn request(
        &self,
        body: Value,
        until: Until,
        wait: &(dyn Fn(Option<Waiting>) + Sync),
    ) -> Result<(), String> {
        let r = body["ref"]
            .as_str()
            .ok_or("request without ref")?
            .to_string();
        let mut rx = self.changes();
        let mut sent_epoch = None;
        loop {
            rx.borrow_and_update();
            let (online, epoch, task) = {
                let i = self.inner.lock().unwrap();
                (i.online, i.epoch, i.tasks.get(&r).cloned())
            };
            match (task.as_ref().map(|(s, _)| s.as_str()), until) {
                (Some("turn"), Until::Turn) | (Some("done"), Until::Done) => {
                    wait(None);
                    return Ok(());
                }
                (Some("done"), Until::Turn) => {
                    wait(None);
                    return Err("the download service closed the turn".into());
                }
                (Some("failed"), _) => {
                    wait(None);
                    let reason = task.and_then(|(_, r)| r);
                    return Err(reason.unwrap_or_else(|| "failed".into()));
                }
                (Some("cancelled"), _) => {
                    wait(None);
                    return Err("cancelled in Downloads".into());
                }
                _ => {}
            }
            if !online {
                wait(Some(Waiting::Offline));
            } else {
                if task.is_none() && sent_epoch != Some(epoch) && self.send(body.clone()).is_ok() {
                    sent_epoch = Some(epoch);
                }
                match task.as_ref().map(|(s, _)| s.as_str()) {
                    Some("running") => wait(None),
                    _ => wait(Some(Waiting::Queue)),
                }
            }
            // The timer retries a send the broker queue refused.
            let _ = tokio::time::timeout(Duration::from_secs(5), rx.changed()).await;
        }
    }
}

/// Feed the client from MQTT.
pub fn connect(requester: &str, p: Arc<Presence>) -> Result<Arc<FetchClient>, String> {
    let c = FetchClient::new(
        requester,
        Arc::new(PresenceOutbox(p.clone(), requests_topic(requester))),
    );
    let mut tasks = p.subscribe(&tasks_filter(requester))?;
    let mut progress = p.subscribe(PROGRESS)?;
    let mut status = p.subscribe(STATUS)?;
    let c2 = c.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                Some((topic, body)) = tasks.recv() => {
                    if let Some(r) = topic.rsplit('/').next() {
                        c2.on_task(r, &body);
                    }
                }
                Some((_, body)) = progress.recv() => c2.on_progress(&body),
                Some((_, body)) = status.recv() => c2.set_online(body == b"online"),
                else => break,
            }
        }
    });
    Ok(c)
}
