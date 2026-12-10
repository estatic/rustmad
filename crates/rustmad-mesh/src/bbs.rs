//! The BBS loop: direct messages in, answers out. Answers are worked out in parallel;
//! one sender puts whole answers on the air in order, paced and within the air budget.

use crate::answer::{Answer, Answers, Scope};
use crate::command::{parse, Command};
use crate::gate::{decide, Decision, Limits, Reason};
use crate::i18n::tr;
use crate::journal::{unix_now, Entry, Journal, Outcome};
use crate::session::{Session, Sessions};
use crate::settings::{NodeId, Settings, Store};
use crate::text::{split_packets, truncate_bytes};
use crate::transport::{Inbound, InboundText, LinkStatus, Transport};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

/// Answers worked out at once; more requests are dropped (journaled).
pub const MAX_ANSWERING: usize = 4;

/// How long a packet waits for its ack before the one resend.
const ACK_WAIT: Duration = Duration::from_secs(30);
/// Window of the air budget (`packets_per_min`).
const MINUTE: Duration = Duration::from_secs(60);

pub type LangFn = Arc<dyn Fn() -> String + Send + Sync>;

/// One answer: all its packets go out together.
struct Job {
    to: NodeId,
    parts: Vec<String>,
}

type Pending = Arc<Mutex<HashMap<u32, oneshot::Sender<bool>>>>;

pub struct Bbs {
    transport: Arc<dyn Transport>,
    answers: Arc<dyn Answers>,
    settings: Arc<Store>,
    lang: LangFn,
    journal: Arc<Journal>,
    link: watch::Receiver<LinkStatus>,
    sessions: Arc<Sessions>,
    limits: Mutex<Limits>,
    answering: Arc<tokio::sync::Semaphore>,
}

/// What one command produced.
struct Reply {
    parts: Vec<String>,
    outcome: Outcome,
}

impl Bbs {
    pub fn new(
        transport: Arc<dyn Transport>,
        answers: Arc<dyn Answers>,
        settings: Arc<Store>,
        lang: LangFn,
        journal: Arc<Journal>,
        link: watch::Receiver<LinkStatus>,
    ) -> Bbs {
        let ttl = Duration::from_secs(settings.get().session_ttl_secs);
        Bbs {
            transport,
            answers,
            settings,
            lang,
            journal,
            link,
            sessions: Arc::new(Sessions::new(ttl)),
            limits: Mutex::new(Limits::default()),
            answering: Arc::new(tokio::sync::Semaphore::new(MAX_ANSWERING)),
        }
    }

    /// Runs until `rx` closes.
    pub async fn run(self, mut rx: mpsc::Receiver<Inbound>) {
        let (job_tx, job_rx) = mpsc::channel::<Job>(64);
        let pending: Pending = Arc::default();
        tokio::spawn(send_loop(
            self.transport.clone(),
            self.settings.clone(),
            job_rx,
            pending.clone(),
        ));
        let me = Arc::new(self);
        while let Some(msg) = rx.recv().await {
            match msg {
                Inbound::Ack { request_id, ok } => {
                    let waiter = pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&request_id);
                    if let Some(w) = waiter {
                        let _ = w.send(ok);
                    }
                }
                Inbound::Text(m) => me.clone().handle(m, job_tx.clone()),
                Inbound::Other => {}
            }
        }
    }

    fn own_node(&self) -> Option<NodeId> {
        match &*self.link.borrow() {
            LinkStatus::Up(info) => Some(info.num),
            LinkStatus::Down(_) => None,
        }
    }

    fn handle(self: Arc<Self>, m: InboundText, jobs: mpsc::Sender<Job>) {
        let Some(me) = self.own_node() else { return };
        let s = self.settings.get();
        let now = Instant::now().into_std();
        let decision = {
            let mut limits = self.limits.lock().unwrap_or_else(|e| e.into_inner());
            decide(&m, me, &s, &mut limits, now)
        };
        let allowed = s.allow.contains(&m.from);
        let (from, command): (NodeId, String) = (m.from, m.text.chars().take(200).collect());
        let entry = move |outcome: Outcome, packets: u32, ms: u64| Entry {
            ts: unix_now(),
            from,
            allowed,
            command: command.clone(),
            outcome,
            packets,
            ms,
        };
        let scope = match decision {
            Decision::Ignore(Reason::NotDirect) => return,
            Decision::Ignore(Reason::NodeRate) => {
                self.journal.append(&entry(Outcome::RateLimited, 0, 0));
                return;
            }
            Decision::Ignore(r) => {
                self.journal.append(&entry(Outcome::Ignored(r), 0, 0));
                return;
            }
            Decision::Reply { scope } => scope,
        };
        if scope == Scope::All && !s.pins.contains_key(&m.from) {
            self.pin(m.from, &m.public_key);
        }
        let Ok(permit) = self.answering.clone().try_acquire_owned() else {
            self.journal.append(&entry(Outcome::RateLimited, 0, 0));
            return;
        };
        tokio::spawn(async move {
            let _permit = permit;
            let t0 = Instant::now();
            let reply = self.reply(parse(&m.text), m.from, scope, &s).await;
            let ms = t0.elapsed().as_millis() as u64;
            self.journal
                .append(&entry(reply.outcome, reply.parts.len() as u32, ms));
            if !reply.parts.is_empty() {
                let _ = jobs
                    .send(Job {
                        to: m.from,
                        parts: reply.parts,
                    })
                    .await;
            }
        });
    }

    /// Pins the key of an allowed node on its first PKI message.
    fn pin(&self, node: NodeId, key: &[u8]) {
        let key = crate::gate::hex(key);
        // The list may have changed since the decision: pin only a node still allowed
        // and still without a pin.
        let r = self.settings.update(|s| {
            if s.allow.contains(&node) && !s.pins.contains_key(&node) {
                s.pins.insert(node, key);
            }
        });
        if let Err(e) = r {
            eprintln!("rustmad-mesh: pin {node}: {e}");
        }
    }

    fn one(&self, key: &str, outcome: Outcome) -> Reply {
        Reply {
            parts: vec![tr(&(self.lang)(), key)],
            outcome,
        }
    }

    async fn reply(&self, cmd: Command, from: NodeId, scope: Scope, s: &Settings) -> Reply {
        let now = || Instant::now().into_std();
        match cmd {
            Command::Help => self.one("help", Outcome::Help),
            Command::Empty => self.one("empty", Outcome::Empty),
            Command::Question(q) => {
                let lang = (self.lang)();
                // One LLM session per node and scope, so a public-scope request never
                // continues a conversation held under the whole base. The core accepts
                // only [A-Za-z0-9._-] in a session id.
                let session_id = format!("{:08x}-{}", from.0, scope.as_str());
                let answer = self.answers.answer(&q, scope, &session_id, &lang).await;
                let p = split_packets(answer.text(), s.packet_bytes, s.max_packets);
                let (hits, outcome) = match answer {
                    Answer::Llm { .. } => (Vec::new(), Outcome::Llm),
                    Answer::Hits { hits, .. } => (hits, Outcome::Search),
                    Answer::Nothing { .. } => (Vec::new(), Outcome::Nothing),
                    Answer::CoreDown { .. } => (Vec::new(), Outcome::CoreDown),
                };
                let session = Session {
                    scope,
                    hits,
                    hit_pos: [0; 3],
                    rest: p.rest,
                };
                self.sessions.put(from, session, now());
                Reply {
                    parts: p.parts,
                    outcome,
                }
            }
            Command::More(n) => {
                let i = usize::from(n.max(1)) - 1;
                let Some(mut sess) = self
                    .sessions
                    .get(&from, now())
                    .filter(|x| i < x.hits.len() && readable(x.scope, scope))
                else {
                    return self.one("no_session", Outcome::NoSession);
                };
                let text = &sess.hits[i].text;
                let start = text.len() - text[sess.hit_pos[i].min(text.len())..].trim_start().len();
                let piece = truncate_bytes(&text[start..], s.packet_bytes).to_string();
                if piece.is_empty() {
                    return self.one("end", Outcome::More);
                }
                sess.hit_pos[i] = start + piece.len();
                self.sessions.put(from, sess, now());
                Reply {
                    parts: vec![piece],
                    outcome: Outcome::More,
                }
            }
            Command::Continue => {
                let Some(mut sess) = self
                    .sessions
                    .get(&from, now())
                    .filter(|x| x.rest.is_some() && readable(x.scope, scope))
                else {
                    return self.one("no_session", Outcome::NoSession);
                };
                let rest = sess.rest.take().unwrap_or_default();
                let p = split_packets(&rest, s.packet_bytes, s.max_packets);
                sess.rest = p.rest;
                self.sessions.put(from, sess, now());
                Reply {
                    parts: p.parts,
                    outcome: Outcome::Continue,
                }
            }
        }
    }
}

/// A session made under `made` may be read under `now`: never wider than today's scope.
fn readable(made: Scope, now: Scope) -> bool {
    !(made == Scope::All && now == Scope::Public)
}

/// Sends whole answers one after another: a gap between packets, at most
/// `packets_per_min` in any minute, one resend when a packet gets no ack.
async fn send_loop(
    transport: Arc<dyn Transport>,
    settings: Arc<Store>,
    mut jobs: mpsc::Receiver<Job>,
    pending: Pending,
) {
    let mut sent: VecDeque<Instant> = VecDeque::new();
    let mut last: Option<Instant> = None;
    'jobs: while let Some(job) = jobs.recv().await {
        for part in &job.parts {
            for _attempt in 0..2 {
                let s = settings.get();
                if !s.enabled {
                    continue 'jobs;
                }
                if let Some(l) = last {
                    tokio::time::sleep_until(l + Duration::from_secs(s.packet_gap_secs)).await;
                }
                loop {
                    let now = Instant::now();
                    while sent
                        .front()
                        .is_some_and(|t| now.duration_since(*t) >= MINUTE)
                    {
                        sent.pop_front();
                    }
                    if sent.len() < s.packets_per_min.max(1) as usize {
                        break;
                    }
                    let oldest = *sent.front().expect("non-empty");
                    tokio::time::sleep_until(oldest + MINUTE).await;
                }
                let now = Instant::now();
                last = Some(now);
                sent.push_back(now);
                let id = match transport.send_text(job.to, part).await {
                    Ok(id) => id,
                    Err(e) => {
                        eprintln!("rustmad-mesh: send to {}: {e}", job.to);
                        continue;
                    }
                };
                let (tx, rx) = oneshot::channel();
                pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(id, tx);
                let acked = matches!(tokio::time::timeout(ACK_WAIT, rx).await, Ok(Ok(true)));
                pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                if acked {
                    break;
                }
            }
        }
    }
}
