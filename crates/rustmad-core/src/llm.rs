//! The chat LLM provider shared by the translator, the curator and web summaries, with a
//! live switch (`llm.active` in Operations). A call takes `current()` once at its start, so
//! a switch during a call does not mix providers.

use crate::config::ProviderCfg;
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// Every call to the ZeroClaw config API: Operations and the services list must not hang.
const ZEROCLAW_TIMEOUT: Duration = Duration::from_secs(5);

fn net_err(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "timeout".into()
    } else {
        e.without_url().to_string()
    }
}

pub struct Llm {
    inner: RwLock<(String, Arc<ProviderCfg>)>,
}

impl Llm {
    pub fn new(name: &str, p: ProviderCfg) -> Arc<Llm> {
        Arc::new(Llm {
            inner: RwLock::new((name.to_string(), Arc::new(p))),
        })
    }

    /// The provider for one call (a snapshot).
    pub fn current(&self) -> Arc<ProviderCfg> {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .clone()
    }

    /// Name of the active provider.
    pub fn active(&self) -> String {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone()
    }

    pub fn set(&self, name: &str, p: ProviderCfg) {
        *self.inner.write().unwrap_or_else(|e| e.into_inner()) = (name.to_string(), Arc::new(p));
    }
}

/// Move the ZeroClaw agents to `provider` (`PATCH /api/config`, one `replace` per agent
/// that exists there), then read the config back to confirm. Ok — agents switched.
pub async fn switch_zeroclaw(
    http: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    agents: &[String],
    provider: &str,
) -> Result<usize, String> {
    let base = url.trim_end_matches('/');
    let auth = |r: reqwest::RequestBuilder| match token {
        Some(t) => r.bearer_auth(t),
        None => r,
    };
    let read = || async {
        let r = auth(http.get(format!("{base}/api/config")))
            .timeout(ZEROCLAW_TIMEOUT)
            .send()
            .await
            .map_err(net_err)?;
        if !r.status().is_success() {
            return Err(format!("HTTP {}", r.status().as_u16()));
        }
        r.json::<serde_json::Value>().await.map_err(net_err)
    };
    let cfg = read().await?;
    let mut present: Vec<&String> = agents
        .iter()
        .filter(|a| cfg["agents"].get(a.as_str()).is_some())
        .collect();
    present.sort();
    present.dedup();
    if present.is_empty() {
        return Err("no matching agents".into());
    }
    let ops: Vec<serde_json::Value> = present
        .iter()
        .map(|a| {
            serde_json::json!({"op": "replace",
                "path": format!("/agents/{a}/model_provider"), "value": provider})
        })
        .collect();
    let r = auth(http.patch(format!("{base}/api/config")))
        .header("Content-Type", "application/json-patch+json")
        .body(serde_json::Value::from(ops).to_string())
        .timeout(ZEROCLAW_TIMEOUT)
        .send()
        .await
        .map_err(net_err)?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let after = read().await?;
    for a in &present {
        if after["agents"][a.as_str()]["model_provider"].as_str() != Some(provider) {
            return Err(format!("not applied for {a}"));
        }
    }
    Ok(present.len())
}

/// Model providers of the ZeroClaw agents (`GET /api/config`).
pub async fn zeroclaw_providers(
    http: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    agents: &[String],
) -> Result<Vec<(String, String)>, String> {
    let mut r = http
        .get(format!("{}/api/config", url.trim_end_matches('/')))
        .timeout(ZEROCLAW_TIMEOUT);
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    let r = r.send().await.map_err(net_err)?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let v: serde_json::Value = r.json().await.map_err(net_err)?;
    Ok(agents
        .iter()
        .filter_map(|a| {
            v["agents"][a.as_str()]["model_provider"]
                .as_str()
                .map(|p| (a.clone(), p.to_string()))
        })
        .collect())
}

/// Services line `zeroclaw-llm`: are the ZeroClaw agents on the active provider? `None`
/// without `[llm]`, a live provider or ZeroClaw.
pub async fn zeroclaw_status(
    state: &crate::http::AppState,
) -> Option<crate::services::ServiceStatus> {
    let llm = state.llm()?;
    let cfg = crate::config::Config::load(state.config_path()?).ok()?;
    let entries = cfg.llm.as_ref()?;
    let url = cfg.zeroclaw_url.trim();
    if url.is_empty() {
        return None;
    }
    let active = llm.active();
    let want = entries.providers.get(&active)?.zeroclaw_provider.clone()?;
    let (status, detail) = match zeroclaw_providers(
        &state.http,
        url,
        cfg.zeroclaw_token.as_deref(),
        &cfg.zeroclaw_agents,
    )
    .await
    {
        Ok(list) => {
            let off: Vec<String> = list
                .iter()
                .filter(|(_, p)| *p != want)
                .map(|(a, p)| format!("{a} on {p}"))
                .collect();
            if off.is_empty() {
                ("up", format!("agents on {want} ({active})"))
            } else {
                (
                    "down",
                    format!("{}; core on {want} ({active})", off.join(", ")),
                )
            }
        }
        Err(e) => ("down", format!("cannot read ZeroClaw config: {e}")),
    };
    Some(crate::services::ServiceStatus {
        name: "zeroclaw-llm".into(),
        url: url.to_string(),
        status,
        detail: Some(detail),
    })
}
