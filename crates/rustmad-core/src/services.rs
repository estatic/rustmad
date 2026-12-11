//! Статус компонентов: пинг каждого по HTTP.

use crate::config::Config;
use serde::Serialize;
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Цель-каталог (дисковый индекс): проверка — есть ли каталог.
const FILE_SCHEME: &str = "file://";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTarget {
    pub name: String,
    /// Пусто — компонент не настроен.
    pub url: String,
    pub probe_path: String,
    /// Model folder of a local llama.cpp server: while it has no model, the target is
    /// "waiting for a model" instead of "unreachable".
    pub models_dir: Option<std::path::PathBuf>,
}

impl ServiceTarget {
    pub fn new(name: &str, url: &str, probe_path: &str) -> Self {
        Self {
            name: name.to_string(),
            url: url.to_string(),
            probe_path: probe_path.to_string(),
            models_dir: None,
        }
    }

    pub fn with_models_dir(mut self, dir: &std::path::Path) -> Self {
        self.models_dir = Some(dir.to_path_buf());
        self
    }

    /// URL проверки; пусто, если компонент не настроен.
    pub fn probe_url(&self) -> String {
        if self.url.trim().is_empty() {
            return String::new();
        }
        format!("{}{}", self.url.trim_end_matches('/'), self.probe_path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServiceStatus {
    pub name: String,
    pub url: String,
    /// `up` | `down` | `not_configured`
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Models of a local llama.cpp server (`chat/*.gguf`, `embed/*.gguf`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelState {
    /// A folder has no model (or is missing): the server waits.
    Waiting,
    /// Both folders have a model: paths relative to the models folder, sorted.
    Present(Vec<String>),
}

/// Model state of the models folder: both `chat/` and `embed/` need a `.gguf` file.
pub fn model_state(dir: &std::path::Path) -> ModelState {
    let mut all = Vec::new();
    for sub in ["chat", "embed"] {
        let mut found: Vec<String> = std::fs::read_dir(dir.join(sub))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".gguf"))
            .map(|n| format!("{sub}/{n}"))
            .collect();
        if found.is_empty() {
            return ModelState::Waiting;
        }
        found.sort();
        all.extend(found);
    }
    ModelState::Present(all)
}

/// Компоненты rustmad из конфига.
pub fn targets_from_config(cfg: &Config) -> Vec<ServiceTarget> {
    let models_probe = |url: &str| {
        if url.ends_with("/v1") {
            "/models"
        } else {
            "/v1/models"
        }
    };
    let provider = cfg.provider.base_url.trim_end_matches('/');
    let provider_probe = models_probe(provider);
    let index = match cfg.index.backend {
        crate::config::Backend::Qdrant => ServiceTarget::new("qdrant", &cfg.qdrant_url, "/healthz"),
        crate::config::Backend::Disk => ServiceTarget::new(
            "index",
            &format!("{FILE_SCHEME}{}", cfg.index.dir.display()),
            "",
        ),
    };
    let models = |t: ServiceTarget| match &cfg.provider.models_dir {
        Some(d) => t.with_models_dir(d),
        None => t,
    };
    let mut out = vec![
        index,
        ServiceTarget::new("kiwix", &cfg.kiwix_url, "/"),
        ServiceTarget::new("wiki", &cfg.wiki_url, "/"),
        models(ServiceTarget::new("provider", provider, provider_probe)),
    ];
    // A separate chat server (curation, translation, summaries).
    if cfg.llm.is_some()
        || cfg
            .provider
            .chat_base_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
    {
        let chat = cfg.chat_provider();
        let url = chat.base_url.trim_end_matches('/');
        out.push(models(ServiceTarget::new("llm", url, models_probe(url))));
    }
    out
}

/// Проверяет все компоненты параллельно; порядок ответа = порядок `targets`.
pub async fn check_all(http: &reqwest::Client, targets: &[ServiceTarget]) -> Vec<ServiceStatus> {
    let mut set = tokio::task::JoinSet::new();
    for (i, t) in targets.iter().cloned().enumerate() {
        let http = http.clone();
        set.spawn(async move { (i, check(&http, &t).await) });
    }
    let mut out: Vec<Option<ServiceStatus>> = vec![None; targets.len()];
    while let Some(Ok((i, status))) = set.join_next().await {
        out[i] = Some(status);
    }
    out.into_iter().flatten().collect()
}

async fn check(http: &reqwest::Client, t: &ServiceTarget) -> ServiceStatus {
    let url = t.probe_url();
    if let Some(dir) = &t.models_dir {
        if model_state(dir) == ModelState::Waiting {
            return ServiceStatus {
                name: t.name.clone(),
                url: t.url.clone(),
                status: "down",
                detail: Some("@@srv.t037@@".to_string()),
            };
        }
    }
    let (status, detail) = if url.is_empty() {
        ("not_configured", None)
    } else if let Some(dir) = t.url.strip_prefix(FILE_SCHEME) {
        if std::path::Path::new(dir).is_dir() {
            ("up", Some("@@srv.t034@@".to_string()))
        } else {
            ("down", Some("no index directory".to_string()))
        }
    } else {
        match http.get(&url).timeout(PROBE_TIMEOUT).send().await {
            Ok(r) if r.status().as_u16() < 500 => ("up", None),
            Ok(r) => ("down", Some(format!("HTTP {}", r.status().as_u16()))),
            Err(_) => ("down", Some("unreachable".to_string())),
        }
    };
    ServiceStatus {
        name: t.name.clone(),
        url: t.url.clone(),
        status,
        detail,
    }
}
