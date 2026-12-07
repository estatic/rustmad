//! Операции управления (задача C.1): индексация и настройки.
//! Одна логика для REST (`/ops/*`) и MCP (`/mcp/ops`). Всё — под токеном.

use crate::http::AppState;
use crate::jobs::StartError;
use crate::search::DEFAULT_COLLECTION;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Ошибка операции: HTTP-статус и сообщение для клиента (без внутренних деталей).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsError {
    pub status: u16,
    pub message: String,
}

impl OpsError {
    fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }
    fn unavailable(message: &str) -> Self {
        Self {
            status: 503,
            message: message.into(),
        }
    }
}

impl From<StartError> for OpsError {
    fn from(e: StartError) -> Self {
        match e {
            StartError::Invalid(m) => OpsError::bad(m),
            StartError::Busy => OpsError {
                status: 409,
                message: e.to_string(),
            },
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct IndexRequest {
    pub zim: Option<String>,
    pub book: Option<String>,
    pub collection: Option<String>,
}

/// `ops.index`: индексировать один ZIM (файл библиотеки или книгу Kiwix).
pub fn index(state: &AppState, req: &IndexRequest) -> Result<Value, OpsError> {
    let ingest = state
        .ingest()
        .ok_or_else(|| OpsError::unavailable("ingest is not configured"))?;
    let collection = req.collection.as_deref().unwrap_or(DEFAULT_COLLECTION);
    let id = match (req.zim.as_deref(), req.book.as_deref()) {
        (Some(zim), None) => ingest.start(zim, collection, 0)?,
        (None, Some(book)) => ingest.start_book(book, collection)?,
        _ => return Err(OpsError::bad("give exactly one of zim or book")),
    };
    Ok(json!({ "job_id": id }))
}

/// `ops.reindex`: все ZIM библиотеки в коллекцию, одной задачей.
pub fn reindex(state: &AppState, collection: Option<&str>) -> Result<Value, OpsError> {
    let ingest = state
        .ingest()
        .ok_or_else(|| OpsError::unavailable("ingest is not configured"))?;
    let id = ingest.start_all(collection.unwrap_or(DEFAULT_COLLECTION))?;
    Ok(json!({ "job_id": id }))
}

/// Изменяемые ключи — только безопасные для смены по сети.
/// Не изменяются отсюда (только вручную в `rustmad.toml`):
/// - секреты (`api_token`, `ops_token`, `zeroclaw_token`, `provider.api_key`);
/// - `provider.base_url`: смена хоста уводит ключ API провайдера;
/// - `zeroclaw_agent`: подмена агента публичного чата на агента с записью;
/// - `allowed_hosts`: защита от DNS rebinding;
/// - `embed_model`: меняет размерность индекса.
#[derive(Clone, Copy)]
enum Kind {
    Theme,
    Name,
    Bool,
    Lang,
}

const SETTINGS: &[(&str, Kind)] = &[
    ("llm.active", Kind::Name),
    ("ui.theme", Kind::Theme),
    ("ui.lang", Kind::Lang),
    ("provider.model", Kind::Name),
    ("ingest.auto_index", Kind::Bool),
];

/// Список изменяемых ключей (для меню и описания инструмента).
pub fn setting_keys() -> Vec<&'static str> {
    SETTINGS.iter().map(|(k, _)| *k).collect()
}

fn valid_name(v: &str) -> bool {
    (1..=128).contains(&v.len())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
}

/// Проверенное значение в виде TOML.
fn to_item(
    kind: Kind,
    value: &str,
    themes_dir: Option<&Path>,
) -> Result<toml_edit::Item, OpsError> {
    let v = value.trim();
    let ok = match kind {
        Kind::Theme => {
            !v.is_empty()
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                && themes_dir.is_some_and(|d| d.join(v).join("theme.css").is_file())
        }
        Kind::Name => valid_name(v),
        Kind::Bool => matches!(v, "true" | "false"),
        Kind::Lang => v.parse::<crate::i18n::Lang>().is_ok(),
    };
    if !ok {
        return Err(OpsError::bad(match kind {
            Kind::Theme => format!("unknown theme {v:?}"),
            Kind::Name => "value must be 1-128 chars of A-Z a-z 0-9 . _ : / -".to_string(),
            Kind::Bool => "value must be true or false".to_string(),
            Kind::Lang => "language must be ru, en, pl or de".to_string(),
        }));
    }
    Ok(match kind {
        Kind::Bool => toml_edit::value(v == "true"),
        _ => toml_edit::value(v),
    })
}

/// Записи в конфиг идут по одной.
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

/// Текущие значения изменяемых настроек из `rustmad.toml` (секреты не отдаются).
/// Нет ключа: булево — `false`, строка — `null`.
pub fn get_settings(state: &AppState) -> Result<Value, OpsError> {
    let path = state
        .config_path()
        .ok_or_else(|| OpsError::unavailable("settings are not configured"))?;
    let text = std::fs::read_to_string(path).map_err(|e| {
        eprintln!("rustmad-core: ops get_settings: {}: {e}", path.display());
        OpsError {
            status: 500,
            message: "cannot read config file".into(),
        }
    })?;
    let doc: toml_edit::DocumentMut = text.parse().map_err(|_| OpsError {
        status: 500,
        message: "cannot parse config file".into(),
    })?;
    let mut out = serde_json::Map::new();
    for &(key, kind) in SETTINGS {
        let mut item = Some(doc.as_item());
        for part in key.split('.') {
            item = item.and_then(|i| i.get(part));
        }
        let v = match (kind, item.and_then(|i| i.as_value())) {
            (Kind::Bool, v) => json!(v.and_then(|v| v.as_bool()).unwrap_or(false)),
            (_, Some(v)) => v.as_str().map_or(Value::Null, |s| json!(s)),
            (_, None) => Value::Null,
        };
        out.insert(key.to_string(), v);
    }
    Ok(Value::Object(out))
}

/// `ops.set_setting`: пишет ключ в `rustmad.toml`, сохраняя комментарии.
/// Новое значение действует после перезапуска службы.
pub fn set_setting(state: &AppState, key: &str, value: &str) -> Result<Value, OpsError> {
    let Some(&(_, kind)) = SETTINGS.iter().find(|(k, _)| *k == key) else {
        return Err(OpsError::bad(format!(
            "key {key:?} cannot be changed; allowed: {}",
            setting_keys().join(", ")
        )));
    };
    let path = state
        .config_path()
        .ok_or_else(|| OpsError::unavailable("settings are not configured"))?;
    let item = to_item(kind, value, state.themes_dir())?;

    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fail = |what: &str, e: &dyn std::fmt::Display| {
        eprintln!(
            "rustmad-core: ops set_setting: {what} {}: {e}",
            path.display()
        );
        OpsError {
            status: 500,
            message: format!("cannot {what} config file"),
        }
    };
    let text = std::fs::read_to_string(path).map_err(|e| fail("read", &e))?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| fail("parse", &e))?;
    let mut parts = key.split('.');
    let first = parts.next().unwrap_or_default();
    match parts.next() {
        None => doc[first] = item,
        Some(second) => {
            if doc.get(first).is_none() {
                doc[first] = toml_edit::table();
            }
            doc[first][second] = item;
        }
    }
    std::fs::write(path, doc.to_string()).map_err(|e| fail("write", &e))?;
    Ok(json!({"key": key, "value": value.trim(), "restart_required": true}))
}

/// The live chat provider key: switched at once, no restart.
pub const LLM_ACTIVE: &str = "llm.active";

/// `set_setting` plus the live effects: `llm.active` switches the chat provider of core
/// at once and moves the ZeroClaw agents to the entry's `zeroclaw_provider`.
pub async fn apply_setting(state: &AppState, key: &str, value: &str) -> Result<Value, OpsError> {
    if key != LLM_ACTIVE {
        return set_setting(state, key, value);
    }
    let path = state
        .config_path()
        .ok_or_else(|| OpsError::unavailable("settings are not configured"))?;
    let cfg = crate::config::Config::load(path).map_err(|e| {
        eprintln!("rustmad-core: ops llm.active: {e}");
        OpsError {
            status: 500,
            message: "cannot read config file".into(),
        }
    })?;
    let llm_cfg = cfg
        .llm
        .as_ref()
        .ok_or_else(|| OpsError::bad("no [llm] providers in the config"))?;
    let name = value.trim();
    let Some(entry) = llm_cfg.providers.get(name) else {
        let names: Vec<&str> = llm_cfg.providers.keys().map(String::as_str).collect();
        return Err(OpsError::bad(format!(
            "llm.active must be one of: {}",
            names.join(", ")
        )));
    };
    let mut out = set_setting(state, key, name)?;
    if let Some(llm) = state.llm() {
        llm.set(name, entry.to_provider());
    }
    out["restart_required"] = json!(false);
    out["zeroclaw"] = json!(match (&entry.zeroclaw_provider, cfg.zeroclaw_url.trim()) {
        (None, _) => format!("no zeroclaw_provider for {name}"),
        (_, "") => "not switched: zeroclaw is not configured".to_string(),
        (Some(zp), url) => match crate::llm::switch_zeroclaw(
            &state.http,
            url,
            cfg.zeroclaw_token.as_deref(),
            &cfg.zeroclaw_agents,
            zp,
        )
        .await
        {
            Ok(_) => "switched".to_string(),
            Err(e) => {
                eprintln!("rustmad-core: ops llm.active: zeroclaw: {e}");
                format!("not switched: {e}")
            }
        },
    });
    Ok(out)
}

// --- Подтверждение человеком (C.3) ---
// Агент операций читает недоверенный текст (статьи библиотеки) и может ошибиться.
// Поэтому его инструменты записи ничего не выполняют: они создают ожидающее
// действие. Выполняет его только человек — кнопкой в `/ui/ops` (токен операций).

/// Сколько живёт неподтверждённое действие.
const PENDING_TTL: Duration = Duration::from_secs(15 * 60);
/// Не больше стольких ожидающих действий сразу.
const PENDING_MAX: usize = 20;

#[derive(Debug, Clone)]
enum Action {
    Index(IndexRequest),
    Reindex(Option<String>),
    Set {
        key: String,
        value: String,
    },
    Curate(CurateRequest),
    Translate(TranslateRequest),
    /// Инструмент записи компонента (шлюз MCP): `<id>_<tool>` с аргументами.
    Component {
        id: String,
        tool: String,
        args: Value,
    },
}

struct Pending {
    action: Action,
    summary: String,
    /// Полные данные действия для человека (аргументы инструмента компонента):
    /// описание короткое, а подтверждает человек то, что видит целиком.
    details: Option<String>,
    created: Instant,
}

/// Ожидающие действия одного сервера.
#[derive(Default)]
pub struct PendingStore(Mutex<Vec<(String, Pending)>>);

impl PendingStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(String, Pending)>> {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|(_, p)| p.created.elapsed() < PENDING_TTL);
        g
    }
}

fn valid_collection(c: Option<&str>) -> Result<(), OpsError> {
    match c {
        Some(c)
            if c.is_empty()
                || c.len() > 64
                || !c
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')) =>
        {
            Err(OpsError::bad(
                "collection must be 1-64 chars of A-Z a-z 0-9 _ -",
            ))
        }
        _ => Ok(()),
    }
}

fn store(state: &AppState, action: Action, summary: String) -> Result<Value, OpsError> {
    store_with_details(state, action, summary, None)
}

fn store_with_details(
    state: &AppState,
    action: Action,
    summary: String,
    details: Option<String>,
) -> Result<Value, OpsError> {
    let mut g = state.pending().lock();
    if g.len() >= PENDING_MAX {
        return Err(OpsError {
            status: 429,
            message: "too many pending actions; confirm or cancel some in /ui/ops".into(),
        });
    }
    let id = uuid::Uuid::new_v4().to_string();
    g.push((
        id.clone(),
        Pending {
            action,
            summary: summary.clone(),
            details,
            created: Instant::now(),
        },
    ));
    Ok(json!({
        "status": "pending_confirmation",
        "pending_id": id,
        "summary": summary,
        "next": "@@srv.t001@@",
    }))
}

/// Предложить индексацию (инструмент агента). Проверка аргументов — сразу.
pub fn propose_index(state: &AppState, req: &IndexRequest) -> Result<Value, OpsError> {
    valid_collection(req.collection.as_deref())?;
    let what = match (req.zim.as_deref(), req.book.as_deref()) {
        (Some(z), None) if !z.trim().is_empty() => format!("@@srv.t002@@ {z}"),
        (None, Some(b)) if !b.trim().is_empty() => {
            if let Some(ingest) = state.ingest() {
                ingest.check_book(b.trim())?;
            }
            format!("@@srv.t003@@ {b}")
        }
        _ => return Err(OpsError::bad("give exactly one of zim or book")),
    };
    let coll = req.collection.as_deref().unwrap_or(DEFAULT_COLLECTION);
    store(
        state,
        Action::Index(req.clone()),
        format!("@@srv.t004@@ {what} → @@srv.t005@@ {coll}"),
    )
}

/// Предложить переиндексацию всей библиотеки.
pub fn propose_reindex(state: &AppState, collection: Option<&str>) -> Result<Value, OpsError> {
    valid_collection(collection)?;
    let coll = collection.unwrap_or(DEFAULT_COLLECTION);
    store(
        state,
        Action::Reindex(collection.map(str::to_string)),
        format!("@@srv.t006@@ {coll}"),
    )
}

/// Предложить запись настройки. Ключ и значение проверяются сразу.
pub fn propose_setting(state: &AppState, key: &str, value: &str) -> Result<Value, OpsError> {
    let Some(&(_, kind)) = SETTINGS.iter().find(|(k, _)| *k == key) else {
        return Err(OpsError::bad(format!(
            "key {key:?} cannot be changed; allowed: {}",
            setting_keys().join(", ")
        )));
    };
    to_item(kind, value, state.themes_dir())?;
    let value = value.trim().to_string();
    store(
        state,
        Action::Set {
            key: key.to_string(),
            value: value.clone(),
        },
        format!("@@srv.t007@@ {key} = {value}"),
    )
}

/// Сколько символов аргументов показывать в описании действия компонента.
const COMPONENT_ARGS_SHOWN: usize = 200;

/// Предложить вызов инструмента записи компонента (`<id>_<tool>`).
/// Описание: «<name>: <tool> <аргументы ≤ 200 символов>».
pub fn propose_component(
    state: &AppState,
    full_name: &str,
    args: &Value,
) -> Result<Value, OpsError> {
    let (id, tool) = full_name
        .split_once('_')
        .ok_or_else(|| OpsError::bad("unknown tool"))?;
    let name = state
        .components()
        .and_then(|c| c.gateway.component_name(full_name))
        .unwrap_or_else(|| id.to_string());
    let text = args.to_string();
    let mut shown: String = text.chars().take(COMPONENT_ARGS_SHOWN).collect();
    if text.chars().count() > COMPONENT_ARGS_SHOWN {
        shown.push('…');
    }
    store_with_details(
        state,
        Action::Component {
            id: id.to_string(),
            tool: tool.to_string(),
            args: args.clone(),
        },
        format!("{name}: {tool} {shown}"),
        Some(serde_json::to_string_pretty(args).unwrap_or(text)),
    )
}

async fn call_component(
    state: &AppState,
    id: &str,
    tool: &str,
    args: &Value,
) -> Result<Value, OpsError> {
    let unavailable = |m: String| OpsError {
        status: 503,
        message: m,
    };
    let Some(c) = state.components() else {
        return Err(unavailable("components are not configured".into()));
    };
    use crate::components::mcp_gateway::CallError;
    match c.gateway.call(&format!("{id}_{tool}"), args).await {
        Ok(result) => Ok(json!({ "component": id, "tool": tool, "result": result })),
        // Не дошло: действие вернётся в список (503), человек подтвердит позже.
        Err(e @ CallError::Unreachable(_)) => {
            eprintln!("rustmad-core: component {id} tool {tool}: {e}");
            Err(unavailable(format!("component {id} unavailable")))
        }
        // Ушло, но ответ — ошибка или его нет: компонент мог выполнить запись.
        // В список не возвращаем (502), иначе повтор выполнит её второй раз.
        Err(e @ CallError::Failed(_)) => {
            eprintln!("rustmad-core: component {id} tool {tool}: {e}");
            Err(OpsError {
                status: 502,
                message: format!(
                    "component {id}: call failed or timed out; check the component before retrying"
                ),
            })
        }
    }
}

/// Список ожидающих действий (для UI).
pub fn pending_list(state: &AppState) -> Value {
    let g = state.pending().lock();
    let items: Vec<Value> = g
        .iter()
        .map(|(id, p)| {
            let mut v = json!({
                "id": id,
                "summary": p.summary,
                "age_secs": p.created.elapsed().as_secs(),
            });
            if let Some(d) = &p.details {
                v["details"] = Value::String(d.clone());
            }
            v
        })
        .collect();
    json!({ "pending": items })
}

fn take(state: &AppState, id: &str) -> Result<Pending, OpsError> {
    let mut g = state.pending().lock();
    let i = g.iter().position(|(k, _)| k == id).ok_or(OpsError {
        status: 404,
        message: "pending action not found (expired, done or cancelled)".into(),
    })?;
    Ok(g.remove(i).1)
}

/// Человек подтвердил: выполнить действие. Одноразово.
/// Занято (идёт другая задача) или служба недоступна — действие возвращается в список
/// с прежним id и временем: человек подтвердит его позже.
pub async fn confirm(state: &AppState, id: &str) -> Result<Value, OpsError> {
    let pending = take(state, id)?;
    let result = match pending.action.clone() {
        Action::Index(req) => index(state, &req),
        Action::Reindex(c) => reindex(state, c.as_deref()),
        Action::Set { key, value } => apply_setting(state, &key, &value).await,
        Action::Curate(req) => curate(state, req),
        Action::Translate(req) => translate(state, req),
        Action::Component {
            id: cid,
            tool,
            args,
        } => call_component(state, &cid, &tool, &args).await,
    };
    if let Err(e) = &result {
        if matches!(e.status, 409 | 503) {
            state.pending().lock().push((id.to_string(), pending));
        }
    }
    result
}

/// Человек отклонил действие.
pub fn cancel(state: &AppState, id: &str) -> Result<Value, OpsError> {
    let p = take(state, id)?;
    Ok(json!({ "cancelled": id, "summary": p.summary }))
}

// --- Курирование тем (D.1)

/// Тем в одном предложении — не больше.
pub const CURATE_MAX_TOPICS: usize = 10;
/// Статей-источников на тему.
const CURATE_SOURCES: usize = 5;
/// Ниже этой оценки совпадение слабое: не источник.
const CURATE_MIN_SCORE: f32 = 0.3;
/// Доля слов темы, которые должны быть в источнике. Оценка RRF статьи не по теме
/// всё равно ≥ 0.3 (первое место в векторном списке = 0.5), поэтому нужен этот фильтр.
const CURATE_MIN_COVERAGE: f32 = 0.5;

/// Статья по теме: в заголовке или тексте есть хотя бы половина слов темы (основы Snowball).
fn on_topic(topic: &str, title: &str, text: &str) -> bool {
    crate::lexical::coverage(topic, title, text) >= CURATE_MIN_COVERAGE
}
/// Коллекция страниц вики.
pub const WIKI_COLLECTION: &str = "wiki";

#[derive(Debug, Clone, Deserialize)]
pub struct CurateRequest {
    pub topics: Vec<String>,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    /// `true` — пересобрать и готовые темы (правки человека всё равно не перезаписываются).
    #[serde(default)]
    pub force: bool,
}

fn valid_text(what: &str, s: &str, max: usize) -> Result<(), OpsError> {
    let n = s.trim().chars().count();
    if n == 0 || n > max || s.chars().any(char::is_control) {
        return Err(OpsError::bad(format!(
            "{what} must be 1..{max} chars without control characters"
        )));
    }
    Ok(())
}

/// Предложить курирование тем. Модель и вики вызываются только после подтверждения.
pub fn propose_curate(state: &AppState, req: &CurateRequest) -> Result<Value, OpsError> {
    if state.curator().is_none() {
        return Err(OpsError::unavailable(
            "curation is not configured (wiki_url and provider)",
        ));
    }
    if req.topics.is_empty() || req.topics.len() > CURATE_MAX_TOPICS {
        return Err(OpsError::bad(format!("give 1..{CURATE_MAX_TOPICS} topics")));
    }
    for t in &req.topics {
        valid_text("topic", t, 200)?;
    }
    if let Some(sec) = &req.section {
        valid_text("section", sec, 200)?;
    }
    if let Some(lang) = &req.lang {
        if lang.is_empty()
            || lang.len() > 8
            || !lang.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
        {
            return Err(OpsError::bad("lang must be a language code like ru or en"));
        }
    }
    let mut req = req.clone();
    req.topics = req.topics.iter().map(|t| t.trim().to_string()).collect();
    let summary = format!(
        "@@srv.t008@@{}): {} → @@srv.t009@@{}",
        req.topics.len(),
        req.topics.join(", "),
        if req.force { ", @@srv.t010@@" } else { "" }
    );
    store(state, Action::Curate(req), summary)
}

/// Задача курирования: источники из поиска → страница → манифест; затем индекс вики.
fn curate(state: &AppState, req: CurateRequest) -> Result<Value, OpsError> {
    let curator = state
        .curator()
        .cloned()
        .ok_or_else(|| OpsError::unavailable("curation is not configured"))?;
    let ingest = state
        .ingest()
        .ok_or_else(|| OpsError::unavailable("ingest is not configured"))?;
    let indexer = ingest.wiki_indexer();
    let st = state.clone();
    let id = ingest.start_task("curate", WIKI_COLLECTION, move |progress| async move {
        use crate::curate::{Status, TopicRequest};
        use crate::ingest::IngestProgress;
        let mut p = IngestProgress {
            articles_total: req.topics.len(),
            ..IngestProgress::default()
        };
        progress.set(&p);
        let done: Vec<String> = curator
            .manifest()
            .map(|m| {
                m.topics
                    .into_iter()
                    .filter(|t| t.status == Status::Done)
                    .map(|t| t.topic)
                    .collect()
            })
            .unwrap_or_default();
        let books = book_ids(&st).await;
        let mut written = 0usize;
        for topic in &req.topics {
            if !req.force && done.contains(topic) {
                p.articles_done += 1;
                progress.set(&p);
                continue;
            }
            let sources = gather_sources(&st, &books, topic).await;
            let t = TopicRequest {
                topic: topic.clone(),
                section: req.section.clone().unwrap_or_default(),
                lang: req.lang.clone().unwrap_or_else(|| "ru".into()),
            };
            match curator.curate_topic(&t, &sources).await {
                Ok(_) => {
                    p.articles_done += 1;
                    written += 1;
                }
                Err(e) => {
                    eprintln!("rustmad-core: curate {topic:?}: {e}");
                    p.articles_failed += 1;
                }
            }
            progress.set(&p);
        }
        // Новые страницы — в поиск ассистента (коллекция `wiki`).
        if written > 0 {
            if let Some(reader) = st.wiki_reader() {
                indexer
                    .run(reader, WIKI_COLLECTION)
                    .await
                    .map_err(|mut e| {
                        e.progress = p.clone();
                        e
                    })?;
            }
        }
        Ok(p)
    })?;
    Ok(json!({ "job_id": id }))
}

// --- Перевод (E.1)

/// Что перевести: статья ZIM (книга Kiwix + путь) или страница вики.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum TranslateRef {
    Zim { book: String, path: String },
    Wiki { page: String },
}

#[derive(Debug, Clone, Deserialize)]
pub struct TranslateRequest {
    pub target_lang: String,
    #[serde(rename = "ref")]
    pub source: TranslateRef,
}

impl TranslateRef {
    fn key(&self) -> String {
        match self {
            TranslateRef::Zim { book, path } => crate::translate::zim_source(book, path),
            TranslateRef::Wiki { page } => crate::translate::wiki_source(page),
        }
    }

    /// Перевод индексируется в коллекцию источника: поиск находит его рядом с оригиналом.
    fn collection(&self) -> &'static str {
        match self {
            TranslateRef::Zim { .. } => DEFAULT_COLLECTION,
            TranslateRef::Wiki { .. } => WIKI_COLLECTION,
        }
    }
}

/// Предложить перевод одной статьи или страницы. Модель вызывается после подтверждения.
pub fn propose_translate(state: &AppState, req: &TranslateRequest) -> Result<Value, OpsError> {
    if state.translator().is_none() {
        return Err(OpsError::unavailable("translation is not configured"));
    }
    if !crate::translate::is_lang_code(&req.target_lang) {
        return Err(OpsError::bad(
            "target_lang must be a language code like en or de",
        ));
    }
    match &req.source {
        TranslateRef::Zim { book, path } => {
            valid_text("book", book, 200)?;
            valid_text("path", path, 500)?;
            if book.contains('/') {
                return Err(OpsError::bad("book must be a Kiwix book name"));
            }
            if state.library().is_none() {
                return Err(OpsError::unavailable("library (kiwix) is not configured"));
            }
        }
        TranslateRef::Wiki { page } => {
            if !crate::wiki::is_page_slug(page) {
                return Err(OpsError::bad("invalid wiki page"));
            }
            if state.wiki_reader().is_none() {
                return Err(OpsError::unavailable("wiki is not configured"));
            }
        }
    }
    let summary = format!("@@srv.t011@@ {} → {}", req.source.key(), req.target_lang);
    store(state, Action::Translate(req.clone()), summary)
}

/// Задача перевода: чистый текст источника → перевод (кэш) → индекс с языком.
fn translate(state: &AppState, req: TranslateRequest) -> Result<Value, OpsError> {
    let translator = state
        .translator()
        .cloned()
        .ok_or_else(|| OpsError::unavailable("translation is not configured"))?;
    let ingest = state
        .ingest()
        .ok_or_else(|| OpsError::unavailable("ingest is not configured"))?;
    let indexer = ingest.wiki_indexer();
    let collection = req.source.collection();
    let st = state.clone();
    let id = ingest.start_task("translate", collection, move |progress| async move {
        use crate::ingest::{IngestCause, IngestError, IngestProgress};
        let mut p = IngestProgress {
            articles_total: 1,
            ..IngestProgress::default()
        };
        progress.set(&p);
        let fail = |p: &IngestProgress, msg: String| IngestError {
            resume_offset: 0,
            progress: p.clone(),
            cause: IngestCause::Task(msg),
        };
        let (key, title, text) = source_text(&st, &req.source)
            .await
            .map_err(|e| fail(&p, e))?;
        let (t, _) = translator
            .translate(&key, &title, &text, &req.target_lang)
            .await
            .map_err(|e| fail(&p, e.to_string()))?;
        let mut done = indexer
            .run_articles(crate::translate::articles(&t), collection)
            .await?;
        p.articles_done = 1;
        p.chunks_embedded = done.chunks_embedded;
        done.articles_total = p.articles_total;
        progress.set(&p);
        Ok(done)
    })?;
    Ok(json!({ "job_id": id }))
}

/// Заголовок и чистый текст (A.1) источника перевода.
/// Адрес источника (ключ кэша), заголовок и текст с заголовками разделов (`## …`).
/// Заглушка-перенаправление ZIM заменяется целевой статьёй; ключ — по ней (M2).
async fn source_text(
    state: &AppState,
    r: &TranslateRef,
) -> Result<(String, String, String), String> {
    let (key, title, html) = match r {
        TranslateRef::Zim { book, path } => {
            let lib = state.library().ok_or("library (kiwix) is not configured")?;
            let (html, path) = lib
                .article_following_stubs(book, path)
                .await
                .map_err(|e| format!("article {book}/{path}: {e}"))?;
            let title = crate::zim_reader::html_title(&html)
                .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path).replace('_', " "));
            (crate::translate::zim_source(book, &path), title, html)
        }
        TranslateRef::Wiki { page } => {
            let reader = state.wiki_reader().ok_or("wiki is not configured")?;
            let a = reader
                .page(page)
                .await
                .map_err(|e| format!("wiki page {page}: {e}"))?;
            let title = if a.title.is_empty() {
                page.clone()
            } else {
                a.title
            };
            (r.key(), title, a.html)
        }
    };
    let text = crate::zim_reader::article_markdown(&html);
    // Заголовок статьи идёт к модели отдельно (`# …`): первая строка `## <заголовок>` — повтор.
    let text = match text.strip_prefix(&format!("## {title}")) {
        Some(rest) if rest.is_empty() || rest.starts_with('\n') => rest.trim_start().to_string(),
        _ => text,
    };
    if text.trim().is_empty() {
        return Err("source has no text".into());
    }
    Ok((key, title, text))
}

/// Серия (`source` в поиске) → (книга Kiwix, UUID архива).
async fn book_ids(state: &AppState) -> std::collections::HashMap<String, (String, String)> {
    let mut map = std::collections::HashMap::new();
    if let Some(lib) = state.library() {
        if let Ok(books) = lib.list().await {
            for b in books {
                map.insert(b.name, (b.book, b.id));
            }
        }
    }
    map
}

/// До `CURATE_SOURCES` разных статей по теме: гибридный поиск, оценка не ниже порога,
/// чистый текст (A.1) из Kiwix. Нет библиотеки или совпадений — пусто.
async fn gather_sources(
    state: &AppState,
    books: &std::collections::HashMap<String, (String, String)>,
    topic: &str,
) -> Vec<crate::curate::Source> {
    let Some(lib) = state.library() else {
        return Vec::new();
    };
    let hits = match state.search().search(topic, 20, DEFAULT_COLLECTION).await {
        Ok(h) => h,
        Err(e) => {
            eprintln!("rustmad-core: curate search {topic:?}: {e}");
            return Vec::new();
        }
    };
    let mut out: Vec<crate::curate::Source> = Vec::new();
    for h in hits {
        if out.len() >= CURATE_SOURCES || h.score < CURATE_MIN_SCORE {
            break;
        }
        let Some((book, uuid)) = books.get(&h.source) else {
            continue;
        };
        if out.iter().any(|s| s.book == *book && s.path == h.url) {
            continue;
        }
        let Ok(html) = lib.article_html(book, &h.url).await else {
            continue;
        };
        let text = crate::zim_reader::article_text(&html);
        if text.trim().is_empty() || !on_topic(topic, &h.title, &text) {
            continue;
        }
        out.push(crate::curate::Source {
            zim_uuid: uuid.clone(),
            book: book.clone(),
            path: h.url.clone(),
            title: h.title.clone(),
            text,
        });
    }
    out
}

#[cfg(test)]
mod curate_tests {
    use super::*;

    /// Ревью I3: оценка RRF не отсекает статьи не по теме (первое место в одном списке = 0.5).
    /// Источник курирования должен содержать слова темы.
    #[test]
    fn off_topic_sources_are_rejected() {
        let ohm = "Закон Ома связывает силу тока, напряжение и сопротивление проводника.";
        assert!(on_topic("Закон Ома", "Закон Ома", ohm));
        assert!(!on_topic(
            "Борщ",
            "Второй закон Ньютона",
            "Сила равна произведению массы на ускорение."
        ));
        // Половины слов темы достаточно.
        assert!(on_topic(
            "Электрический ток в металлах",
            "Электрический ток",
            "Ток — движение зарядов."
        ));
        assert!(
            !on_topic("", "Закон Ома", ohm),
            "пустая тема — не совпадение"
        );
    }
}
