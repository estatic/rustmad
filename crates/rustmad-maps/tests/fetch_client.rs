//! The maps side of the fetch queue protocol, with a recording outbox.

use rustmad_maps::fetch::{FetchClient, Outbox, Until, Waiting};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Rec(Mutex<Vec<Value>>);

impl Outbox for Rec {
    fn send(&self, body: Value) -> Result<(), String> {
        self.0.lock().unwrap().push(body);
        Ok(())
    }
}

impl Rec {
    fn n(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

fn turn(r: &str) -> Value {
    json!({"op": "turn", "ref": r, "label": "map tiles: monaco", "bytes": 10})
}

fn st(c: &FetchClient, r: &str, state: &str) {
    c.on_task(r, json!({"ref": r, "state": state}).to_string().as_bytes());
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

type Seen = Arc<Mutex<Vec<Option<Waiting>>>>;

fn spawn_req(
    c: &Arc<FetchClient>,
    body: Value,
    until: Until,
) -> (tokio::task::JoinHandle<Result<(), String>>, Seen) {
    let seen: Seen = Default::default();
    let s2 = seen.clone();
    let c = c.clone();
    let h = tokio::spawn(async move {
        c.request(body, until, &move |w| s2.lock().unwrap().push(w))
            .await
    });
    (h, seen)
}

#[tokio::test]
async fn request_waits_for_turn() {
    let rec = Arc::new(Rec::default());
    let c = FetchClient::new("maps", rec.clone());
    c.set_online(true);
    let (h, seen) = spawn_req(&c, turn("maps:tiles:1:monaco"), Until::Turn);
    settle().await;
    assert_eq!(rec.n(), 1);
    st(&c, "maps:tiles:1:monaco", "queued");
    settle().await;
    assert!(!h.is_finished());
    st(&c, "maps:tiles:1:monaco", "turn");
    assert_eq!(h.await.unwrap(), Ok(()));
    assert_eq!(rec.n(), 1);
    let seen = seen.lock().unwrap().clone();
    assert!(seen.contains(&Some(Waiting::Queue)), "{seen:?}");
    assert_eq!(seen.last(), Some(&None));
}

#[tokio::test]
async fn failed_and_cancelled_are_errors() {
    let c = FetchClient::new("maps", Arc::new(Rec::default()));
    c.set_online(true);
    let (h, _) = spawn_req(&c, turn("a"), Until::Turn);
    settle().await;
    c.on_task("a", br#"{"ref":"a","state":"failed","reason":"disk full"}"#);
    assert_eq!(h.await.unwrap(), Err("disk full".to_string()));
    let (h, _) = spawn_req(&c, turn("b"), Until::Done);
    settle().await;
    st(&c, "b", "cancelled");
    assert_eq!(h.await.unwrap(), Err("cancelled in Downloads".to_string()));
}

#[tokio::test]
async fn offline_does_not_send_then_sends_on_online() {
    let rec = Arc::new(Rec::default());
    let c = FetchClient::new("maps", rec.clone());
    let (h, seen) = spawn_req(&c, turn("a"), Until::Turn);
    settle().await;
    assert_eq!(rec.n(), 0);
    assert_eq!(seen.lock().unwrap().last(), Some(&Some(Waiting::Offline)));
    c.set_online(true);
    settle().await;
    assert_eq!(rec.n(), 1);
    st(&c, "a", "turn");
    h.await.unwrap().unwrap();
}

#[tokio::test]
async fn resend_on_online() {
    let rec = Arc::new(Rec::default());
    let c = FetchClient::new("maps", rec.clone());
    c.set_online(true);
    let (h, _) = spawn_req(&c, turn("a"), Until::Turn);
    settle().await;
    assert_eq!(rec.n(), 1);
    c.set_online(false);
    settle().await;
    c.set_online(true);
    settle().await;
    assert_eq!(rec.n(), 2, "no state seen: send again");
    st(&c, "a", "queued");
    c.set_online(false);
    settle().await;
    c.set_online(true);
    settle().await;
    assert_eq!(rec.n(), 2, "queued: fetch has it");
    st(&c, "a", "turn");
    h.await.unwrap().unwrap();
}

#[tokio::test]
async fn cleared_state_forgotten() {
    let c = FetchClient::new("maps", Arc::new(Rec::default()));
    st(&c, "a", "done");
    assert_eq!(c.state("a").as_deref(), Some("done"));
    c.on_task("a", b"");
    assert_eq!(c.state("a"), None);
}

#[tokio::test]
async fn progress_only_for_maps() {
    let c = FetchClient::new("maps", Arc::new(Rec::default()));
    let ev = |req: &str, done: u64| {
        json!({"ts": "x", "data": {"requester": req, "ref": "p", "done": done, "total": 100}})
            .to_string()
    };
    c.on_progress(ev("library", 5).as_bytes());
    assert_eq!(c.progress("p"), None);
    c.on_progress(ev("maps", 7).as_bytes());
    assert_eq!(c.progress("p"), Some((7, Some(100))));
}

#[tokio::test]
async fn offline_client_never_sends() {
    let c = FetchClient::offline("maps");
    assert!(!c.is_online());
    assert!(c.send(json!({})).is_err());
}
