//! Пример компонента `hello` (контракт v1). Тело — `rustmad_component::example`.
//!
//! Переменные окружения:
//! - `HELLO_TOKEN` (обязательно, ≥ 32 символа) — токен из `components.toml` ядра;
//! - `HELLO_LISTEN` (по умолчанию `127.0.0.1:9000`);
//! - `HELLO_BASE_URL` (по умолчанию `http://<HELLO_LISTEN>`) — как `base_url` в `components.toml`;
//! - `HELLO_MQTT_HOST`, `HELLO_MQTT_PORT` (1883), `HELLO_MQTT_USER` (`rustmad`),
//!   `HELLO_MQTT_PASSWORD` — без `HELLO_MQTT_HOST` компонент работает без MQTT.
//!
//! Запуск: `HELLO_TOKEN=… cargo run -p rustmad-component --features example --example hello`.

use rustmad_component::example::{hello_app, manifest, spawn_ticks};
use rustmad_component::presence::{self, MqttCfg};
use std::sync::Arc;
use std::time::Duration;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

#[tokio::main]
async fn main() -> Result<(), String> {
    let token = env("HELLO_TOKEN").ok_or("HELLO_TOKEN is required")?;
    if token.chars().count() < 32 {
        return Err("HELLO_TOKEN must have at least 32 characters".into());
    }
    let listen = env("HELLO_LISTEN").unwrap_or_else(|| "127.0.0.1:9000".into());
    let base_url = env("HELLO_BASE_URL").unwrap_or_else(|| format!("http://{listen}"));

    let presence = match env("HELLO_MQTT_HOST") {
        Some(host) => {
            let cfg = MqttCfg {
                host,
                port: env("HELLO_MQTT_PORT")
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(1883),
                user: env("HELLO_MQTT_USER").unwrap_or_else(|| "rustmad".into()),
                password: env("HELLO_MQTT_PASSWORD").unwrap_or_default(),
            };
            Some(Arc::new(presence::start(cfg, manifest(&base_url)).await?))
        }
        None => {
            eprintln!("hello: HELLO_MQTT_HOST not set — no MQTT presence");
            None
        }
    };
    let tick = presence
        .clone()
        .map(|p| spawn_ticks(p, Duration::from_secs(5)));

    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|e| format!("bind {listen}: {e}"))?;
    eprintln!("hello: listening on {listen}");
    axum::serve(listener, hello_app(token))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| e.to_string())?;
    // Сначала остановить `tick`: он держит копию `presence`.
    if let Some(t) = tick {
        t.abort();
        let _ = t.await;
    }
    if let Some(p) = presence.and_then(|p| Arc::try_unwrap(p).ok()) {
        p.shutdown().await;
    }
    Ok(())
}
