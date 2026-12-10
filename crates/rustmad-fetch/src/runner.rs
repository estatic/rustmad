//! The runner: one task at a time. A download runs `curl`; a turn hands the channel to
//! its requester and waits for `release`. Every state change goes out through the [`Bus`].

use crate::config::Config;
use crate::queue::Queue;
use crate::task::{state_message, Kind, Request, State, Task};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

/// Default: a turn without `progress` for this long is taken back.
pub const TURN_TIMEOUT: Duration = Duration::from_secs(600);
const PROGRESS_EVERY: Duration = Duration::from_secs(2);
const SIZE_EVERY: Duration = Duration::from_secs(1);
/// Longest wait for the size probe.
const PROBE_MAX: Duration = Duration::from_secs(60);
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

/// Where the runner reports (MQTT in production).
pub trait Bus: Send + Sync {
    /// Retained task state for the requester; `None` clears it.
    fn task_state(&self, requester: &str, r#ref: &str, body: Option<Value>);
    /// A contract event (`progress`, `queue`).
    fn event(&self, name: &str, data: Value);
}

enum TurnMsg {
    Release(bool),
    Progress(u64, Option<u64>),
    Offline,
    Cancel,
}

struct Current {
    id: u64,
    requester: String,
    r#ref: String,
    cancel: CancellationToken,
    turn: Option<mpsc::UnboundedSender<TurnMsg>>,
}

pub struct Service {
    cfg: Arc<Config>,
    queue: Mutex<Queue>,
    bus: Arc<dyn Bus>,
    wake: Notify,
    turn_timeout: Duration,
    current: Mutex<Option<Current>>,
    offline: Mutex<HashSet<String>>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Seconds left from the rate since `start` (`base` bytes were there at the start).
fn eta(done: u64, base: u64, total: Option<u64>, elapsed: Duration) -> Option<u64> {
    let total = total?;
    let got = done.saturating_sub(base);
    if got == 0 || elapsed.as_secs_f64() < 0.5 {
        return None;
    }
    let rate = got as f64 / elapsed.as_secs_f64();
    Some((total.saturating_sub(done) as f64 / rate).ceil() as u64)
}

impl Service {
    pub fn new(cfg: Arc<Config>, queue: Queue, bus: Arc<dyn Bus>) -> Arc<Service> {
        Arc::new(Service {
            cfg,
            queue: Mutex::new(queue),
            bus,
            wake: Notify::new(),
            turn_timeout: TURN_TIMEOUT,
            current: Mutex::new(None),
            offline: Mutex::new(HashSet::new()),
        })
    }

    /// Tests: a short turn timeout. Call before `run`.
    pub fn with_turn_timeout(self: Arc<Self>, d: Duration) -> Arc<Self> {
        let mut s = Arc::try_unwrap(self)
            .ok()
            .expect("with_turn_timeout before sharing");
        s.turn_timeout = d;
        Arc::new(s)
    }

    pub fn snapshot(&self) -> Vec<Task> {
        self.queue.lock().unwrap().list().to_vec()
    }

    fn publish(&self, t: &Task) {
        self.bus
            .task_state(&t.requester, &t.r#ref, Some(state_message(t)));
    }

    fn queue_event(&self) {
        let q = self.queue.lock().unwrap();
        let queued = q.list().iter().filter(|t| t.state == State::Queued).count();
        let running = q.active().and_then(|id| q.get(id)).map(|t| t.label.clone());
        drop(q);
        self.bus
            .event("queue", json!({"queued": queued, "running": running}));
    }

    /// Change a task, save the queue, publish its state.
    fn update(&self, id: u64, f: impl FnOnce(&mut Task)) -> Option<Task> {
        let mut q = self.queue.lock().unwrap();
        let t = q.get_mut(id)?;
        f(t);
        let t = t.clone();
        if let Err(e) = q.save() {
            eprintln!("rustmad-fetch: queue: {e}");
        }
        drop(q);
        self.publish(&t);
        Some(t)
    }

    fn finish(&self, id: u64, state: State, reason: Option<String>) {
        self.update(id, |t| {
            t.state = state;
            t.finished = Some(now());
            t.reason = reason;
        });
        self.queue_event();
    }

    /// A request from MQTT (already checked by `task::parse_request`).
    pub fn handle(&self, requester: &str, req: Request) {
        match req {
            Request::Download { .. } | Request::Turn { .. } => {
                let mut q = self.queue.lock().unwrap();
                let Some(t) = q.add(requester, req, now()).cloned() else {
                    return; // duplicate of an active task
                };
                if let Err(e) = q.save() {
                    eprintln!("rustmad-fetch: queue: {e}");
                }
                drop(q);
                self.publish(&t);
                self.queue_event();
                self.wake.notify_one();
            }
            Request::Release { r#ref, ok } => self.to_turn(requester, &r#ref, TurnMsg::Release(ok)),
            Request::Progress { r#ref, done, total } => {
                self.to_turn(requester, &r#ref, TurnMsg::Progress(done, total))
            }
            Request::Cancel { r#ref } => {
                let id = self.queue.lock().unwrap().find(requester, &r#ref);
                if let Some(id) = id {
                    self.cancel(id);
                }
            }
        }
    }

    fn to_turn(&self, requester: &str, r: &str, m: TurnMsg) {
        if let Some(c) = self.current.lock().unwrap().as_ref() {
            if c.requester == requester && c.r#ref == r {
                if let Some(tx) = &c.turn {
                    let _ = tx.send(m);
                }
            }
        }
    }

    /// Cancel a queued or running task; `false` — no such active task.
    pub fn cancel(&self, id: u64) -> bool {
        {
            let cur = self.current.lock().unwrap();
            if let Some(c) = cur.as_ref().filter(|c| c.id == id) {
                c.cancel.cancel();
                if let Some(tx) = &c.turn {
                    let _ = tx.send(TurnMsg::Cancel);
                }
                return true;
            }
        }
        let queued = self
            .queue
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|t| t.state == State::Queued);
        if queued {
            self.finish(id, State::Cancelled, None);
        }
        queued
    }

    /// The requester's LWT `offline`: its turn ends, later turns fail at once.
    pub fn requester_offline(&self, requester: &str) {
        self.offline.lock().unwrap().insert(requester.to_string());
        if let Some(c) = self.current.lock().unwrap().as_ref() {
            if c.requester == requester {
                if let Some(tx) = &c.turn {
                    let _ = tx.send(TurnMsg::Offline);
                }
            }
        }
    }

    pub fn requester_online(&self, requester: &str) {
        self.offline.lock().unwrap().remove(requester);
    }

    /// The runner loop (runs for ever).
    pub async fn run(self: Arc<Self>) {
        let mut last_prune = Instant::now() - PRUNE_EVERY;
        loop {
            if last_prune.elapsed() >= PRUNE_EVERY {
                last_prune = Instant::now();
                let gone = self.queue.lock().unwrap().prune(now());
                for (req, r) in &gone {
                    self.bus.task_state(req, r, None);
                }
                if !gone.is_empty() {
                    let _ = self.queue.lock().unwrap().save();
                }
            }
            let next = self.queue.lock().unwrap().next_queued();
            let Some(id) = next else {
                let _ = tokio::time::timeout(PRUNE_EVERY, self.wake.notified()).await;
                continue;
            };
            let Some(task) = self.queue.lock().unwrap().get(id).cloned() else {
                continue;
            };
            let cancel = CancellationToken::new();
            let (tx, rx) = match task.kind {
                Kind::Turn { .. } => {
                    let (tx, rx) = mpsc::unbounded_channel();
                    (Some(tx), Some(rx))
                }
                Kind::Download { .. } => (None, None),
            };
            *self.current.lock().unwrap() = Some(Current {
                id,
                requester: task.requester.clone(),
                r#ref: task.r#ref.clone(),
                cancel: cancel.clone(),
                turn: tx,
            });
            match (&task.kind, rx) {
                (Kind::Download { url, dest }, _) => self.download(&task, url, dest, &cancel).await,
                (Kind::Turn { .. }, Some(rx)) => self.turn(&task, rx).await,
                _ => {}
            }
            *self.current.lock().unwrap() = None;
        }
    }

    fn progress_event(&self, t: &Task, base: u64, started: Instant) {
        let percent = t
            .total
            .filter(|&n| n > 0)
            .map(|n| (t.done as f64 * 100.0 / n as f64).min(100.0));
        self.bus.event(
            "progress",
            json!({
                "requester": t.requester, "ref": t.r#ref, "label": t.label,
                "done": t.done, "total": t.total, "percent": percent,
                "eta_secs": eta(t.done, base, t.total, started.elapsed()),
            }),
        );
    }

    async fn download(&self, task: &Task, url: &str, dest: &str, cancel: &CancellationToken) {
        let id = task.id;
        self.update(id, |t| {
            t.state = State::Running;
            t.started = Some(now());
        });
        self.queue_event();
        let target = match crate::store::target_in(&self.cfg.section(&task.requester), dest) {
            Ok(p) => p,
            Err(e) => return self.finish(id, State::Failed, Some(e)),
        };
        let part = crate::store::part(&target);
        let cfg_text = match crate::curl::config_text(
            url,
            &self.cfg.credentials,
            self.cfg.limit_rate.as_deref(),
        ) {
            Ok(c) => c,
            Err(e) => return self.finish(id, State::Failed, Some(e)),
        };
        eprintln!(
            "rustmad-fetch: {} → {}/{dest}",
            crate::task::safe_url(url),
            task.requester
        );
        let total = crate::curl::probe(&self.cfg.curl, &cfg_text, PROBE_MAX)
            .await
            .ok()
            .flatten();
        let base = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if let Some(t) = self.queue.lock().unwrap().get_mut(id) {
            t.total = total;
            t.done = base;
        }
        let started = Instant::now();
        let dl = crate::curl::download(&self.cfg.curl, &cfg_text, &part, cancel);
        tokio::pin!(dl);
        let mut size_tick = tokio::time::interval(SIZE_EVERY);
        let mut last_event = Instant::now() - PROGRESS_EVERY;
        let result = loop {
            tokio::select! {
                r = &mut dl => break r,
                _ = size_tick.tick() => {
                    let done = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                    let t = {
                        let mut q = self.queue.lock().unwrap();
                        q.get_mut(id).map(|t| { t.done = done; t.clone() })
                    };
                    if let Some(t) = t {
                        if last_event.elapsed() >= PROGRESS_EVERY {
                            last_event = Instant::now();
                            self.progress_event(&t, base, started);
                        }
                    }
                }
            }
        };
        match result {
            Ok(()) => match crate::curl::finish(&part, &target, total) {
                Ok(n) => {
                    if let Some(t) = self.queue.lock().unwrap().get_mut(id) {
                        t.done = n;
                    }
                    self.finish(id, State::Done, None)
                }
                Err(e) => self.finish(id, State::Failed, Some(e)),
            },
            Err(e) if e == "cancelled" => {
                let _ = std::fs::remove_file(&part);
                self.finish(id, State::Cancelled, None)
            }
            Err(e) => self.finish(id, State::Failed, Some(e)),
        }
    }

    async fn turn(&self, task: &Task, mut rx: mpsc::UnboundedReceiver<TurnMsg>) {
        let id = task.id;
        if self.offline.lock().unwrap().contains(&task.requester) {
            return self.finish(id, State::Failed, Some("component is offline".into()));
        }
        let t = self.update(id, |t| {
            t.state = State::Turn;
            t.started = Some(now());
        });
        self.queue_event();
        let base = t.map_or(0, |t| t.done);
        let started = Instant::now();
        let mut last_event = Instant::now() - PROGRESS_EVERY;
        loop {
            let m = tokio::time::timeout(self.turn_timeout, rx.recv()).await;
            match m {
                Err(_) => {
                    let mins = self.turn_timeout.as_secs_f64() / 60.0;
                    return self.finish(
                        id,
                        State::Failed,
                        Some(format!("no progress from the component for {mins:.0} min")),
                    );
                }
                Ok(None) | Ok(Some(TurnMsg::Cancel)) => {
                    return self.finish(id, State::Cancelled, None)
                }
                Ok(Some(TurnMsg::Offline)) => {
                    return self.finish(id, State::Failed, Some("component went offline".into()))
                }
                Ok(Some(TurnMsg::Release(true))) => return self.finish(id, State::Done, None),
                Ok(Some(TurnMsg::Release(false))) => {
                    return self.finish(
                        id,
                        State::Failed,
                        Some("the component reported a failure".into()),
                    )
                }
                Ok(Some(TurnMsg::Progress(done, total))) => {
                    let t = {
                        let mut q = self.queue.lock().unwrap();
                        q.get_mut(id).map(|t| {
                            t.done = done;
                            if total.is_some() {
                                t.total = total;
                            }
                            t.clone()
                        })
                    };
                    if let Some(t) = t {
                        if last_event.elapsed() >= PROGRESS_EVERY {
                            last_event = Instant::now();
                            self.progress_event(&t, base, started);
                        }
                    }
                }
            }
        }
    }
}
