//! Errors of the maps component and their HTTP answers.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

#[derive(Debug, thiserror::Error)]
pub enum MapsError {
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("io: {0}")]
    Io(String),
    #[error("http: {0}")]
    Http(String),
    #[error("a job is running")]
    Busy,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("extract: {0}")]
    Extract(String),
    #[error("not enough disk space: need {need} bytes, free {free} bytes")]
    NoSpace { need: u64, free: u64 },
}

impl From<std::io::Error> for MapsError {
    fn from(e: std::io::Error) -> Self {
        MapsError::Io(e.to_string())
    }
}

impl IntoResponse for MapsError {
    fn into_response(self) -> Response {
        let code = match self {
            MapsError::Invalid(_) => StatusCode::BAD_REQUEST,
            MapsError::Busy | MapsError::Conflict(_) => StatusCode::CONFLICT,
            MapsError::NoSpace { .. } => StatusCode::INSUFFICIENT_STORAGE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let mut body = serde_json::json!({ "error": self.to_string() });
        if let MapsError::NoSpace { need, free } = self {
            body["need"] = need.into();
            body["free"] = free.into();
        }
        (code, Json(body)).into_response()
    }
}
