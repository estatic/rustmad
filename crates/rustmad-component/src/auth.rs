//! Токен компонента: ядро ходит к компоненту с `Authorization: Bearer <токен>`.
//! Без верного токена — 401 на всех путях, кроме `health`.

use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::Router;
use std::sync::Arc;

struct Guard {
    token: String,
    health: String,
}

/// Закрывает `router` токеном. `health` — путь из манифеста (публичен).
pub fn require_token(router: Router, token: String, health: &str) -> Router {
    let g = Arc::new(Guard {
        token,
        health: health.to_string(),
    });
    router.layer(middleware::from_fn_with_state(g, check))
}

async fn check(State(g): State<Arc<Guard>>, req: Request, next: Next) -> Response {
    if req.uri().path() == g.health {
        return next.run(req).await;
    }
    let got = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !constant_time_eq(got.as_bytes(), g.token.as_bytes()) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    next.run(req).await
}

/// Сравнение за постоянное время (для строк одной длины; длина не секрет).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
