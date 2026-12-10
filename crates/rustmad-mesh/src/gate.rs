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
    let allowed = s.allow.contains(&msg.from);
    if !allowed && s.mode == Mode::Allowlist {
        return Decision::Ignore(Reason::NotAllowed);
    }
    let interval = Duration::from_secs(s.per_node_interval_secs);
    if let Some(last) = limits.last.get(&msg.from) {
        if now.saturating_duration_since(*last) < interval {
            return Decision::Ignore(Reason::NodeRate);
        }
    }
    // Forget old entries so the map does not grow with every node ever heard.
    limits
        .last
        .retain(|_, t| now.saturating_duration_since(*t) < interval);
    limits.last.insert(msg.from, now);
    Decision::Reply {
        scope: if allowed { Scope::All } else { Scope::Public },
    }
}
