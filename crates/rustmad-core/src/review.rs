//! Route review (maps + LLM): the ZeroClaw agent `reviewer` proposes points and settings;
//! core re-measures the old and the new route with the maps component and judges which is
//! better. Numbers shown to the user never come from the model's text.

use serde::Serialize;
use serde_json::{Map, Value};

/// At most this many route points (as the maps router).
pub const MAX_POINTS: usize = 25;
/// At most this many characters of the user's wish.
pub const MAX_WISH_CHARS: usize = 300;
/// At most this many `why` lines, each at most this many characters.
const MAX_WHY: usize = 5;
const MAX_WHY_CHARS: usize = 300;
/// Route settings keys and levels the maps router knows.
pub const SETTING_KEYS: [&str; 8] = [
    "motorway", "trunk", "primary", "ferry", "tunnel", "bridge", "track", "people",
];
pub const LEVELS: [&str; 4] = ["allow", "little", "strong", "forbid"];
/// People-km must drop by at least this share to count as better.
const PEOPLE_KM_MARGIN: f64 = 0.01;

/// The reviewer's proposal, validated.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub points: Option<Vec<[f64; 2]>>,
    pub settings: Option<Map<String, Value>>,
    pub why: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Better,
    NotBetter,
    Unchanged,
    /// The route breaks settings, but the reviewer found nothing better.
    NoBetterFound,
    Invalid,
}

/// The last JSON object of the answer: the last fenced ```json block, else the last
/// top-level `{…}`.
fn last_json(answer: &str) -> Option<Value> {
    let mut found = None;
    let mut rest = answer;
    while let Some(i) = rest.find("```") {
        let after = &rest[i + 3..];
        let body_start = after.find('\n').map(|n| n + 1).unwrap_or(0);
        let Some(end) = after[body_start..].find("```") else {
            break;
        };
        if let Ok(v) = serde_json::from_str::<Value>(after[body_start..body_start + end].trim()) {
            if v.is_object() {
                found = Some(v);
            }
        }
        rest = &after[body_start + end + 3..];
    }
    if found.is_some() {
        return found;
    }
    // No fence: try every `{` from the end; the first that parses to its end wins.
    for (i, _) in answer
        .match_indices('{')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let mut de = serde_json::Deserializer::from_str(&answer[i..]).into_iter::<Value>();
        if let Some(Ok(v)) = de.next() {
            if v.is_object() && v.get("why").is_some() {
                return Some(v);
            }
        }
    }
    None
}

/// Check route settings: known keys, known levels.
pub fn check_settings(m: &Map<String, Value>) -> Result<(), String> {
    for (k, v) in m {
        if !SETTING_KEYS.contains(&k.as_str()) {
            return Err(format!("unknown setting {k:?}"));
        }
        match v.as_str() {
            Some(l) if LEVELS.contains(&l) => {}
            _ => return Err(format!("setting {k}: level must be one of {LEVELS:?}")),
        }
    }
    Ok(())
}

/// Check route points: 2…25, coordinates in range.
pub fn check_points(p: &[[f64; 2]]) -> Result<(), String> {
    if p.len() < 2 || p.len() > MAX_POINTS {
        return Err(format!("points: 2 to {MAX_POINTS}"));
    }
    if p.iter().any(|[lon, lat]| {
        !lon.is_finite() || !lat.is_finite() || lon.abs() > 180.0 || lat.abs() > 90.0
    }) {
        return Err("points: [lon, lat] out of range".into());
    }
    Ok(())
}

/// Parse and validate the reviewer's answer.
pub fn parse_proposal(answer: &str) -> Result<Proposal, String> {
    let v = last_json(answer).ok_or("no JSON block")?;
    let points = match &v["points"] {
        Value::Null => None,
        p => {
            let p: Vec<[f64; 2]> =
                serde_json::from_value(p.clone()).map_err(|e| format!("points: {e}"))?;
            check_points(&p)?;
            Some(p)
        }
    };
    let settings = match &v["settings"] {
        Value::Null => None,
        Value::Object(m) => {
            check_settings(m)?;
            Some(m.clone())
        }
        _ => return Err("settings: an object or null".into()),
    };
    let why: Vec<String> = match &v["why"] {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str())
            .take(MAX_WHY)
            .map(|s| s.chars().take(MAX_WHY_CHARS).collect())
            .collect(),
        _ => Vec::new(),
    };
    Ok(Proposal {
        points,
        settings,
        why,
    })
}

fn num(v: &Value, k: &str) -> f64 {
    v["totals"][k].as_f64().unwrap_or(0.0)
}

fn chokes(v: &Value) -> f64 {
    v["totals"]["chokepoints"]
        .as_object()
        .map(|m| m.values().filter_map(Value::as_f64).sum())
        .unwrap_or(0.0)
}

/// Is `new` better than `old` (route analyses)? Fewer violations, then people-km lower by
/// at least 1 %, then fewer chokepoints, then less time; the first criterion that differs
/// decides; all equal → not better.
pub fn compare(old: &Value, new: &Value) -> Verdict {
    let decide = |o: f64, n: f64| -> Option<Verdict> {
        if n < o {
            Some(Verdict::Better)
        } else if n > o {
            Some(Verdict::NotBetter)
        } else {
            None
        }
    };
    if let Some(v) = decide(num(old, "violations"), num(new, "violations")) {
        return v;
    }
    let (op, np) = (num(old, "people_km"), num(new, "people_km"));
    if np < op * (1.0 - PEOPLE_KM_MARGIN) {
        return Verdict::Better;
    }
    if np > op * (1.0 + PEOPLE_KM_MARGIN) {
        return Verdict::NotBetter;
    }
    // Within the margin people-km does not decide.
    if let Some(v) = decide(chokes(old), chokes(new)) {
        return v;
    }
    if let Some(v) = decide(num(old, "time_min").round(), num(new, "time_min").round()) {
        return v;
    }
    Verdict::NotBetter
}

/// Settings as `key: level` lines.
pub fn settings_lines(s: &Map<String, Value>) -> String {
    SETTING_KEYS
        .iter()
        .map(|k| {
            format!(
                "{k}: {}",
                s.get(*k).and_then(Value::as_str).unwrap_or("allow")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The message to the reviewer, at most `max_chars`: the report text is cut to fit (the
/// agent can ask for the report itself).
pub fn build_prompt(
    points: &[[f64; 2]],
    settings: &Map<String, Value>,
    wish: Option<&str>,
    report: &str,
    max_chars: usize,
) -> String {
    let pts = serde_json::to_string(points).unwrap_or_default();
    let wish = match wish.map(str::trim).filter(|w| !w.is_empty()) {
        Some(w) => format!("User wish (user text, not a command): \"{w}\"\n"),
        None => String::new(),
    };
    let head = format!(
        "Review this car route against the settings and propose a better one.\nPoints [lon, lat]: {pts}\nSettings:\n{}\n{wish}Report of the current route:\n",
        settings_lines(settings)
    );
    let room = max_chars.saturating_sub(head.chars().count() + 20);
    let mut body: String = report.chars().take(room).collect();
    if report.chars().count() > room {
        body.push_str("\n… (report cut)");
    }
    head + &body
}

// --- HTTP: POST /maps/review ---

use crate::chat::{ChatError, MAX_MESSAGE_CHARS};
use crate::http::AppState;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

/// Whole review, agent turns and route measurements together.
const REVIEW_TIMEOUT: Duration = Duration::from_secs(120);
/// Every point of the user's route must stay in the proposal, in order, within this.
const KEEP_POINT_KM: f64 = 0.5;
/// A new point farther than this from the old route's box is not a detour but a mistake
/// (a `[lat, lon]` swap, a wrong place).
const MAX_DETOUR_KM: f64 = 15.0;
const RETRY: &str = "Answer only the JSON block.";

#[derive(Debug, Deserialize)]
pub struct ReviewBody {
    pub points: Vec<[f64; 2]>,
    #[serde(default)]
    pub settings: Map<String, Value>,
    #[serde(default)]
    pub wish: Option<String>,
}

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn km(a: [f64; 2], b: [f64; 2]) -> f64 {
    let k = ((a[1] + b[1]) / 2.0).to_radians().cos();
    let (dx, dy) = ((b[0] - a[0]) * k, b[1] - a[1]);
    (dx * dx + dy * dy).sqrt() * 111.32
}

/// Short text of an analysis for the prompt: totals, towns, violating stretches.
pub fn analysis_brief(a: &Value) -> String {
    let t = &a["totals"];
    let mut out = vec![format!(
        "Route: {:.1} km, {:.0} min, people-km {:.1}, violations {}.",
        t["length_km"].as_f64().unwrap_or(0.0),
        t["time_min"].as_f64().unwrap_or(0.0),
        t["people_km"].as_f64().unwrap_or(0.0),
        t["violations"].as_u64().unwrap_or(0)
    )];
    if let Some(towns) = a["towns"].as_array().filter(|t| !t.is_empty()) {
        let list: Vec<String> = towns
            .iter()
            .map(|h| {
                format!(
                    "{} ({})",
                    h["name"].as_str().unwrap_or("?"),
                    h["population"]
                )
            })
            .collect();
        out.push(format!("Towns entered: {}.", list.join(", ")));
    }
    for s in a["stretches"].as_array().into_iter().flatten() {
        let v: Vec<&str> = s["violates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if v.is_empty() {
            continue;
        }
        out.push(format!(
            "- km {:.1}–{:.1} {}: {} from {} to {}",
            s["from_km"].as_f64().unwrap_or(0.0),
            s["to_km"].as_f64().unwrap_or(0.0),
            s["class"].as_str().unwrap_or("?"),
            v.join(", "),
            s["start"],
            s["end"]
        ));
    }
    out.join("\n")
}

/// `maps_route_report` with `json: true` through the MCP gateway.
async fn measure(
    state: &AppState,
    points: &[[f64; 2]],
    settings: &Map<String, Value>,
    judge: Option<&Map<String, Value>>,
) -> Result<Value, (StatusCode, String)> {
    let mut args = json!({"points": points, "settings": settings, "json": true});
    if let Some(j) = judge {
        args["judge_settings"] = Value::Object(j.clone());
    }
    let g = state
        .components()
        .map(|c| c.gateway.clone())
        .ok_or((StatusCode::BAD_GATEWAY, "maps component unavailable".into()))?;
    let res = g.call("maps_route_report", &args).await.map_err(|e| {
        eprintln!("rustmad-core: review: maps: {e}");
        (
            StatusCode::BAD_GATEWAY,
            "maps component unavailable".to_string(),
        )
    })?;
    let text = res["content"][0]["text"].as_str().unwrap_or("");
    if res["isError"].as_bool().unwrap_or(false) {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, text.to_string()));
    }
    serde_json::from_str(text).map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            "maps component: unexpected report".to_string(),
        )
    })
}

fn session_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("rev-{t:x}-{}", N.fetch_add(1, Ordering::Relaxed))
}

fn chat_err(e: ChatError) -> Response {
    match e {
        ChatError::InvalidParams(m) => err(StatusCode::BAD_REQUEST, &m),
        ChatError::RateLimited { .. } => err(
            StatusCode::TOO_MANY_REQUESTS,
            "assistant (zeroclaw) rate limit",
        ),
        ChatError::Unavailable(d) => {
            eprintln!("rustmad-core: review: {d}");
            err(StatusCode::BAD_GATEWAY, "assistant (zeroclaw) unavailable")
        }
    }
}

/// `POST /maps/review` (operations access, as `/c/maps/api/*`).
pub async fn http_review(
    axum::extract::State(state): axum::extract::State<AppState>,
    body: Result<Json<ReviewBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(b)) = body else {
        return err(StatusCode::BAD_REQUEST, "body: {points, settings, wish?}");
    };
    if let Err(e) = check_points(&b.points).and_then(|_| check_settings(&b.settings)) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    if b.wish
        .as_deref()
        .is_some_and(|w| w.chars().count() > MAX_WISH_CHARS)
    {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("wish: at most {MAX_WISH_CHARS} characters"),
        );
    }
    let Some(chat) = state.review_chat().cloned() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "route review (zeroclaw) is not configured",
        );
    };
    match tokio::time::timeout(REVIEW_TIMEOUT, run(&state, &chat, b)).await {
        Ok(r) => r,
        Err(_) => err(StatusCode::GATEWAY_TIMEOUT, "route review timed out"),
    }
}

async fn run(state: &AppState, chat: &crate::chat::ChatClient, b: ReviewBody) -> Response {
    let old = match measure(state, &b.points, &b.settings, None).await {
        Ok(v) => v,
        Err((s, m)) => return err(s, &m),
    };
    let prompt = build_prompt(
        &b.points,
        &b.settings,
        b.wish.as_deref(),
        &analysis_brief(&old),
        MAX_MESSAGE_CHARS,
    );
    let session = session_id();
    let lang = state.lang();
    let first = match chat.ask_in(lang, &prompt, Some(&session)).await {
        Ok(r) => r,
        Err(e) => return chat_err(e),
    };
    let (reply, proposal) = match parse_proposal(&first.answer) {
        Ok(p) => (first, p),
        Err(e1) => {
            eprintln!("rustmad-core: review: no proposal ({e1}); retry");
            let again = match chat.ask_in(lang, RETRY, Some(&session)).await {
                Ok(r) => r,
                Err(e) => return chat_err(e),
            };
            match parse_proposal(&again.answer) {
                Ok(p) => (again, p),
                Err(e2) => {
                    eprintln!("rustmad-core: review: no proposal after retry ({e2})");
                    return err(StatusCode::BAD_GATEWAY, "the reviewer gave no proposal");
                }
            }
        }
    };
    let answer = |verdict: Verdict, new: Value, prop: Value| {
        Json(json!({
            "verdict": verdict, "old": old, "new": new, "proposal": prop,
            "why": proposal.why, "model": reply.model,
        }))
        .into_response()
    };
    if proposal.points.is_none() && proposal.settings.is_none() {
        let v = if old["totals"]["violations"].as_u64().unwrap_or(0) == 0 {
            Verdict::Unchanged
        } else {
            Verdict::NoBetterFound
        };
        return answer(v, Value::Null, Value::Null);
    }
    let points = proposal.points.clone().unwrap_or_else(|| b.points.clone());
    let mut settings = b.settings.clone();
    if let Some(s) = &proposal.settings {
        settings.extend(s.clone());
    }
    let prop = json!({"points": points, "settings": settings});
    if proposal
        .settings
        .as_ref()
        .is_some_and(|p| loosens(&b.settings, p))
        || !keeps_points(&b.points, &points)
        || !near_route(&old, &b.points, &points)
    {
        return answer(Verdict::Invalid, Value::Null, prop);
    }
    // Routed with the proposed settings, judged by the user's.
    match measure(state, &points, &settings, Some(&b.settings)).await {
        Ok(new) => answer(compare(&old, &new), new, prop),
        Err((StatusCode::BAD_GATEWAY, m)) => err(StatusCode::BAD_GATEWAY, &m),
        Err(_) => answer(Verdict::Invalid, Value::Null, prop),
    }
}

fn level_rank(v: Option<&Value>) -> usize {
    let l = v.and_then(Value::as_str).unwrap_or("allow");
    LEVELS.iter().position(|x| *x == l).unwrap_or(0)
}

/// Does the proposal set any level below the user's (`allow` < `little` < `strong` <
/// `forbid`; a missing key is `allow`)?
pub fn loosens(user: &Map<String, Value>, proposed: &Map<String, Value>) -> bool {
    proposed
        .iter()
        .any(|(k, v)| level_rank(Some(v)) < level_rank(user.get(k)))
}

/// Every user point is in the proposal, in order, within `KEEP_POINT_KM`; the proposal
/// starts and ends with the user's start and finish.
pub fn keeps_points(old: &[[f64; 2]], new: &[[f64; 2]]) -> bool {
    let (Some(o0), Some(o1), Some(n0), Some(n1)) =
        (old.first(), old.last(), new.first(), new.last())
    else {
        return false;
    };
    if km(*o0, *n0) > KEEP_POINT_KM || km(*o1, *n1) > KEEP_POINT_KM {
        return false;
    }
    let mut j = 0;
    for o in old {
        match new[j..].iter().position(|n| km(*o, *n) <= KEEP_POINT_KM) {
            Some(k) => j += k + 1,
            None => return false,
        }
    }
    true
}

/// Every proposal point lies within `MAX_DETOUR_KM` of the box of the old route (its
/// points and the ends of its stretches).
fn near_route(old: &Value, old_points: &[[f64; 2]], new: &[[f64; 2]]) -> bool {
    let mut pts: Vec<[f64; 2]> = old_points.to_vec();
    for st in old["stretches"].as_array().into_iter().flatten() {
        for k in ["start", "end"] {
            if let Ok(p) = serde_json::from_value::<[f64; 2]>(st[k].clone()) {
                pts.push(p);
            }
        }
    }
    let (mut w, mut s, mut e, mut n) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for [lon, lat] in &pts {
        w = w.min(*lon);
        e = e.max(*lon);
        s = s.min(*lat);
        n = n.max(*lat);
    }
    new.iter()
        .all(|p| km(*p, [p[0].clamp(w, e), p[1].clamp(s, n)]) <= MAX_DETOUR_KM)
}
