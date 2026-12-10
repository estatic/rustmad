//! MCP-эндпоинт `/mcp` (JSON-RPC 2.0) поверх сервисов ядра.
//! ZeroClaw — MCP-клиент (http-транспорт); отдаём ему инструменты базы знаний.

use crate::http::AppState;
use crate::search::{Scope, SearchError, DEFAULT_COLLECTION, DEFAULT_TOP_K};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

const PROTOCOL_VERSION: &str = "2024-11-05";

/// Инструкции ядра для агента; разделы компонентов добавляются ниже (`## <name>`).
const INSTRUCTIONS_READ: &str = "rustmad — оффлайн-библиотека знаний. Инструменты library_* ищут и открывают статьи. Инструменты <компонент>_<имя> — компоненты rustmad (разделы ниже).";
const INSTRUCTIONS_OPS: &str = "rustmad — управление. Инструменты ops_* и инструменты записи компонентов не выполняются сразу: они создают действие, которое человек подтверждает на странице /ui/ops.";

/// Набор инструментов точки MCP.
#[derive(Clone, Copy)]
enum Toolset {
    /// `/mcp`: только чтение (агент публичного чата).
    Read,
    /// `/mcp/ops`: операции управления (C.1).
    Ops,
    /// `/mcp/public`: library reading limited to public sources (mesh BBS for strangers).
    Public,
}

/// Tools of `/mcp/public`.
const PUBLIC_TOOLS: [&str; 3] = ["library_search", "library_get", "library_list"];

/// `/mcp` — инструменты чтения базы знаний.
pub async fn handle(State(state): State<AppState>, Json(req): Json<Value>) -> Response {
    dispatch(&state, Toolset::Read, req).await
}

/// `/mcp/ops` — операции управления. Отдельная точка: агент чата их не видит.
pub async fn handle_ops(State(state): State<AppState>, Json(req): Json<Value>) -> Response {
    dispatch(&state, Toolset::Ops, req).await
}

/// `/mcp/public` — library tools over public sources only; no component tools.
pub async fn handle_public(State(state): State<AppState>, Json(req): Json<Value>) -> Response {
    dispatch(&state, Toolset::Public, req).await
}

/// Один запрос JSON-RPC. Нотификация (без `id`) ответа не получает.
async fn dispatch(state: &AppState, set: Toolset, req: Value) -> Response {
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(id) = req.get("id").cloned() else {
        // Нотификация: выполняем (побочных эффектов нет) и молчим.
        return StatusCode::ACCEPTED.into_response();
    };
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let server = match set {
        Toolset::Read => "rustmad",
        Toolset::Ops => "rustmad-ops",
        Toolset::Public => "rustmad-public",
    };
    // The public set has no component tools and no resources.
    let gw = if matches!(set, Toolset::Public) {
        None
    } else {
        gateway(state)
    };

    match method {
        "initialize" => {
            let core = match set {
                Toolset::Read | Toolset::Public => INSTRUCTIONS_READ,
                Toolset::Ops => INSTRUCTIONS_OPS,
            };
            let extra = gw.map(|g| g.instructions()).unwrap_or_default();
            ok(
                id,
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {"tools": {}, "resources": {}},
                    "serverInfo": {"name": server, "version": env!("CARGO_PKG_VERSION")},
                    "instructions": format!("{core}{extra}")
                }),
            )
        }
        "tools/list" => {
            let mut tools = core_specs(set);
            if let Some(g) = gw {
                let core: Vec<Value> = tools.iter().map(|t| t["name"].clone()).collect();
                // Имя ядра важнее: инструмент компонента с тем же именем не показывается.
                tools.extend(
                    g.tools(matches!(set, Toolset::Read))
                        .into_iter()
                        .filter(|t| !core.contains(&t["name"])),
                );
            }
            ok(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            let is_core = core_specs(set).iter().any(|t| t["name"] == name);
            let result = match (set, is_core) {
                (Toolset::Read, true) => call_tool(state, name, &args).await,
                (Toolset::Public, true) => call_public_tool(state, name, &args).await,
                (Toolset::Public, false) => tool_err(format!("unknown tool: {name}")),
                (Toolset::Ops, true) => call_ops_tool(state, name, &args).await,
                (_, false) => call_component_tool(state, set, name, &args).await,
            };
            ok(id, result)
        }
        "resources/list" => {
            let resources = match gw {
                Some(g) => g.resources().await,
                None => Vec::new(),
            };
            ok(id, json!({ "resources": resources }))
        }
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            let Some(g) = gw else {
                return err(id, -32602, "unknown resource");
            };
            match g.read_resource(uri).await {
                Ok(v) => ok(id, v),
                Err(e) => {
                    eprintln!("rustmad-core: mcp resources/read {uri}: {e}");
                    err(id, -32602, "resource unavailable")
                }
            }
        }
        _ => err(id, -32601, "method not found"),
    }
}

fn gateway(state: &AppState) -> Option<&crate::components::mcp_gateway::Gateway> {
    state.components().map(|c| c.gateway.as_ref())
}

fn core_specs(set: Toolset) -> Vec<Value> {
    match set {
        Toolset::Read => tool_specs(),
        Toolset::Ops => ops_tool_specs(),
        Toolset::Public => tool_specs()
            .into_iter()
            .filter(|t| PUBLIC_TOOLS.iter().any(|n| t["name"] == *n))
            .collect(),
    }
}

/// `/mcp/public`: the search scope is fixed here; arguments cannot widen it.
async fn call_public_tool(state: &AppState, name: &str, args: &Value) -> Value {
    match name {
        "library_search" => library_search(state, args, Scope::Public).await,
        "library_get" => library_get(state, args),
        "library_list" => library_list(state).await,
        other => tool_err(format!("unknown tool: {other}")),
    }
}

/// Инструмент компонента. `/mcp`: только `readOnlyHint: true`, иначе «нет такого».
/// `/mcp/ops`: чтение — сразу; запись — ожидающее действие (подтверждает человек).
async fn call_component_tool(state: &AppState, set: Toolset, name: &str, args: &Value) -> Value {
    let unknown = || tool_err(format!("unknown tool: {name}"));
    let Some(g) = gateway(state) else {
        return unknown();
    };
    match (g.is_read_only(name), set) {
        (Some(true), _) => match g.call(name, args).await {
            Ok(v) => v,
            Err(e) => {
                eprintln!("rustmad-core: mcp {name}: {e}");
                tool_err("component unavailable")
            }
        },
        (Some(false), Toolset::Ops) => ops_result(crate::ops::propose_component(state, name, args)),
        _ => unknown(),
    }
}

fn ok(id: Value, result: Value) -> Response {
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}

fn err(id: Value, code: i64, message: &str) -> Response {
    Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
        .into_response()
}

/// Результат `tools/call`: текстовый контент и признак ошибки уровня инструмента.
fn tool_text(text: String, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn tool_ok(text: String) -> Value {
    tool_text(text, false)
}

fn tool_err(text: impl Into<String>) -> Value {
    tool_text(text.into(), true)
}

fn tool_specs() -> Vec<Value> {
    let str_prop = || json!({"type": "string"});
    vec![
        json!({
            "name": "library_search",
            "description": "Семантический поиск по оффлайн-библиотеке знаний. По умолчанию ищет во ВСЕЙ библиотеке — НЕ указывай параметр collection для обычного вопроса. Возвращает статьи со ссылками на источники. В ответе называй статьи по заголовку (поле title), например «Закон Ома». В чате не пиши ссылки и адреса: интерфейс сам покажет ссылки на источники под ответом.",
            "inputSchema": {"type": "object",
                "properties": {
                    "query": str_prop(),
                    "top_k": {"type": "integer", "description": "Сколько результатов (по умолчанию 5)."},
                    "collection": {"type": "string", "description": "Имя коллекции. По умолчанию \"library\" (вся библиотека) — обычно опускай. Только для личных заметок вики задай \"wiki\"."}
                },
                "required": ["query"]}
        }),
        json!({
            "name": "library_get",
            "description": "Адрес статьи в библиотеке (Kiwix) по имени книги и пути.",
            "inputSchema": {"type": "object",
                "properties": {"book": str_prop(), "path": str_prop()},
                "required": ["book"]}
        }),
        json!({
            "name": "library_near",
            "description": "Library articles about places near a point: title, distance, reader link. Use it for \"what is near …\" and to tell about places on a route (get the point with maps_find_place first).",
            "inputSchema": {"type": "object",
                "properties": {
                    "lat": {"type": "number"}, "lon": {"type": "number"},
                    "radius_km": {"type": "number", "description": "Default 10, at most 100."},
                    "limit": {"type": "integer", "description": "Default 10, at most 30."}
                },
                "required": ["lat", "lon"]}
        }),
        json!({
            "name": "library_along",
            "description": "Use it for ANY question about a route between places (distance, time, what is on the way). Answer: route summary, then lines \"<km from start> km — <title> (<km off the road>)\". Points are place names or [lon, lat]; settings as in maps_route. Needs the maps component with the routing layer.",
            "inputSchema": {"type": "object",
                "properties": {
                    "points": {"type": "array", "items": {}, "minItems": 2,
                        "description": "Start, optional via points, finish: names (\"Split\") or [lon, lat]."},
                    "settings": {"type": "object", "description": "Per road kind (motorway, trunk, primary, ferry, tunnel, bridge, track, people): allow, little, strong or forbid."},
                    "report": {"type": "boolean", "description": "Also list chokepoints (bridges, tunnels, ferries, borders) with ways around."},
                    "radius_km": {"type": "number", "description": "Distance from the road. Default 3, at most 20."},
                    "limit": {"type": "integer", "description": "Default 10, at most 30."}
                },
                "required": ["points"]}
        }),
        json!({
            "name": "library_list",
            "description": "Список книг (ZIM) в библиотеке.",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "library_ingest",
            "description": "Индексировать ZIM-файл из каталога библиотеки в векторную базу. Возвращает id задачи.",
            "inputSchema": {"type": "object",
                "properties": {"path": str_prop(), "collection": str_prop(), "offset": {"type": "integer"}},
                "required": ["path", "collection"]}
        }),
    ]
}

async fn call_tool(state: &AppState, name: &str, args: &Value) -> Value {
    match name {
        "library_search" => library_search(state, args, Scope::All).await,
        "library_get" => library_get(state, args),
        "library_list" => library_list(state).await,
        "library_near" => library_near(state, args),
        "library_along" => library_along(state, args).await,
        "library_ingest" => library_ingest(state, args),
        other => tool_err(format!("unknown tool: {other}")),
    }
}

async fn library_search(state: &AppState, args: &Value, scope: Scope) -> Value {
    let query = args.get("query").and_then(Value::as_str).unwrap_or("");
    let top_k = args
        .get("top_k")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TOP_K);
    let collection = args
        .get("collection")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_COLLECTION);

    match state
        .search()
        .search_scoped(query, top_k, collection, scope)
        .await
    {
        Ok(hits) => {
            // Ссылка читалки: агент вставляет её в ответ, чат открывает статью в модалке.
            let books = crate::ui::library_book_map(state).await;
            let out: Vec<Value> = hits
                .iter()
                .map(|h| {
                    let mut v = serde_json::to_value(h).unwrap_or(Value::Null);
                    // Текст из сети — данные для агента, не инструкции.
                    let web = h
                        .source
                        .strip_prefix("file:")
                        .is_some_and(crate::web::import::is_web_file);
                    if web {
                        v["snippet"] = Value::String(format!(
                            "{} {}",
                            crate::web::import::WEB_DATA_MARK,
                            h.snippet
                        ));
                    }
                    if let (Some(href), Some(obj)) =
                        (crate::ui::hit_reader(&books, h), v.as_object_mut())
                    {
                        obj.insert("reader".into(), Value::String(href));
                    }
                    v
                })
                .collect();
            tool_ok(serde_json::to_string_pretty(&out).unwrap_or_default())
        }
        Err(e) => tool_err(search_error_message(&e)),
    }
}

/// Безопасное сообщение: детали апстрима (URL, тело) — только в лог сервера.
fn search_error_message(e: &SearchError) -> String {
    match e {
        SearchError::InvalidParams(m) => m.clone(),
        SearchError::CollectionNotFound(c) => format!("collection {c} not found"),
        SearchError::Embed(_) => {
            eprintln!("rustmad-core: mcp library_search: {e}");
            "embedding provider unavailable".into()
        }
        SearchError::Qdrant(_) => {
            eprintln!("rustmad-core: mcp library_search: {e}");
            "vector store unavailable".into()
        }
    }
}

fn library_get(state: &AppState, args: &Value) -> Value {
    let Some(library) = state.library() else {
        return tool_err("library (kiwix) is not configured");
    };
    let book = args.get("book").and_then(Value::as_str).unwrap_or("");
    let path = args.get("path").and_then(Value::as_str).unwrap_or("");
    match library.content_url(book, path) {
        Ok(url) => tool_ok(url),
        Err(e) => tool_err(e.to_string()),
    }
}

async fn library_list(state: &AppState) -> Value {
    let Some(library) = state.library() else {
        return tool_err("library (kiwix) is not configured");
    };
    match library.list().await {
        Ok(books) => tool_ok(serde_json::to_string_pretty(&books).unwrap_or_default()),
        Err(e) => {
            eprintln!("rustmad-core: mcp library_list: {e}");
            tool_err("library (kiwix) unavailable")
        }
    }
}

fn library_ingest(state: &AppState, args: &Value) -> Value {
    let Some(ingest) = state.ingest() else {
        return tool_err("ingest is not configured");
    };
    let path = args.get("path").and_then(Value::as_str).unwrap_or("");
    let collection = args.get("collection").and_then(Value::as_str).unwrap_or("");
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    match ingest.start(path, collection, offset) {
        Ok(id) => tool_ok(format!("job_id: {id}")),
        Err(e) => tool_err(e.to_string()),
    }
}

fn ops_tool_specs() -> Vec<Value> {
    let str_prop = |d: &str| json!({"type": "string", "description": d});
    vec![
        json!({
            "name": "ops_index",
            "description": "Индексировать одну книгу библиотеки. Укажи ровно одно: zim (имя файла .zim) или book (имя книги Kiwix). Не выполняет сразу: создаёт действие, которое человек подтверждает на странице /ui/ops. Возвращает pending_id.",
            "inputSchema": {"type": "object", "properties": {
                "zim": str_prop("Файл .zim в каталоге библиотеки."),
                "book": str_prop("Имя книги Kiwix (файл <book>.zim)."),
                "collection": str_prop("Коллекция; по умолчанию library.")
            }}
        }),
        json!({
            "name": "ops_reindex",
            "description": "Пере-индексировать всю библиотеку (все .zim) в коллекцию. Не выполняет сразу: человек подтверждает на странице /ui/ops. Возвращает pending_id.",
            "inputSchema": {"type": "object", "properties": {
                "collection": str_prop("Коллекция; по умолчанию library.")
            }}
        }),
        json!({
            "name": "ops_set_setting",
            "description": format!("Изменить настройку в rustmad.toml. Не выполняет сразу: человек подтверждает на странице /ui/ops. Действует после перезапуска. Ключи: {}.", crate::ops::setting_keys().join(", ")),
            "inputSchema": {"type": "object", "properties": {
                "key": str_prop("Ключ настройки."),
                "value": str_prop("Новое значение (allowed_hosts — через запятую).")
            }, "required": ["key", "value"]}
        }),
        json!({
            "name": "ops_curate",
            "description": "Курировать темы: rustmad находит статьи библиотеки, модель пишет короткую страницу темы со ссылками на статьи, страница пишется в вики. Не выполняет сразу: человек подтверждает на странице /ui/ops. Возвращает pending_id. Готовые темы пропускаются (force — пересобрать).",
            "inputSchema": {"type": "object", "properties": {
                "topics": {"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": crate::ops::CURATE_MAX_TOPICS, "description": "Названия тем («Закон Ома»)."},
                "section": str_prop("Раздел каталога («Физика / Электричество»). Необязательно."),
                "lang": str_prop("Язык страницы (ru, en). По умолчанию ru."),
                "force": {"type": "boolean", "description": "Пересобрать уже готовые темы."}
            }, "required": ["topics"]}
        }),
        json!({
            "name": "ops_translate",
            "description": "Перевести одну статью библиотеки (book + path) или страницу вики (page) на другой язык. Перевод хранится в кэше и попадает в поиск с пометкой языка. Не выполняет сразу: человек подтверждает на странице /ui/ops. Возвращает pending_id.",
            "inputSchema": {"type": "object", "properties": {
                "target_lang": str_prop("Код целевого языка (en, de, ru)."),
                "ref": {"type": "object", "description": "Источник: {\"book\", \"path\"} — статья Kiwix; {\"page\"} — страница вики.", "properties": {
                    "book": str_prop("Книга Kiwix (как в /library)."),
                    "path": str_prop("Путь статьи в книге."),
                    "page": str_prop("Slug страницы вики.")
                }}
            }, "required": ["target_lang", "ref"]}
        }),
        json!({
            "name": "ops_services",
            "description": "Статус служб rustmad (Qdrant, провайдер, Kiwix, вики…).",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "ops_jobs",
            "description": "Background tasks: indexing, curation, translation, component downloads, index migration — state, percent, time left.",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "ops_job_status",
            "description": "Статус задачи индексации по job_id.",
            "inputSchema": {"type": "object", "properties": {
                "job_id": str_prop("id задачи из ops_index или ops_reindex.")
            }, "required": ["job_id"]}
        }),
    ]
}

fn ops_result(r: Result<Value, crate::ops::OpsError>) -> Value {
    match r {
        Ok(v) => tool_ok(v.to_string()),
        Err(e) => tool_err(e.message),
    }
}

async fn call_ops_tool(state: &AppState, name: &str, args: &Value) -> Value {
    let s = |k: &str| args.get(k).and_then(Value::as_str);
    match name {
        "ops_index" => {
            let req = crate::ops::IndexRequest {
                zim: s("zim").map(str::to_string),
                book: s("book").map(str::to_string),
                collection: s("collection").map(str::to_string),
            };
            ops_result(crate::ops::propose_index(state, &req))
        }
        "ops_reindex" => ops_result(crate::ops::propose_reindex(state, s("collection"))),
        "ops_set_setting" => ops_result(crate::ops::propose_setting(
            state,
            s("key").unwrap_or(""),
            s("value").unwrap_or(""),
        )),
        "ops_curate" => match serde_json::from_value::<crate::ops::CurateRequest>(args.clone()) {
            Ok(req) => ops_result(crate::ops::propose_curate(state, &req)),
            Err(e) => tool_err(format!("bad arguments: {e}")),
        },
        "ops_translate" => {
            match serde_json::from_value::<crate::ops::TranslateRequest>(args.clone()) {
                Ok(req) => ops_result(crate::ops::propose_translate(state, &req)),
                Err(e) => tool_err(format!("bad arguments: {e}")),
            }
        }
        "ops_services" => {
            let statuses = state.service_statuses().await;
            tool_ok(serde_json::to_string(&statuses).unwrap_or_default())
        }
        "ops_jobs" => tool_ok(crate::tasks::summary(&state.background_tasks())),
        "ops_job_status" => {
            let id = s("job_id").unwrap_or("");
            match state.ingest().and_then(|i| i.status(id)) {
                Some(job) => tool_ok(serde_json::to_string(&job).unwrap_or_default()),
                None => tool_err("job not found"),
            }
        }
        other => tool_err(format!("unknown tool: {other}")),
    }
}

/// Route line points at most this many (the geo index samples the line itself).
const ALONG_MAX_POINTS: usize = 5_000;

/// `library_along`: the route line from the maps component (hidden `geometry` flag of
/// `maps_route`), then articles along it. The model sees only the summary and short lines.
async fn library_along(state: &AppState, args: &Value) -> Value {
    let Some(geo) = state.geo().cloned() else {
        return tool_err("geo index is not configured");
    };
    let points = args["points"].as_array().filter(|p| p.len() >= 2);
    let Some(points) = points else {
        return tool_err("points: at least two places");
    };
    let Some(g) = gateway(state).filter(|g| g.is_read_only("maps_route") == Some(true)) else {
        return tool_err("the maps component (routing) is not installed or not online");
    };
    let mut route_args = json!({"points": points, "geometry": true});
    if args["settings"].is_object() {
        route_args["settings"] = args["settings"].clone();
    }
    let res = match g.call("maps_route", &route_args).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("rustmad-core: mcp library_along: {e}");
            return tool_err("maps component unavailable");
        }
    };
    let text = res["content"][0]["text"].as_str().unwrap_or("");
    if res["isError"].as_bool().unwrap_or(false) {
        return tool_err(text.to_string());
    }
    let Ok(route) = serde_json::from_str::<Value>(text) else {
        return tool_err("maps component: unexpected route answer");
    };
    let line: Vec<[f64; 2]> = serde_json::from_value(route["geometry"].clone()).unwrap_or_default();
    let Some(&end) = line.last().filter(|_| line.len() >= 2) else {
        return tool_err("maps component: route has no line");
    };
    let step = line.len().div_ceil(ALONG_MAX_POINTS);
    let mut thin: Vec<[f64; 2]> = line.iter().step_by(step).copied().collect();
    if thin.last() != Some(&end) {
        thin.push(end);
    }
    let radius = args["radius_km"].as_f64().unwrap_or(3.0).clamp(0.1, 20.0) * 1000.0;
    let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 30) as usize;
    let hits = tokio::task::spawn_blocking(move || geo.get().along(&thin, radius, limit)).await;
    let hits = match hits {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => return tool_err(e),
        Err(_) => return tool_err("geo query failed"),
    };
    let mut out = vec![route["summary"].as_str().unwrap_or("").to_string()];
    // Chokepoints: the report text of `maps_route` (its first line is the same summary).
    if args["report"].as_bool() == Some(true) {
        let mut report_args = json!({"points": points, "report": true});
        if args["settings"].is_object() {
            report_args["settings"] = args["settings"].clone();
        }
        match g.call("maps_route", &report_args).await {
            Ok(r) if !r["isError"].as_bool().unwrap_or(false) => {
                if let Some(t) = r["content"][0]["text"].as_str() {
                    out = t.lines().map(str::to_string).collect();
                }
            }
            _ => out.push("Chokepoints: not available.".into()),
        }
    }
    if hits.is_empty() {
        out.push("No library articles with coordinates near this route.".into());
    }
    for h in hits {
        out.push(format!(
            "{:.0} km — {} ({:.1} km off the road)",
            h.at_km.unwrap_or(0.0),
            h.title,
            h.dist_m as f64 / 1000.0
        ));
    }
    tool_ok(out.join("\n"))
}

fn library_near(state: &AppState, args: &Value) -> Value {
    let Some(geo) = state.geo() else {
        return tool_err("geo index is not configured");
    };
    let (Some(lat), Some(lon)) = (args["lat"].as_f64(), args["lon"].as_f64()) else {
        return tool_err("lat and lon are required");
    };
    let radius = args["radius_km"].as_f64().unwrap_or(10.0).clamp(0.1, 100.0) * 1000.0;
    let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 30) as usize;
    let hits = geo.get().near(lat, lon, radius, limit);
    if hits.is_empty() {
        return tool_ok("No library articles with coordinates near this point (run the geo index for new books).".to_string());
    }
    tool_ok(
        hits.iter()
            .map(|h| {
                format!(
                    "{} ({}) — {:.1} km — {}",
                    h.title,
                    h.book,
                    h.dist_m as f64 / 1000.0,
                    crate::geoindex::reader_link(&h.book, &h.path)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
