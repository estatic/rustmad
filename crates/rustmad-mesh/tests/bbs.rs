//! The BBS loop with a fake node and a fake answerer, on paused time.

use rustmad_mesh::answer::{Answer, Answers, Scope};
use rustmad_mesh::bbs::Bbs;
use rustmad_mesh::gate::Reason;
use rustmad_mesh::journal::{Journal, Outcome};
use rustmad_mesh::session::Hit;
use rustmad_mesh::settings::{Mode, NodeId, Settings, Store};
use rustmad_mesh::transport::{
    Inbound, InboundText, LinkStatus, NodeInfo, Transport, TransportError,
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

const ME: NodeId = NodeId(1);
const A: NodeId = NodeId(2);
const B: NodeId = NodeId(3);

#[derive(Default)]
struct FakeNode {
    sent: Mutex<Vec<(NodeId, String, Instant, u32)>>,
    acks: Mutex<Option<mpsc::Sender<Inbound>>>,
    no_acks: AtomicBool,
    next: AtomicU32,
}

#[async_trait::async_trait]
impl Transport for FakeNode {
    async fn connect(&self) -> Result<NodeInfo, TransportError> {
        unreachable!()
    }
    async fn recv(&self) -> Result<Option<Inbound>, TransportError> {
        unreachable!()
    }
    async fn send_text(&self, to: NodeId, text: &str) -> Result<u32, TransportError> {
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 100;
        self.sent
            .lock()
            .unwrap()
            .push((to, text.to_string(), Instant::now(), id));
        if !self.no_acks.load(Ordering::SeqCst) {
            if let Some(tx) = self.acks.lock().unwrap().clone() {
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let _ = tx
                        .send(Inbound::Ack {
                            request_id: id,
                            ok: true,
                        })
                        .await;
                });
            }
        }
        Ok(id)
    }
}

#[derive(Default)]
struct FakeAnswers {
    hang: AtomicBool,
    calls: Mutex<Vec<(String, Scope)>>,
    sessions: Mutex<Vec<String>>,
    reply: Mutex<Option<Answer>>,
}

#[async_trait::async_trait]
impl Answers for FakeAnswers {
    async fn answer(&self, q: &str, scope: Scope, s: &str, _l: &str) -> Answer {
        self.calls.lock().unwrap().push((q.to_string(), scope));
        self.sessions.lock().unwrap().push(s.to_string());
        if self.hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        self.reply.lock().unwrap().clone().unwrap_or(Answer::Llm {
            text: format!("answer to {q}"),
        })
    }
}

struct Rig {
    store: Arc<Store>,
    node: Arc<FakeNode>,
    answers: Arc<FakeAnswers>,
    journal: Arc<Journal>,
    tx: mpsc::Sender<Inbound>,
    _dir: tempfile::TempDir,
}

fn rig(settings: Settings) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path()));
    store.set(settings).unwrap();
    let journal = Arc::new(Journal::open(dir.path(), 30).unwrap());
    let node = Arc::new(FakeNode::default());
    let answers = Arc::new(FakeAnswers::default());
    let (tx, rx) = mpsc::channel(64);
    *node.acks.lock().unwrap() = Some(tx.clone());
    let info = NodeInfo {
        num: ME,
        long_name: "home".into(),
        short_name: "H".into(),
        firmware: "x".into(),
        nodes: vec![],
    };
    let (_st, link) = watch::channel(LinkStatus::Up(info));
    std::mem::forget(_st);
    let lang: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(|| "en".to_string());
    let bbs = Bbs::new(
        node.clone(),
        answers.clone(),
        store.clone(),
        lang,
        journal.clone(),
        link,
    );
    tokio::spawn(bbs.run(rx));
    Rig {
        store,
        node,
        answers,
        journal,
        tx,
        _dir: dir,
    }
}

fn on() -> Settings {
    Settings {
        enabled: true,
        mode: Mode::Allowlist,
        allow: vec![A, B],
        ..Settings::default()
    }
}

async fn say(r: &Rig, from: NodeId, text: &str) {
    let m = InboundText {
        id: 9,
        from,
        to: ME,
        channel: 0,
        text: text.into(),
        pki: true,
        public_key: vec![7, 7],
    };
    r.tx.send(Inbound::Text(m)).await.unwrap();
}

async fn settle(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await;
}

fn sent(r: &Rig) -> Vec<(NodeId, String, Instant, u32)> {
    r.node.sent.lock().unwrap().clone()
}

#[tokio::test(start_paused = true)]
async fn question_is_answered_in_paced_packets() {
    let r = rig(on());
    *r.answers.reply.lock().unwrap() = Some(Answer::Llm {
        text: "слово ".repeat(70),
    }); // 770 B → 5 packets
    say(&r, A, "что такое ток").await;
    settle(120).await;
    let s = sent(&r);
    assert_eq!(s.len(), 3);
    assert!(s.iter().all(|x| x.0 == A));
    assert!(s[0].1.starts_with("1/5 "), "{}", s[0].1);
    for w in s.windows(2) {
        assert!(w[1].2 - w[0].2 >= Duration::from_secs(5));
    }
    assert_eq!(
        r.answers.calls.lock().unwrap()[0],
        ("что такое ток".to_string(), Scope::All)
    );
}

#[tokio::test(start_paused = true)]
async fn plus_sends_the_rest() {
    let r = rig(on());
    *r.answers.reply.lock().unwrap() = Some(Answer::Llm {
        text: "слово ".repeat(70),
    });
    say(&r, A, "q").await;
    settle(60).await;
    say(&r, A, "+").await;
    settle(60).await;
    let s = sent(&r);
    assert_eq!(s.len(), 5, "{s:?}");
    assert_eq!(r.answers.calls.lock().unwrap().len(), 1);
    let j = r.journal.tail(10);
    assert_eq!(j.last().unwrap().outcome, Outcome::Continue);
}

#[tokio::test(start_paused = true)]
async fn more_reads_a_found_item() {
    let r = rig(on());
    let hits = vec![Hit {
        title: "Ток".into(),
        text: "Ток — движение зарядов.".into(),
    }];
    *r.answers.reply.lock().unwrap() = Some(Answer::Hits {
        text: "found".into(),
        hits,
    });
    say(&r, A, "1").await; // no session yet
    settle(40).await;
    say(&r, A, "q").await;
    settle(40).await;
    say(&r, A, "1").await;
    settle(40).await;
    let texts: Vec<String> = sent(&r).into_iter().map(|x| x.1).collect();
    assert_eq!(texts[0], "Nothing to continue. Send a question first.");
    assert_eq!(texts[1], "found");
    assert_eq!(texts[2], "Ток — движение зарядов.");
}

#[tokio::test(start_paused = true)]
async fn help_and_empty_do_not_call_the_core() {
    let r = rig(on());
    say(&r, A, "HELP").await;
    say(&r, B, "   ").await;
    settle(60).await;
    assert_eq!(sent(&r).len(), 2);
    assert!(r.answers.calls.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn global_limit_and_no_interleaving() {
    let r = rig(Settings {
        max_packets: 5,
        ..on()
    });
    *r.answers.reply.lock().unwrap() = Some(Answer::Llm {
        text: "слово ".repeat(80),
    }); // 960 B → 5+
    say(&r, A, "q").await;
    say(&r, B, "q").await;
    settle(600).await;
    let s = sent(&r);
    assert_eq!(s.len(), 10);
    // A's answer goes out whole before B's (or the other way round).
    let first = s[0].0;
    assert!(s[..5].iter().all(|x| x.0 == first));
    assert!(s[5..].iter().all(|x| x.0 != first));
    for (i, p) in s.iter().enumerate() {
        let in_window = s[i..]
            .iter()
            .filter(|q| q.2 - p.2 < Duration::from_secs(60))
            .count();
        assert!(in_window <= 6, "{in_window} packets within a minute");
    }
}

#[tokio::test(start_paused = true)]
async fn missing_ack_resends_once() {
    let r = rig(on());
    r.node.no_acks.store(true, Ordering::SeqCst);
    say(&r, A, "q").await;
    settle(300).await;
    let s = sent(&r);
    assert_eq!(s.len(), 2, "{s:?}");
    assert_eq!(s[0].1, s[1].1);
}

#[tokio::test(start_paused = true)]
async fn disabled_and_strangers_get_silence_and_a_journal_line() {
    let r = rig(Settings {
        enabled: false,
        ..on()
    });
    say(&r, A, "q").await;
    settle(10).await;
    assert!(sent(&r).is_empty());
    assert_eq!(
        r.journal.tail(1)[0].outcome,
        Outcome::Ignored(Reason::Disabled)
    );

    let r = rig(on());
    say(&r, NodeId(99), "q").await;
    settle(10).await;
    assert!(sent(&r).is_empty());
    let e = &r.journal.tail(1)[0];
    assert_eq!(
        (e.outcome.clone(), e.allowed),
        (Outcome::Ignored(Reason::NotAllowed), false)
    );
}

#[tokio::test(start_paused = true)]
async fn too_fast_requests_are_dropped() {
    let r = rig(on());
    say(&r, A, "q1").await;
    settle(5).await;
    say(&r, A, "q2").await;
    settle(60).await;
    assert_eq!(r.answers.calls.lock().unwrap().len(), 1);
    assert!(r
        .journal
        .tail(10)
        .iter()
        .any(|e| e.outcome == Outcome::RateLimited));
}

#[tokio::test(start_paused = true)]
async fn channel_messages_are_not_journaled() {
    let r = rig(on());
    let m = InboundText {
        id: 1,
        from: A,
        to: NodeId(0xffffffff),
        channel: 0,
        text: "hi all".into(),
        pki: false,
        public_key: vec![],
    };
    r.tx.send(Inbound::Text(m)).await.unwrap();
    settle(10).await;
    assert!(sent(&r).is_empty());
    assert!(r.journal.tail(10).is_empty());
}

#[tokio::test(start_paused = true)]
async fn first_pki_request_pins_the_key() {
    let r = rig(on());
    say(&r, A, "q").await;
    settle(40).await;
    assert_eq!(r.store.get().pins.get(&A).map(String::as_str), Some("0707"));
}

#[tokio::test(start_paused = true)]
async fn narrowed_scope_cannot_read_old_results() {
    let r = rig(on());
    let hits = vec![Hit {
        title: "Diary".into(),
        text: "private text".into(),
    }];
    *r.answers.reply.lock().unwrap() = Some(Answer::Hits {
        text: "found".into(),
        hits,
    });
    say(&r, A, "q").await;
    settle(40).await;
    // A leaves the allow list; the BBS is open to everyone.
    r.store
        .set(Settings {
            mode: Mode::Open,
            allow: vec![B],
            ..on()
        })
        .unwrap();
    say(&r, A, "1").await;
    settle(40).await;
    let texts: Vec<String> = sent(&r).into_iter().map(|x| x.1).collect();
    assert_eq!(
        texts.last().unwrap(),
        "Nothing to continue. Send a question first."
    );
    assert!(!texts.iter().any(|t| t.contains("private")));
}

#[tokio::test(start_paused = true)]
async fn at_most_four_answers_at_once() {
    let r = rig(Settings {
        mode: Mode::Open,
        ..on()
    });
    r.answers.hang.store(true, Ordering::SeqCst);
    for n in 10..15 {
        say(&r, NodeId(n), "q").await;
    }
    settle(5).await;
    assert_eq!(r.answers.calls.lock().unwrap().len(), 4);
    assert!(r
        .journal
        .tail(10)
        .iter()
        .any(|e| e.outcome == Outcome::RateLimited));
}

#[tokio::test(start_paused = true)]
async fn llm_sessions_are_split_by_scope() {
    let r = rig(Settings {
        mode: Mode::Open,
        ..on()
    });
    say(&r, A, "q").await;
    settle(40).await;
    // Same `from`, no PKI: a spoofer gets public scope and must not share the LLM session.
    let m = InboundText {
        id: 10,
        from: A,
        to: ME,
        channel: 0,
        text: "q2".into(),
        pki: false,
        public_key: vec![],
    };
    r.tx.send(Inbound::Text(m)).await.unwrap();
    settle(40).await;
    let calls = r.answers.calls.lock().unwrap().clone();
    assert_eq!(
        calls.iter().map(|c| c.1).collect::<Vec<_>>(),
        [Scope::All, Scope::Public]
    );
    let sessions = r.answers.sessions.lock().unwrap().clone();
    assert_ne!(sessions[0], sessions[1]);
    // The core accepts only [A-Za-z0-9._-] in a session id.
    for id in &sessions {
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "bad session id {id}"
        );
    }
}
