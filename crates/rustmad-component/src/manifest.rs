//! Манифест компонента (контракт v1, спека §7) и темы MQTT (спека §6).

use serde::{Deserialize, Serialize};

/// Версия контракта, которую понимает этот крейт.
pub const CONTRACT: u32 = 1;
/// Предел размера манифеста в байтах (64 КБ).
pub const MAX_MANIFEST_BYTES: usize = 65_536;
/// Предел длины подписи пункта меню в символах.
pub const MAX_LABEL_CHARS: usize = 40;

/// Манифест компонента. Неизвестные поля JSON игнорируются.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub contract: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub base_url: String,
    pub health: String,
    #[serde(default)]
    pub menu: Vec<MenuItem>,
    #[serde(default)]
    pub ui: Option<UiPaths>,
    #[serde(default)]
    pub mcp: Option<McpPath>,
    #[serde(default)]
    pub events: Vec<EventSpec>,
    #[serde(default)]
    pub public: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MenuItem {
    pub label: String,
    pub path: String,
    #[serde(default)]
    pub key: Option<char>,
    #[serde(default)]
    pub order: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiPaths {
    pub pages: String,
    #[serde(rename = "static")]
    pub r#static: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpPath {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// Причина отказа в манифесте. Текст — для журнала ядра.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ManifestError {
    #[error("manifest too big: {0} bytes (max {MAX_MANIFEST_BYTES})")]
    TooBig(usize),
    #[error("manifest is not valid JSON: {0}")]
    Json(String),
    #[error("unsupported contract {0} (supported: {CONTRACT})")]
    Contract(u32),
    #[error("bad component id {0:?}: need [a-z][a-z0-9-]{{0,31}}")]
    Id(String),
    #[error("bad base_url {0:?}: need http:// or https://")]
    BaseUrl(String),
    #[error("bad path in {field}: {value:?} must start with '/'")]
    Path { field: String, value: String },
    #[error("bad menu label {0:?}: need 1..={MAX_LABEL_CHARS} characters")]
    Label(String),
}

/// Разобрать и проверить манифест.
pub fn parse(raw: &[u8]) -> Result<Manifest, ManifestError> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooBig(raw.len()));
    }
    let m: Manifest =
        serde_json::from_slice(raw).map_err(|e| ManifestError::Json(e.to_string()))?;
    validate(&m)?;
    Ok(m)
}

fn validate(m: &Manifest) -> Result<(), ManifestError> {
    if m.contract != CONTRACT {
        return Err(ManifestError::Contract(m.contract));
    }
    if !is_component_id(&m.id) {
        return Err(ManifestError::Id(m.id.clone()));
    }
    if !(m.base_url.starts_with("http://") || m.base_url.starts_with("https://")) {
        return Err(ManifestError::BaseUrl(m.base_url.clone()));
    }
    check_path("health", &m.health)?;
    for (i, item) in m.menu.iter().enumerate() {
        let n = item.label.chars().count();
        if n == 0 || n > MAX_LABEL_CHARS {
            return Err(ManifestError::Label(item.label.clone()));
        }
        check_path(&format!("menu[{i}].path"), &item.path)?;
    }
    if let Some(ui) = &m.ui {
        check_path("ui.pages", &ui.pages)?;
        check_path("ui.static", &ui.r#static)?;
    }
    if let Some(mcp) = &m.mcp {
        check_path("mcp.path", &mcp.path)?;
    }
    if let Some(p) = &m.public {
        check_path("public", p)?;
    }
    Ok(())
}

fn check_path(field: &str, value: &str) -> Result<(), ManifestError> {
    if value.starts_with('/') {
        Ok(())
    } else {
        Err(ManifestError::Path {
            field: field.to_string(),
            value: value.to_string(),
        })
    }
}

/// `id` компонента: `[a-z][a-z0-9-]{0,31}`.
pub fn is_component_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Тема MQTT, которую понимает ядро.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Topic {
    Manifest(String),
    Status(String),
    Event { id: String, name: String },
}

pub fn topic_manifest(id: &str) -> String {
    format!("rustmad/components/{id}/manifest")
}

pub fn topic_status(id: &str) -> String {
    format!("rustmad/components/{id}/status")
}

pub fn topic_event(id: &str, name: &str) -> String {
    format!("rustmad/{id}/events/{name}")
}

/// Разобрать тему. Чужие темы и неверный `id` → `None`.
pub fn parse_topic(t: &str) -> Option<Topic> {
    let parts: Vec<&str> = t.split('/').collect();
    match parts.as_slice() {
        ["rustmad", "components", id, kind] if is_component_id(id) => match *kind {
            "manifest" => Some(Topic::Manifest((*id).to_string())),
            "status" => Some(Topic::Status((*id).to_string())),
            _ => None,
        },
        ["rustmad", id, "events", name] if is_component_id(id) && !name.is_empty() => {
            Some(Topic::Event {
                id: (*id).to_string(),
                name: (*name).to_string(),
            })
        }
        _ => None,
    }
}
