//! Per-node memory between messages: the last found items and the unsent rest.

use crate::answer::Scope;
use crate::settings::NodeId;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One found item: its title and the text sent piece by piece on `1`–`3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Scope of the question that made the session; a narrower scope cannot read it.
    pub scope: Scope,
    pub hits: Vec<Hit>,
    /// Bytes of `hits[i].text` already sent.
    pub hit_pos: [usize; 3],
    /// Text of the last answer that did not fit (`+`).
    pub rest: Option<String>,
}

/// Most sessions kept; the least recently touched go first.
pub const MAX_SESSIONS: usize = 256;

pub struct Sessions {
    ttl: Duration,
    map: Mutex<HashMap<NodeId, (Session, Instant)>>,
}

impl Sessions {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            map: Mutex::new(HashMap::new()),
        }
    }

    /// The node's session, if it was touched less than `ttl` ago. Expired ones are dropped.
    pub fn get(&self, node: &NodeId, now: Instant) -> Option<Session> {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (_, at)| now.saturating_duration_since(*at) <= self.ttl);
        map.get(node).map(|(s, _)| s.clone())
    }

    pub fn put(&self, node: NodeId, session: Session, now: Instant) {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.insert(node, (session, now));
        while map.len() > MAX_SESSIONS {
            let Some(oldest) = map.iter().min_by_key(|(_, (_, at))| *at).map(|(k, _)| *k) else {
                break;
            };
            map.remove(&oldest);
        }
    }

    pub fn len(&self) -> usize {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
