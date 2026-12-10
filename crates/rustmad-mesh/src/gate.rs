//! Who gets an answer: direct messages only, BBS on, mode and allow list, per-node rate.

use crate::answer::Scope;
use crate::settings::{Mode, NodeId, Settings};
use crate::transport::InboundText;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A channel (broadcast) message, not to the home node.
    NotDirect,
    Disabled,
    NotAllowed,
    NodeRate,
    /// An allowed node's message came without PKI: `from` is not proven.
    NoPki,
    /// An allowed node's key differs from the pinned one.
    KeyMismatch,
    /// Too many requests for the whole BBS this minute.
    GlobalRate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Ignore(Reason),
    Reply { scope: Scope },
}

/// Time of the last accepted request of each node.
#[derive(Default)]
pub struct Limits {
    last: HashMap<NodeId, Instant>,
    recent: std::collections::VecDeque<Instant>,
}

/// Accepted requests of the whole BBS in one minute.
pub const GLOBAL_PER_MIN: usize = 12;

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Whether the message proves it comes from an allowed node: on the list, PKI, and the
/// key matches the pin (no pin yet — first use, the caller pins it).
fn trust(msg: &InboundText, s: &Settings) -> Result<bool, Reason> {
    if !s.allow.contains(&msg.from) {
        return Ok(false);
    }
    if !msg.pki || msg.public_key.is_empty() {
        return Err(Reason::NoPki);
    }
    match s.pins.get(&msg.from) {
        Some(pin) if *pin != hex(&msg.public_key) => Err(Reason::KeyMismatch),
        _ => Ok(true),
    }
}

pub fn decide(
    msg: &InboundText,
    me: NodeId,
    s: &Settings,
    limits: &mut Limits,
    now: Instant,
) -> Decision {
    if msg.to != me {
        return Decision::Ignore(Reason::NotDirect);
    }
    if !s.enabled {
        return Decision::Ignore(Reason::Disabled);
    }
    let allowed = match trust(msg, s) {
        Ok(true) => true,
        Ok(false) if s.mode == Mode::Allowlist => return Decision::Ignore(Reason::NotAllowed),
        Err(r) if s.mode == Mode::Allowlist => return Decision::Ignore(r),
        _ => false,
    };
    let interval = Duration::from_secs(s.per_node_interval_secs);
    if let Some(last) = limits.last.get(&msg.from) {
        if now.saturating_duration_since(*last) < interval {
            return Decision::Ignore(Reason::NodeRate);
        }
    }
    let minute = Duration::from_secs(60);
    while limits
        .recent
        .front()
        .is_some_and(|t| now.saturating_duration_since(*t) >= minute)
    {
        limits.recent.pop_front();
    }
    if limits.recent.len() >= GLOBAL_PER_MIN {
        return Decision::Ignore(Reason::GlobalRate);
    }
    limits.recent.push_back(now);
    // Forget old entries so the map does not grow with every node ever heard.
    limits
        .last
        .retain(|_, t| now.saturating_duration_since(*t) < interval);
    limits.last.insert(msg.from, now);
    Decision::Reply {
        scope: if allowed { Scope::All } else { Scope::Public },
    }
}
