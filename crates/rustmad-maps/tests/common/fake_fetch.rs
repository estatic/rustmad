//! A fake download service: answers maps requests at once through the client.

use rustmad_maps::fetch::{FetchClient, Outbox};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct FakeFetch {
    /// The maps section (`dest` is relative to it).
    pub dir: PathBuf,
    client: Mutex<Option<Arc<FetchClient>>>,
    /// Bytes served per link; an unknown link fails.
    pub files: Mutex<HashMap<String, Vec<u8>>>,
    /// Turns stay `queued` until [`FakeFetch::grant_all`].
    pub hold_turns: AtomicBool,
    /// The first `progress` of a turn cancels it (the user in Downloads).
    pub cancel_on_progress: AtomicBool,
    bodies: Mutex<Vec<Value>>,
}

impl FakeFetch {
    pub fn new(dir: PathBuf) -> Arc<FakeFetch> {
        let f = Arc::new(FakeFetch {
            dir,
            ..Default::default()
        });
        let c = FetchClient::new("maps", f.clone());
        c.set_online(true);
        *f.client.lock().unwrap() = Some(c);
        f
    }

    pub fn client(&self) -> Arc<FetchClient> {
        self.client.lock().unwrap().clone().unwrap()
    }

    pub fn set(&self, r: &str, state: &str) {
        self.client()
            .on_task(r, json!({"ref": r, "state": state}).to_string().as_bytes());
    }

    fn fail(&self, r: &str, reason: &str) {
        self.client().on_task(
            r,
            json!({"ref": r, "state": "failed", "reason": reason})
                .to_string()
                .as_bytes(),
        );
    }

    pub fn bodies(&self) -> Vec<Value> {
        self.bodies.lock().unwrap().clone()
    }

    /// Refs of the requests with `op`, in order.
    pub fn refs(&self, op: &str) -> Vec<String> {
        self.bodies()
            .iter()
            .filter(|b| b["op"] == op)
            .map(|b| b["ref"].as_str().unwrap().to_string())
            .collect()
    }

    pub fn grant_all(&self) {
        self.hold_turns.store(false, Ordering::SeqCst);
        let c = self.client();
        for r in self.refs("turn") {
            if c.state(&r).as_deref() == Some("queued") {
                self.set(&r, "turn");
            }
        }
    }
}

impl Outbox for FakeFetch {
    fn send(&self, body: Value) -> Result<(), String> {
        self.bodies.lock().unwrap().push(body.clone());
        let r = body["ref"].as_str().unwrap_or_default().to_string();
        match body["op"].as_str().unwrap_or_default() {
            "turn" => {
                self.set(&r, "queued");
                if !self.hold_turns.load(Ordering::SeqCst) {
                    self.set(&r, "turn");
                }
            }
            "release" => {
                if body["ok"] == true {
                    self.set(&r, "done");
                } else {
                    self.fail(&r, "the component reported a failure");
                }
            }
            "progress" => {
                if self.cancel_on_progress.swap(false, Ordering::SeqCst) {
                    self.set(&r, "cancelled");
                }
            }
            "download" => {
                let url = body["url"].as_str().unwrap_or_default();
                let bytes = self.files.lock().unwrap().get(url).cloned();
                match bytes {
                    Some(b) => {
                        let p = self.dir.join(body["dest"].as_str().unwrap());
                        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                        std::fs::write(&p, &b).unwrap();
                        let ev = json!({"ts": "", "data": {"requester": "maps", "ref": r,
                            "done": b.len(), "total": b.len()}});
                        self.client().on_progress(ev.to_string().as_bytes());
                        self.set(&r, "done");
                    }
                    None => self.fail(&r, &format!("{url}: 404")),
                }
            }
            "cancel" => self.set(&r, "cancelled"),
            _ => {}
        }
        Ok(())
    }
}
