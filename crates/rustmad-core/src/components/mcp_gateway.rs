//! Шлюз MCP компонентов (спека §10).
//!
//! Ядро вызывает `POST <mcp.path>` компонента (JSON-RPC 2.0, Bearer токена компонента).
//! Инструменты компонента в ядре — `<id>_<имя>`; `readOnlyHint: true` → видны в `/mcp`,
//! прочие — только в `/mcp/ops` и выполняются после подтверждения человеком.
//! Ресурсы — URI с префиксом `rustmad-<id>:`. Инструкции — разделы `## <name>`.

use super::registry::Entry;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const PROTOCOL_VERSION: &str = "2024-11-05";
/// Префикс URI ресурса компонента: `rustmad-<id>:<uri компонента>`.
const RESOURCE_PREFIX: &str = "rustmad-";

/// Куда и с чем ходить к MCP-серверу компонента.
#[derive(Clone)]
struct Target {
    url: String,
    token: String,
}

struct Cached {
    name: String,
    version: String,
    target: Target,
    tools: Vec<Value>,
    instructions: Option<String>,
}

#[derive(Default)]
pub struct Gateway {
    cache: RwLock<BTreeMap<String, Cached>>,
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(CALL_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client")
    })
}

/// Ошибка вызова компонента.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// Запрос не дошёл (нет соединения) или компонент ответил 503: вызов не выполнен,
    /// его можно повторить.
    Unreachable(String),
    /// Запрос ушёл, но ответа нет (тайм-аут) или ответ — ошибка: компонент мог выполнить
    /// вызов. Повторять нельзя (двойная запись).
    Failed(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Unreachable(m) => write!(f, "unreachable: {m}"),
            CallError::Failed(m) => write!(f, "failed: {m}"),
        }
    }
}

/// Один вызов JSON-RPC компонента.
async fn rpc(t: &Target, method: &str, params: Value) -> Result<Value, CallError> {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let r = client()
        .post(&t.url)
        .bearer_auth(&t.token)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            let m = format!("{method}: {e}");
            if e.is_connect() {
                CallError::Unreachable(m)
            } else {
                CallError::Failed(m)
            }
        })?;
    if r.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
        return Err(CallError::Unreachable(format!("{method}: HTTP 503")));
    }
    if !r.status().is_success() {
        return Err(CallError::Failed(format!("{method}: HTTP {}", r.status())));
    }
    let v: Value = r
        .json()
        .await
        .map_err(|e| CallError::Failed(format!("{method}: {e}")))?;
    if let Some(e) = v.get("error") {
        return Err(CallError::Failed(format!("{method}: {e}")));
    }
    Ok(v.get("result").cloned().unwrap_or(Value::Null))
}

/// `<id>_<имя>` → (`id`, `имя`). В id нет `_` (`[a-z][a-z0-9-]*`), поэтому делим по первому.
fn split_name(full: &str) -> Option<(&str, &str)> {
    full.split_once('_')
}

impl Gateway {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<String, Cached>> {
        self.cache.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, BTreeMap<String, Cached>> {
        self.cache.write().unwrap_or_else(|p| p.into_inner())
    }

    /// `initialize` + `tools/list` компонента. Нет MCP в манифесте или сбой — записи нет
    /// (инструменты компонента пропадают), запись в журнал.
    pub async fn refresh(&self, e: &Entry) {
        let Some(m) = &e.manifest else {
            self.forget(&e.id);
            return;
        };
        let Some(mcp) = &m.mcp else {
            self.forget(&e.id);
            return;
        };
        let target = Target {
            url: format!("{}{}", e.base_url.trim_end_matches('/'), mcp.path),
            token: e.token.clone(),
        };
        let init = rpc(
            &target,
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "rustmad-core", "version": env!("CARGO_PKG_VERSION")}
            }),
        )
        .await;
        let init = match init {
            Ok(v) => v,
            Err(err) => {
                eprintln!("rustmad-core: component {} mcp: {err}", e.id);
                self.forget(&e.id);
                return;
            }
        };
        let tools = match rpc(&target, "tools/list", json!({})).await {
            Ok(v) => v
                .get("tools")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            Err(err) => {
                eprintln!("rustmad-core: component {} mcp: {err}", e.id);
                self.forget(&e.id);
                return;
            }
        };
        let instructions = init
            .get("instructions")
            .and_then(Value::as_str)
            .map(str::to_string);
        self.write().insert(
            e.id.clone(),
            Cached {
                name: m.name.clone(),
                version: m.version.clone(),
                target,
                tools,
                instructions,
            },
        );
    }

    /// Компонент удалён (пустой манифест): его инструменты пропадают.
    pub fn forget(&self, id: &str) {
        self.write().remove(id);
    }

    /// Версия манифеста, для которой собран кэш.
    pub fn version(&self, id: &str) -> Option<String> {
        self.read().get(id).map(|c| c.version.clone())
    }

    /// Инструменты всех компонентов с именами `<id>_<имя>`.
    /// `read_only` — только с `annotations.readOnlyHint == true`.
    pub fn tools(&self, read_only: bool) -> Vec<Value> {
        let mut out = Vec::new();
        for (id, c) in self.read().iter() {
            for t in &c.tools {
                let Some(name) = t.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if read_only && !hint(t) {
                    continue;
                }
                let mut t = t.clone();
                t["name"] = Value::String(format!("{id}_{name}"));
                out.push(t);
            }
        }
        out
    }

    /// `Some(true)` — инструмент только читает; `Some(false)` — пишет; `None` — нет такого.
    pub fn is_read_only(&self, full_name: &str) -> Option<bool> {
        let (id, name) = split_name(full_name)?;
        let g = self.read();
        let t = g
            .get(id)?
            .tools
            .iter()
            .find(|t| t.get("name").and_then(Value::as_str) == Some(name))?;
        Some(hint(t))
    }

    /// Имя компонента (`manifest.name`) по имени инструмента.
    pub fn component_name(&self, full_name: &str) -> Option<String> {
        let (id, _) = split_name(full_name)?;
        self.read().get(id).map(|c| c.name.clone())
    }

    /// Разделы инструкций компонентов: `## <name>` и текст.
    pub fn instructions(&self) -> String {
        let mut out = String::new();
        for c in self.read().values() {
            if let Some(text) = c.instructions.as_deref().filter(|t| !t.trim().is_empty()) {
                out.push_str(&format!("\n\n## {}\n\n{}", c.name, text.trim()));
            }
        }
        out
    }

    fn target(&self, id: &str) -> Option<Target> {
        self.read().get(id).map(|c| c.target.clone())
    }

    /// `tools/call` компонента (тайм-аут 30 с). `Ok` — результат компонента как есть
    /// (в том числе `isError: true`); `Err` — компонент недоступен или ответил ошибкой RPC.
    pub async fn call(&self, full_name: &str, args: &Value) -> Result<Value, CallError> {
        let unknown = || CallError::Failed("unknown tool".into());
        let (id, name) = split_name(full_name).ok_or_else(unknown)?;
        let t = self.target(id).ok_or_else(unknown)?;
        rpc(&t, "tools/call", json!({"name": name, "arguments": args})).await
    }

    /// Ресурсы всех компонентов; URI с префиксом `rustmad-<id>:`. Недоступный — пропуск.
    pub async fn resources(&self) -> Vec<Value> {
        let targets: Vec<(String, Target)> = self
            .read()
            .iter()
            .map(|(id, c)| (id.clone(), c.target.clone()))
            .collect();
        let mut out = Vec::new();
        for (id, t) in targets {
            match rpc(&t, "resources/list", json!({})).await {
                Ok(v) => {
                    for mut r in v
                        .get("resources")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                    {
                        prefix_uri(&mut r, &id);
                        out.push(r);
                    }
                }
                Err(e) => eprintln!("rustmad-core: component {id} mcp: {e}"),
            }
        }
        out
    }

    /// `resources/read` по URI `rustmad-<id>:<uri>`. URI в ответе — снова с префиксом.
    pub async fn read_resource(&self, uri: &str) -> Result<Value, String> {
        let (id, inner) = uri
            .strip_prefix(RESOURCE_PREFIX)
            .and_then(|r| r.split_once(':'))
            .ok_or("unknown resource")?;
        let t = self.target(id).ok_or("unknown resource")?;
        let mut v = rpc(&t, "resources/read", json!({"uri": inner}))
            .await
            .map_err(|e| e.to_string())?;
        if let Some(list) = v.get_mut("contents").and_then(Value::as_array_mut) {
            for c in list {
                prefix_uri(c, id);
            }
        }
        Ok(v)
    }
}

fn hint(t: &Value) -> bool {
    t.pointer("/annotations/readOnlyHint") == Some(&Value::Bool(true))
}

fn prefix_uri(v: &mut Value, id: &str) {
    if let Some(u) = v.get("uri").and_then(Value::as_str) {
        v["uri"] = Value::String(format!("{RESOURCE_PREFIX}{id}:{u}"));
    }
}
