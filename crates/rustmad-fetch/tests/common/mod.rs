//! Test HTTP server: files with Range support, a slow route, a request log.
#![allow(dead_code)]

use axum::body::Body;
use axum::extract::Request;
use axum::middleware::Next;
use axum::routing::get;
use axum::Router;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Server {
    pub base: String,
    /// `Range` header of every request (empty when none).
    pub ranges: Arc<Mutex<Vec<String>>>,
}

pub fn bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

pub async fn serve(dir: &Path) -> Server {
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let r2 = ranges.clone();
    let app = Router::new()
        .route(
            "/hang",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(60)).await;
                "late"
            }),
        )
        .route(
            "/slow",
            get(|| async {
                let s = futures_util::stream::unfold(0u32, |i| async move {
                    if i >= 600 {
                        return None;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Some((Ok::<_, std::io::Error>(vec![b'x'; 1000]), i + 1))
                });
                axum::response::Response::builder()
                    .header("content-length", "600000")
                    .body(Body::from_stream(s))
                    .unwrap()
            }),
        )
        .fallback_service(tower_http::services::ServeDir::new(dir))
        .layer(axum::middleware::from_fn(
            move |req: Request, next: Next| {
                let r = r2.clone();
                async move {
                    let h = req
                        .headers()
                        .get("range")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    r.lock().unwrap().push(h);
                    next.run(req).await
                }
            },
        ));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Server {
        base: format!("http://{a}"),
        ranges,
    }
}
