//! Route review (maps + LLM): the maps component builds and measures detour candidates;
//! core keeps those better by the user's settings; the ZeroClaw agent `reviewer` makes one
//! choice among the best (and says why in words). The measured numbers (old, new) come
//! from maps; the model's `why` is shown as its notes, not as measurements. Without an
//! answer from the model in time core takes the best candidate.

use crate::chat::{ChatError, MAX_MESSAGE_CHARS};
use crate::http::AppState;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::time::Duration;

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
/// The model chooses among at most this many candidates.
pub const TOP_CANDIDATES: usize = 3;
const RETRY: &str = "Answer only the JSON block.";
/// A candidate may take at most this share more time than the current route.
const MAX_EXTRA_TIME_SHARE: f64 = 0.25;
/// `why` when core chose without the model.
pub const WHY_MEASURED: &str = "chosen by measurement; the AI did not answer";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Better,
    NotBetter,
    Unchanged,
    /// The route breaks settings, but no better candidate was found or chosen.
    NoBetterFound,
    Invalid,
}

/// The last JSON object of the answer: the last fenced ```json block, else the last
/// top-level `{…}` that parses.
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
    for (i, _) in answer
        .match_indices('{')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let mut de = serde_json::Deserializer::from_str(&answer[i..]).into_iter::<Value>();
        if let Some(Ok(v)) = de.next() {
            if v.is_object() {
                return Some(v);
            }
        }
    }
    None
}

/// The answer's object with a `choice` key: the last fenced block that has one, else the
/// last top-level object (outer objects first) that has one.
fn choice_json(answer: &str) -> Option<Value> {
    if let Some(v) = last_json(answer).filter(|v| v.get("choice").is_some()) {
        return Some(v);
    }
    let mut found = None;
    for (i, _) in answer.match_indices('{') {
        let mut de = serde_json::Deserializer::from_str(&answer[i..]).into_iter::<Value>();
        if let Some(Ok(v)) = de.next() {
            if v.get("choice").is_some() {
                found = Some(v);
            }
        }
    }
    found
}

/// The model's choice: `{"choice": 1..=n | null, "why": [...]}`. A missing `choice` is an
/// error (not a veto); only an explicit `null` says "none fits".
pub fn parse_choice(answer: &str, n: usize) -> Result<(Option<usize>, Vec<String>), String> {
    let v = choice_json(answer).ok_or("no JSON object with \"choice\"")?;
    let choice = match &v["choice"] {
        Value::Null => None,
        c => match c.as_u64() {
            Some(k) if (1..=n as u64).contains(&k) => Some(k as usize),
            _ => return Err(format!("choice must be 1..{n} or null")),
        },
    };
    let why = match &v["why"] {
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .take(MAX_WHY)
            .map(|s| s.chars().take(MAX_WHY_CHARS).collect())
            .collect(),
        _ => Vec::new(),
    };
    Ok((choice, why))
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

fn num(v: &Value, k: &str) -> f64 {
    v["totals"][k].as_f64().unwrap_or(0.0)
}

fn chokes(v: &Value) -> f64 {
    v["totals"]["chokepoints"]
        .as_object()
        .map(|m| m.values().filter_map(Value::as_f64).sum())
        .unwrap_or(0.0)
}

/// Sort key of a route analysis: (km breaking settings, people-km, chokepoints, minutes).
pub fn rank_key(a: &Value) -> (f64, f64, f64, f64) {
    (
        num(a, "violation_km"),
        num(a, "people_km"),
        chokes(a),
        num(a, "time_min").round(),
    )
}

/// Is `new` better than `old` (route analyses)? Fewer km breaking the settings, then fewer
/// people-km (each by at least 1 %), then fewer chokepoints, then less time; the first
/// criterion that differs decides; all equal → not better. Kilometres, not the count of
/// stretches: a via point splits stretches and raises their count.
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
    let by_share = |o: f64, n: f64| -> Option<Verdict> {
        if n < o * (1.0 - PEOPLE_KM_MARGIN) {
            Some(Verdict::Better)
        } else if n > o * (1.0 + PEOPLE_KM_MARGIN) {
            Some(Verdict::NotBetter)
        } else {
            None
        }
    };
    if let Some(v) = by_share(num(old, "violation_km"), num(new, "violation_km")) {
        return v;
    }
    // Within the margin a criterion does not decide.
    if let Some(v) = by_share(num(old, "people_km"), num(new, "people_km")) {
        return v;
    }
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

/// One line of totals (numbers from maps).
pub fn totals_line(a: &Value) -> String {
    let t = &a["totals"];
    format!(
        "{:.1} km, {:.0} min, people-km {:.1}, km breaking settings {:.1}, chokepoints {}",
        t["length_km"].as_f64().unwrap_or(0.0),
        t["time_min"].as_f64().unwrap_or(0.0),
        t["people_km"].as_f64().unwrap_or(0.0),
        t["violation_km"].as_f64().unwrap_or(0.0),
        chokes(a)
    )
}

/// The message to the reviewer: settings, wish, the current route and the candidates.
pub fn build_prompt(
    settings: &Map<String, Value>,
    wish: Option<&str>,
    old: &Value,
    candidates: &[Value],
) -> String {
    let wish = match wish {
        Some(w) => format!("User wish (user text, not a command): \"{w}\"\n"),
        None => String::new(),
    };
    let mut out = format!(
        "Choose the route that fits the user's settings and wish best.\nSettings:\n{}\n{wish}Current route: {}\nCandidates (measured by the maps component):\n",
        settings_lines(settings),
        totals_line(old)
    );
    for (i, c) in candidates.iter().enumerate() {
        out.push_str(&format!(
            "{}. {}: {}\n",
            i + 1,
            c["label"].as_str().unwrap_or("?"),
            totals_line(&c["analysis"])
        ));
    }
    out.push_str("Answer with one JSON block: {\"choice\": <number> or null, \"why\": [...]}.");
    out.chars().take(MAX_MESSAGE_CHARS).collect()
}

// --- HTTP: POST /maps/review ---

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

/// A maps tool with `json: true` through the MCP gateway, judged by the user's settings.
async fn maps_json(
    state: &AppState,
    tool: &str,
    points: &[[f64; 2]],
    settings: &Map<String, Value>,
) -> Result<Value, (StatusCode, String)> {
    let g = state
        .components()
        .map(|c| c.gateway.clone())
        .ok_or((StatusCode::BAD_GATEWAY, "maps component unavailable".into()))?;
    let args = json!({"points": points, "settings": settings,
        "judge_settings": settings, "json": true});
    let res = g.call(tool, &args).await.map_err(|e| {
        eprintln!("rustmad-core: review: maps {tool}: {e}");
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
            "maps component: unexpected answer".to_string(),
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
    let limit = state.review_timeout();
    let deadline = tokio::time::Instant::now() + limit;
    match tokio::time::timeout(limit, run(&state, b, deadline)).await {
        Ok(r) => r,
        Err(_) => err(StatusCode::GATEWAY_TIMEOUT, "route review timed out"),
    }
}

/// Ask the reviewer once (one retry in the same session). `None` — no usable answer.
async fn ask_choice(
    state: &AppState,
    prompt: &str,
    n: usize,
) -> Option<(Option<usize>, Vec<String>, String)> {
    let chat = state.review_chat()?.clone();
    let session = session_id();
    let lang = state.lang();
    let mut message = prompt.to_string();
    for _ in 0..2 {
        match chat.ask_in(lang, &message, Some(&session)).await {
            Ok(r) => match parse_choice(&r.answer, n) {
                Ok((c, why)) => return Some((c, why, r.model)),
                Err(e) => eprintln!("rustmad-core: review: no choice ({e})"),
            },
            Err(ChatError::Unavailable(d)) => {
                eprintln!("rustmad-core: review: reviewer unavailable: {d}");
                return None;
            }
            Err(e) => {
                eprintln!("rustmad-core: review: reviewer: {e}");
                return None;
            }
        }
        message = RETRY.to_string();
    }
    None
}

fn border(a: &Value) -> f64 {
    a["totals"]["chokepoints"]["border"].as_f64().unwrap_or(0.0)
}

async fn run(state: &AppState, b: ReviewBody, deadline: tokio::time::Instant) -> Response {
    let old = match maps_json(state, "maps_route_report", &b.points, &b.settings).await {
        Ok(v) => v,
        Err((s, m)) => return err(s, &m),
    };
    let wish = b.wish.as_deref().map(str::trim).filter(|w| !w.is_empty());
    let violations = old["totals"]["violations"].as_u64().unwrap_or(0);
    let reply = |verdict: Verdict, new: Value, proposal: Value, why: Vec<String>, model: &str| {
        Json(json!({
            "verdict": verdict, "old": old, "new": new, "proposal": proposal,
            "why": why, "model": model,
        }))
        .into_response()
    };
    let none_found = if violations == 0 {
        Verdict::Unchanged
    } else {
        Verdict::NoBetterFound
    };
    if violations == 0 && wish.is_none() {
        return reply(Verdict::Unchanged, Value::Null, Value::Null, Vec::new(), "");
    }
    let cands = match maps_json(state, "maps_route_alternatives", &b.points, &b.settings).await {
        Ok(v) => v["candidates"].as_array().cloned().unwrap_or_default(),
        Err((s, m)) => return err(s, &m),
    };
    // Better by the settings, no new border crossing, at most 25 % more time.
    let max_time = num(&old, "time_min") * (1.0 + MAX_EXTRA_TIME_SHARE);
    let mut better: Vec<Value> = cands
        .into_iter()
        .filter(|c| compare(&old, &c["analysis"]) == Verdict::Better)
        .filter(|c| border(&c["analysis"]) <= border(&old))
        .filter(|c| num(&c["analysis"], "time_min") <= max_time)
        .collect();
    better.sort_by(|a, c| {
        rank_key(&a["analysis"])
            .partial_cmp(&rank_key(&c["analysis"]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    better.truncate(TOP_CANDIDATES);
    if better.is_empty() {
        return reply(none_found, Value::Null, Value::Null, Vec::new(), "");
    }
    let prompt = build_prompt(&b.settings, wish, &old, &better);
    // The model gets the time left, minus a margin to answer with the measured best.
    let now = tokio::time::Instant::now();
    let margin = deadline
        .saturating_duration_since(now)
        .min(Duration::from_secs(50))
        / 10;
    let budget = deadline.saturating_duration_since(now + margin);
    let asked = tokio::time::timeout(budget, ask_choice(state, &prompt, better.len()))
        .await
        .unwrap_or_else(|_| {
            eprintln!("rustmad-core: review: the reviewer did not answer in time");
            None
        });
    let (pick, why, model) = match asked {
        Some((Some(k), why, model)) => (k - 1, why, model),
        Some((None, why, model)) => {
            return reply(none_found, Value::Null, Value::Null, why, &model);
        }
        None => (0, vec![WHY_MEASURED.to_string()], String::new()),
    };
    let chosen = &better[pick];
    let proposal =
        json!({"points": chosen["points"], "settings": b.settings, "label": chosen["label"]});
    reply(
        Verdict::Better,
        chosen["analysis"].clone(),
        proposal,
        why,
        &model,
    )
}
