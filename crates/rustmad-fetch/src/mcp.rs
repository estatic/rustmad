//! MCP of the fetch component (read only). The core names the tool `fetch_queue`.

use crate::task::State;
use crate::AppState;
use rustmad_component::mcp::Server;
use serde_json::json;
use std::sync::Arc;

const INSTRUCTIONS: &str =
    "The download queue of rustmad: every download of the project runs here, \
one at a time. `fetch_queue` shows the tasks: state, label, percent.";

pub fn router(state: Arc<AppState>) -> axum::Router {
    Server::new("Downloads", INSTRUCTIONS)
        .tool(
            "queue",
            "The download queue: one line per task — state, label, percent done.",
            json!({"type": "object", "properties": {}}),
            true,
            move |_| {
                let s = state.clone();
                Box::pin(async move { Ok(lines(&s)) })
            },
        )
        .router()
}

fn lines(s: &AppState) -> String {
    let tasks = s.svc.snapshot();
    if tasks.is_empty() {
        return "The queue is empty.".into();
    }
    tasks
        .iter()
        .rev()
        .take(50)
        .rev()
        .map(|t| {
            let pct = t
                .total
                .filter(|&n| n > 0)
                .map(|n| format!(", {}%", t.done * 100 / n))
                .unwrap_or_default();
            let why = match (&t.state, &t.reason) {
                (State::Failed, Some(r)) => format!(" ({r})"),
                _ => String::new(),
            };
            format!("{} {} — {}{pct}{why}", t.state.name(), t.label, t.requester)
        })
        .collect::<Vec<_>>()
        .join("\n")
}
