//! Чат: тонкий прокси к шлюзу ZeroClaw `GET /ws/chat?agent=<alias>&session_id=<id>`
//! (WebSocket, протокол `zeroclaw.v1`). Одно соединение на вопрос.
//! Беседу хранит ZeroClaw по `session_id`; webhook её не хранит.
//! Контракт — `research/13-zeroclaw-chat.md`. Токен шлюза не уходит в браузер.

use futures_util::{SinkExt, StreamExt};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

/// Предел длины сообщения (символы).
pub const MAX_MESSAGE_CHARS: usize = 4000;
/// Ответ LLM бывает долгим; дольше ждать нет смысла.
const TIMEOUT: Duration = Duration::from_secs(180);
/// Подпротокол чата ZeroClaw.
const WS_PROTOCOL: &str = "zeroclaw.v1";

/// Ответ ассистента.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChatReply {
    pub answer: String,
    pub model: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("{0}")]
    InvalidParams(String),
    /// Шлюз ответил 429; `retry_after` — секунды, если шлюз их дал.
    #[error("assistant (zeroclaw) rate limit")]
    RateLimited { retry_after: Option<u64> },
    /// Сеть, отказ шлюза, кадр `error`, обрыв. Детали — только в лог.
    #[error("assistant (zeroclaw) unavailable")]
    Unavailable(String),
}

/// Клиент шлюза ZeroClaw.
pub struct ChatClient {
    url: String,
    token: Option<String>,
    agent: String,
}

impl ChatClient {
    /// `base_url` — корень шлюза (`http://host:42617`). Пустой токен — без заголовка.
    pub fn new(base_url: &str, token: Option<String>, agent: &str) -> Self {
        Self {
            url: base_url.trim_end_matches('/').to_string(),
            token: token.filter(|t| !t.is_empty()),
            agent: agent.to_string(),
        }
    }

    /// Проверяет ввод и передаёт сообщение агенту. Без сессии — новая беседа.
    pub async fn ask(&self, message: &str, session: Option<&str>) -> Result<ChatReply, ChatError> {
        self.send_checked(message, message, session).await
    }

    /// As `ask`, with a first line that tells the assistant the reply language.
    /// The length limit applies to the user's message, not to the added line.
    pub async fn ask_in(
        &self,
        lang: crate::i18n::Lang,
        message: &str,
        session: Option<&str>,
    ) -> Result<ChatReply, ChatError> {
        let text = format!("[reply language: {}]\n{message}", lang.english_name());
        self.send_checked(message, &text, session).await
    }

    async fn send_checked(
        &self,
        checked: &str,
        message: &str,
        session: Option<&str>,
    ) -> Result<ChatReply, ChatError> {
        validate(checked, session)?;
        let session = session
            .map(str::to_string)
            .unwrap_or_else(|| format!("rustmad-{}", uuid::Uuid::new_v4().simple()));
        tokio::time::timeout(TIMEOUT, self.turn(message, &session))
            .await
            .map_err(|_| ChatError::Unavailable(format!("no reply in {TIMEOUT:?}")))?
    }

    async fn turn(&self, message: &str, session: &str) -> Result<ChatReply, ChatError> {
        let base = ws_base(&self.url)?;
        let url = format!(
            "{base}/ws/chat?agent={}&session_id={}",
            utf8_percent_encode(&self.agent, NON_ALPHANUMERIC),
            utf8_percent_encode(session, NON_ALPHANUMERIC),
        );
        let mut req = url
            .into_client_request()
            .map_err(|e| ChatError::Unavailable(format!("bad url: {e}")))?;
        let h = req.headers_mut();
        h.insert(
            "sec-websocket-protocol",
            HeaderValue::from_static(WS_PROTOCOL),
        );
        if let Some(t) = &self.token {
            let v = HeaderValue::from_str(&format!("Bearer {t}"))
                .map_err(|_| ChatError::Unavailable("token is not a valid header".into()))?;
            h.insert("authorization", v);
        }
        let (mut ws, _) = tokio_tungstenite::connect_async(req)
            .await
            .map_err(handshake_error)?;

        let send = |v: Value| Message::Text(v.to_string().into());
        ws.send(send(json!({"type": "connect", "session_id": session})))
            .await
            .map_err(|e| ChatError::Unavailable(e.to_string()))?;
        ws.send(send(json!({"type": "message", "content": message})))
            .await
            .map_err(|e| ChatError::Unavailable(e.to_string()))?;

        let result = loop {
            let frame = match ws.next().await {
                Some(Ok(Message::Text(t))) => t,
                Some(Ok(Message::Close(_))) | None => {
                    break Err(ChatError::Unavailable("closed before done".into()))
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => break Err(ChatError::Unavailable(e.to_string())),
            };
            let v: Value = serde_json::from_str(&frame).unwrap_or(Value::Null);
            match v["type"].as_str() {
                Some("done") => {
                    break Ok(ChatReply {
                        answer: v["full_response"].as_str().unwrap_or_default().to_string(),
                        model: v["model"].as_str().unwrap_or_default().to_string(),
                    })
                }
                Some("error") => {
                    break Err(ChatError::Unavailable(format!(
                        "gateway error: {}",
                        v["message"].as_str().unwrap_or_default()
                    )))
                }
                // Подтверждать инструменты из rustmad некому: инструменты агента —
                // в auto_approve. Запрос подтверждения — ошибка конфигурации.
                Some("approval_request") => {
                    break Err(ChatError::Unavailable(
                        "gateway asked for tool approval".into(),
                    ))
                }
                _ => continue,
            }
        };
        let _ = ws.close(None).await;
        result
    }
}

/// `http://` → `ws://`. TLS (`https`/`wss`) клиент не поддерживает: шлюз — в LAN.
fn ws_base(url: &str) -> Result<String, ChatError> {
    if let Some(rest) = url.strip_prefix("http://") {
        Ok(format!("ws://{rest}"))
    } else if url.starts_with("ws://") {
        Ok(url.to_string())
    } else {
        Err(ChatError::Unavailable(format!(
            "zeroclaw_url must be http:// or ws://, got {url}"
        )))
    }
}

/// Отказ шлюза до upgrade: 429 → `RateLimited`, остальное → `Unavailable`.
fn handshake_error(e: WsError) -> ChatError {
    match e {
        WsError::Http(resp) if resp.status().as_u16() == 429 => {
            let retry_after = resp
                .body()
                .as_deref()
                .and_then(|b| serde_json::from_slice::<Value>(b).ok())
                .and_then(|v| v["retry_after"].as_u64());
            ChatError::RateLimited { retry_after }
        }
        WsError::Http(resp) => ChatError::Unavailable(format!("status {}", resp.status())),
        other => ChatError::Unavailable(other.to_string()),
    }
}

/// Сообщение: не пустое, ≤ 4000 символов. Сессия: 1–128 символов `[A-Za-z0-9._-]`.
pub fn validate(message: &str, session: Option<&str>) -> Result<(), ChatError> {
    if message.trim().is_empty() {
        return Err(ChatError::InvalidParams("message is empty".into()));
    }
    if message.chars().count() > MAX_MESSAGE_CHARS {
        return Err(ChatError::InvalidParams(format!(
            "message is longer than {MAX_MESSAGE_CHARS} characters"
        )));
    }
    if let Some(s) = session {
        let ok = (1..=128).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !ok {
            return Err(ChatError::InvalidParams(
                "session must be 1-128 characters [A-Za-z0-9._-]".into(),
            ));
        }
    }
    Ok(())
}
