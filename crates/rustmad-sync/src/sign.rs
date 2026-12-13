//! Signed requests between paired nodes. Header `X-Rustmad-Sync: <unix ts>:<hex mac>`,
//! mac = HMAC-SHA256(pair key, "METHOD\npath?query\nts\nhex(sha256(body))"). A request
//! more than 300 s off the receiver's clock is refused with `{"error":"clock","now":…}`:
//! a node without NTP drifts, so the caller can take the offset and sign again.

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

#[derive(Debug, PartialEq, Eq)]
pub enum VerifyError {
    Clock,
    Signature,
}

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
    method: &str,
    path_and_query: &str,
    ts: i64,
    body_hash: &[u8; 32],
) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key size");
    m.update(method.as_bytes());
    m.update(b"\n");
    m.update(path_and_query.as_bytes());
    m.update(b"\n");
    m.update(ts.to_string().as_bytes());
    m.update(b"\n");
    m.update(crate::hex(body_hash).as_bytes());
    m.finalize().into_bytes().into()
}

pub fn verify(
    key: &[u8; 32],
    method: &str,
    path_and_query: &str,
    ts: i64,
    body_hash: &[u8; 32],
    got: &[u8],
    now: i64,
) -> Result<(), VerifyError> {
    let want = mac(key, method, path_and_query, ts, body_hash);
    if !crate::ct_eq(&want, got) {
        return Err(VerifyError::Signature);
    }
    if (now - ts).abs() > WINDOW_SECS {
        return Err(VerifyError::Clock);
    }
    Ok(())
}

/// A signed request to `base` + `path` (path with its query). `offset`: seconds to add to
/// the own clock (the peer's clock minus ours, learned from a "clock" answer).
pub fn signed(
    c: &reqwest::Client,
    base: &str,
    key: &[u8; 32],
    offset: i64,
    method: reqwest::Method,
    path: &str,
    body: &[u8],
) -> reqwest::RequestBuilder {
    let ts = now() + offset;
    let m = mac(key, method.as_str(), path, ts, &body_hash(body));
    let rb = c
        .request(method, format!("{base}{path}"))
        .header(HEADER, format!("{ts}:{}", crate::hex(&m)));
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

/// Middleware for `/sync/*` (except `/sync/pair`): only the paired peer passes.
pub async fn require_peer(State(s): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let Some(p) = crate::peer::load(&s.cfg.peer_file) else {
        return refuse("signature");
    };
    let header = req
        .headers()
        .get(HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(':'))
        .and_then(|(ts, mac)| Some((ts.parse::<i64>().ok()?, crate::unhex(mac)?)));
    let Some((ts, got)) = header else {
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
    match verify(&p.key, &method, &pq, ts, &body_hash(&bytes), &got, now()) {
        Ok(()) => {
            next.run(Request::from_parts(parts, Body::from(bytes)))
                .await
        }
        Err(VerifyError::Clock) => refuse("clock"),
        Err(VerifyError::Signature) => refuse("signature"),
    }
}
