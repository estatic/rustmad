//! Requests from components and queue tasks.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Link schemes curl fetches for us. `file:` is refused: it would copy server files.
pub const SCHEMES: &[&str] = &["http", "https", "ftp", "ftps", "sftp", "scp"];
pub const MAX_REF: usize = 96;
pub const MAX_DEST: usize = 255;

/// A message on `rustmad/fetch/requests/<requester>`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    Download {
        r#ref: String,
        url: String,
        dest: String,
        #[serde(default)]
        label: Option<String>,
    },
    Turn {
        r#ref: String,
        label: String,
        #[serde(default)]
        bytes: Option<u64>,
    },
    Release {
        r#ref: String,
        ok: bool,
    },
    Progress {
        r#ref: String,
        done: u64,
        #[serde(default)]
        total: Option<u64>,
    },
    Cancel {
        r#ref: String,
    },
}

impl Request {
    pub fn r#ref(&self) -> &str {
        match self {
            Request::Download { r#ref, .. }
            | Request::Turn { r#ref, .. }
            | Request::Release { r#ref, .. }
            | Request::Progress { r#ref, .. }
            | Request::Cancel { r#ref } => r#ref,
        }
    }
}

pub fn valid_ref(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= MAX_REF
        && r.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

/// Relative path with plain parts only.
pub fn valid_dest(d: &str) -> bool {
    !d.is_empty()
        && d.len() <= MAX_DEST
        && !d.starts_with('/')
        && !d.contains('\\')
        && !d.chars().any(char::is_control)
        && d.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

pub fn scheme(url: &str) -> Option<String> {
    let (s, rest) = url.split_once("://")?;
    (!rest.is_empty()).then(|| s.to_ascii_lowercase())
}

/// Parse and check a request from `requester`.
pub fn parse_request(requester: &str, body: &[u8]) -> Result<Request, String> {
    if !rustmad_component::manifest::is_component_id(requester) {
        return Err(format!("bad requester {requester:?}"));
    }
    let r: Request = serde_json::from_slice(body).map_err(|e| format!("bad request: {e}"))?;
    if !valid_ref(r.r#ref()) {
        return Err(format!("bad ref {:?}", r.r#ref()));
    }
    if let Request::Download { url, dest, .. } = &r {
        match scheme(url) {
            Some(s) if SCHEMES.contains(&s.as_str()) => {}
            _ => {
                return Err(format!(
                    "unsupported link (allowed: {})",
                    SCHEMES.join(", ")
                ))
            }
        }
        if !valid_dest(dest) {
            return Err(format!("bad dest {dest:?}"));
        }
    }
    Ok(r)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Kind {
    Download { url: String, dest: String },
    Turn { bytes: Option<u64> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Queued,
    Running,
    Turn,
    Done,
    Failed,
    Cancelled,
}

impl State {
    pub fn active(self) -> bool {
        matches!(self, State::Queued | State::Running | State::Turn)
    }
    pub fn name(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Running => "running",
            State::Turn => "turn",
            State::Done => "done",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: u64,
    pub requester: String,
    pub r#ref: String,
    #[serde(flatten)]
    pub kind: Kind,
    pub label: String,
    pub state: State,
    pub done: u64,
    pub total: Option<u64>,
    pub created: i64,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    pub reason: Option<String>,
}

/// Retained message on `rustmad/fetch/tasks/<requester>/<ref>` (no link: it may hold a login).
pub fn state_message(t: &Task) -> Value {
    let mut m = json!({
        "ref": t.r#ref,
        "state": t.state.name(),
        "ts": rustmad_component::events::now_rfc3339(),
    });
    if let Kind::Download { dest, .. } = &t.kind {
        m["dest"] = dest.clone().into();
    }
    if t.state == State::Done {
        m["bytes"] = t.done.into();
    }
    if let Some(r) = &t.reason {
        m["reason"] = r.clone().into();
    }
    m
}

/// A link without the user info, for logs and pages.
pub fn safe_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, path) = rest.split_at(end);
    let host = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    format!("{scheme}://{host}{path}")
}
