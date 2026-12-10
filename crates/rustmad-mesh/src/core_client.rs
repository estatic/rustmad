//! The core's mesh door: `POST /mesh/ask`, `GET /mesh/search` with the mesh token.

use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

/// The core waits up to 60 s for the LLM; the client waits a little longer.
const ASK_TIMEOUT: Duration = Duration::from_secs(75);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// The core answered 503: the LLM is off or slow.
    LlmDown,
    /// The core is unreachable or refused the request.
    Down(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CoreHit {
    pub title: String,
    pub snippet: String,
}

pub struct CoreClient {
    url: String,
    token: String,
    http: reqwest::Client,
}

fn down(e: impl std::fmt::Display) -> CoreError {
    CoreError::Down(e.to_string())
}

impl CoreClient {
    pub fn new(url: &str, token: &str) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            http: reqwest::Client::new(),
        }
    }

    /// A client that also trusts the PEM certificate `ca` (the proxy's self-signed one).
    pub fn with_ca(url: &str, token: &str, ca: &[u8]) -> Result<Self, String> {
        let certs = reqwest::Certificate::from_pem_bundle(ca).map_err(|e| e.to_string())?;
        if certs.is_empty() {
            return Err("no certificate in the CA file".into());
        }
        let builder = certs
            .into_iter()
            .fold(reqwest::Client::builder(), |b, c| b.add_root_certificate(c));
        Ok(Self {
            http: builder.build().map_err(|e| e.to_string())?,
            ..Self::new(url, token)
        })
    }

    pub async fn ask(
        &self,
        question: &str,
        scope: &str,
        session: &str,
    ) -> Result<String, CoreError> {
        let r = self
            .http
            .post(format!("{}/mesh/ask", self.url))
            .bearer_auth(&self.token)
            .timeout(ASK_TIMEOUT)
            .json(&json!({"question": question, "scope": scope, "session": session}))
            .send()
            .await
            .map_err(down)?;
        match r.status().as_u16() {
            200 => {}
            503 => return Err(CoreError::LlmDown),
            s => return Err(down(format!("/mesh/ask: HTTP {s}"))),
        }
        #[derive(Deserialize)]
        struct Reply {
            answer: String,
        }
        Ok(r.json::<Reply>().await.map_err(down)?.answer)
    }

    pub async fn search(
        &self,
        q: &str,
        scope: &str,
        top_k: u32,
    ) -> Result<Vec<CoreHit>, CoreError> {
        let r = self
            .http
            .get(format!("{}/mesh/search", self.url))
            .bearer_auth(&self.token)
            .timeout(SEARCH_TIMEOUT)
            .query(&[("q", q), ("scope", scope), ("top_k", &top_k.to_string())])
            .send()
            .await
            .map_err(down)?;
        if !r.status().is_success() {
            return Err(down(format!("/mesh/search: HTTP {}", r.status())));
        }
        #[derive(Deserialize)]
        struct Reply {
            hits: Vec<CoreHit>,
        }
        Ok(r.json::<Reply>().await.map_err(down)?.hits)
    }
}
