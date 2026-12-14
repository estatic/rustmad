//! Signed requests between paired nodes. Header `X-Rustmad-Sync: <ts>:<nonce>:<hex mac>`,
//! mac = HMAC-SHA256(pair key,
//! "direction\nMETHOD\npath?query\nts\nnonce\nhex(sha256(body))"), direction =
//! `issuer->joiner` or `joiner->issuer` (the roles in the pair, see [`crate::peer::Role`]):
//! a request cannot be reflected to its sender, even when both nodes have one name. A
//! nonce seen inside the window is refused (no replay). A request more
//! than 300 s off the receiver's clock is refused with `{"error":"clock","now":…}`: a
//! node without NTP drifts, so the caller can take the offset and sign again.

use crate::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const HEADER: &str = "x-rustmad-sync";
pub const WINDOW_SECS: i64 = 300;
/// The largest request body a peer may send (requests are small; data comes in answers).
pub const MAX_BODY: usize = 1 << 20;

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn body_hash(body: &[u8]) -> [u8; 32] {
    Sha256::digest(body).into()
}

pub fn mac(
    key: &[u8; 32],
    direction: &str,
    method: &str,
    path_and_query: &str,
    ts: i64,
    nonce: &str,
    body_hash: &[u8; 32],
) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key size");
    for part in [direction, method, path_and_query, &ts.to_string(), nonce] {
        m.update(part.as_bytes());
        m.update(b"\n");
    }
    m.update(crate::hex(body_hash).as_bytes());
    m.finalize().into_bytes().into()
}

/// Nonces seen inside the window (filled only after a valid mac: only the key holder).
#[derive(Default)]
pub struct Nonces {
    seen: std::sync::Mutex<std::collections::HashMap<String, i64>>,
}

impl Nonces {
    /// True when the nonce is new; it is then remembered until the window is over.
    pub fn fresh(&self, nonce: &str, ts: i64, now: i64) -> bool {
        let mut g = self.seen.lock().unwrap();
        g.retain(|_, t| (now - *t).abs() <= 2 * WINDOW_SECS);
        if g.contains_key(nonce) {
            return false;
        }
        g.insert(nonce.to_string(), ts);
        true
    }
}

fn new_nonce() -> String {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).expect("random");
    crate::hex(&b)
}

/// A paired peer as the caller sees it: where, the key, its name, the clock offset.
#[derive(Clone)]
pub struct Conn {
    pub client: reqwest::Client,
    pub base: String,
    pub key: [u8; 32],
    /// The own role in the pair (gives the direction in the mac).
    pub from: crate::peer::Role,
    /// Seconds to add to the own clock (the peer's clock minus ours).
    pub offset: i64,
}

impl Conn {
    pub fn req(&self, method: reqwest::Method, path: &str, body: &[u8]) -> reqwest::RequestBuilder {
        signed(
            &self.client,
            &self.base,
            &self.key,
            self.offset,
            self.from,
            method,
            path,
            body,
        )
    }
}

/// A signed request to `base` + `path` (path with its query), sent by the side `from`.
#[allow(clippy::too_many_arguments)]
pub fn signed(
    c: &reqwest::Client,
    base: &str,
    key: &[u8; 32],
    offset: i64,
    from: crate::peer::Role,
    method: reqwest::Method,
    path: &str,
    body: &[u8],
) -> reqwest::RequestBuilder {
    let ts = now() + offset;
    let n = new_nonce();
    let m = mac(
        key,
        &from.sending(),
        method.as_str(),
        path,
        ts,
        &n,
        &body_hash(body),
    );
    let rb = c
        .request(method, format!("{base}{path}"))
        .header(HEADER, format!("{ts}:{n}:{}", crate::hex(&m)));
    if body.is_empty() {
        rb
    } else {
        rb.header("content-type", "application/json")
            .body(body.to_vec())
    }
}

fn refuse(word: &str) -> Response {
    let mut v = serde_json::json!({"error": word});
    if word == "clock" {
        v["now"] = now().into();
    }
    (StatusCode::UNAUTHORIZED, Json(v)).into_response()
}

fn parse_header(v: &str) -> Option<(i64, String, Vec<u8>)> {
    let mut it = v.splitn(3, ':');
    let ts = it.next()?.parse::<i64>().ok()?;
    let nonce = it.next()?;
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((ts, nonce.to_string(), crate::unhex(it.next()?)?))
}

/// Middleware for `/sync/*` (except `/sync/pair`): only the paired peer passes.
pub async fn require_peer(State(s): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let Some(p) = crate::peer::load(&s.cfg.peer_file) else {
        return refuse("signature");
    };
    let header = req
        .headers()
        .get(HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_header);
    let Some((ts, nonce, got)) = header else {
        return refuse("signature");
    };
    let method = req.method().as_str().to_string();
    let pq = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_default();
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_BODY).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "too large").into_response();
    };
    let want = mac(
        &p.key,
        &p.role.other().sending(),
        &method,
        &pq,
        ts,
        &nonce,
        &body_hash(&bytes),
    );
    if !crate::ct_eq(&want, &got) {
        return refuse("signature");
    }
    let now = now();
    if (now - ts).abs() > WINDOW_SECS {
        return refuse("clock");
    }
    if !s.nonces.fresh(&nonce, ts, now) {
        return refuse("replay");
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}
