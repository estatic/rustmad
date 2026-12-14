//! HTTP API rustmad-core (axum).

use crate::chat::{ChatClient, ChatError};
use crate::jobs::{IngestService, StartError};
use crate::library::{LibraryError, LibraryService};
use crate::search::{SearchError, SearchHit, SearchService, DEFAULT_COLLECTION, DEFAULT_TOP_K};
use crate::services::{check_all, ServiceTarget};
use crate::wiki::{WikiError, WikiProxy, WikiReader};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    search: Arc<SearchService>,
    services: Arc<Vec<ServiceTarget>>,
    ingest: Option<Arc<IngestService>>,
    library: Option<Arc<LibraryService>>,
    wiki: Option<Arc<WikiProxy>>,
    wiki_reader: Option<Arc<WikiReader>>,
    chat: Option<Arc<ChatClient>>,
    /// Агент операций ZeroClaw (C.3): только под токеном операций.
    ops_chat: Option<Arc<ChatClient>>,
    /// Navigator agent (maps 3c): `POST /chat` with `agent: "navigator"`.
    nav_chat: Option<Arc<ChatClient>>,
    mesh: Option<Arc<crate::mesh::MeshApi>>,
    /// Route reviewer agent (maps AI review): `POST /maps/review`.
    review_chat: Option<Arc<ChatClient>>,
    /// Whole route review (maps candidates + the model's choice).
    review_timeout: std::time::Duration,
    /// The live chat LLM provider (`[llm]`, switch `llm.active`).
    llm: Option<Arc<crate::llm::Llm>>,
    /// Действия агента операций, ждущие подтверждения человека (C.3).
    pending: Arc<crate::ops::PendingStore>,
    /// Курирование тем (D.1). `None` — не настроено.
    curator: Option<Arc<crate::curate::Curator>>,
    translator: Option<Arc<crate::translate::Translator>>,
    files: Option<Arc<crate::files::FileStore>>,
    /// ZIM sources and downloads (Library tab, "Add books").
    zim: Option<Arc<crate::zim_api::Zim>>,
    /// Операции UI без токена (`ui.open_ops`).
    open_ops: bool,
    /// Запасное значение cookie сеанса UI, если `ops_token` не задан (на время процесса).
    ui_session_fallback: Arc<str>,
    api_token: Option<Arc<str>>,
    /// Токен операций (`/ops/*`, `/mcp/ops`). Отдельный от `api_token`: тот лежит
    /// в конфиге ZeroClaw. `None` — операции выключены.
    ops_token: Option<Arc<str>>,
    /// Токен агента для `/mcp/ops`: предлагает действия, не подтверждает их.
    agent_ops_token: Option<Arc<str>>,
    /// Token of the sync component: opens only `/ops/sync/*`.
    sync_ops_token: Option<Arc<str>>,
    /// Vector size of the embedding model (`embed_dim`).
    embed_dim: u64,
    allowed_hosts: Arc<Vec<String>>,
    themes_dir: Option<Arc<std::path::PathBuf>>,
    default_theme: Arc<str>,
    /// Language from the config at start; `ui.lang` in the file wins.
    default_lang: crate::i18n::Lang,
    /// Файл `rustmad.toml` для `ops.set_setting`. `None` — настройки не меняются.
    config_path: Option<Arc<std::path::PathBuf>>,
    /// Компоненты (контракт v1): реестр и события. `None` — компонентов нет.
    components: Option<Arc<crate::components::bus::Components>>,
    /// Поиск в сети и импорт. `None` — выключено (нет `[web] searxng_url`).
    web: Option<Arc<crate::web::Web>>,
    /// Disk index folder: the migration progress file lives there.
    index_dir: Option<Arc<std::path::PathBuf>>,
    /// Coordinates of library articles.
    geo: Option<Arc<crate::geoindex::SharedGeo>>,
    pub(crate) http: reqwest::Client,
}

impl AppState {
    pub fn new(search: Arc<SearchService>) -> Self {
        Self {
            search,
            services: Arc::new(Vec::new()),
            ingest: None,
            library: None,
            wiki: None,
            wiki_reader: None,
            chat: None,
            ops_chat: None,
            nav_chat: None,
            mesh: None,
            review_chat: None,
            review_timeout: std::time::Duration::from_secs(120),
            llm: None,
            pending: Arc::default(),
            curator: None,
            translator: None,
            files: None,
            zim: None,
            open_ops: false,
            ui_session_fallback: Arc::from(uuid::Uuid::new_v4().simple().to_string()),
            api_token: None,
            ops_token: None,
            agent_ops_token: None,
            sync_ops_token: None,
            embed_dim: 0,
            allowed_hosts: Arc::new(Vec::new()),
            themes_dir: None,
            default_theme: Arc::from("terminal"),
            default_lang: crate::i18n::Lang::default(),
            config_path: None,
            components: None,
            web: None,
            index_dir: None,
            geo: None,
            http: reqwest::Client::new(),
        }
    }

    /// Включает UI: каталог тем и тема по умолчанию.
    pub fn with_ui(mut self, themes_dir: std::path::PathBuf, default_theme: String) -> Self {
        self.themes_dir = Some(Arc::new(themes_dir));
        if !default_theme.is_empty() {
            self.default_theme = Arc::from(default_theme);
        }
        self
    }

    /// Пустой или `None` токен — API открыт.
    pub fn with_api_token(mut self, token: Option<String>) -> Self {
        self.api_token = token.filter(|t| !t.is_empty()).map(Arc::from);
        self
    }

    /// Токен операций C.1. Пустой или `None` — операции выключены (503).
    pub fn with_agent_ops_token(mut self, token: Option<String>) -> Self {
        self.agent_ops_token = token.filter(|t| !t.is_empty()).map(Arc::from);
        self
    }

    /// The sync component token: only `/ops/sync/*`, nothing else. None — sync is off (503).
    pub fn with_sync_ops_token(mut self, token: Option<String>) -> Self {
        self.sync_ops_token = token.filter(|t| !t.is_empty()).map(Arc::from);
        self
    }

    pub fn with_embed_dim(mut self, dim: u64) -> Self {
        self.embed_dim = dim;
        self
    }

    pub(crate) fn search_service(&self) -> &SearchService {
        &self.search
    }

    pub(crate) fn embed_dim(&self) -> u64 {
        self.embed_dim
    }

    pub fn with_ops_token(mut self, token: Option<String>) -> Self {
        self.ops_token = token.filter(|t| !t.is_empty()).map(Arc::from);
        self
    }

    /// Дополнительные имена `Host` для работы без токена (например, за proxy).
    pub fn with_allowed_hosts(mut self, hosts: Vec<String>) -> Self {
        self.allowed_hosts = Arc::new(hosts);
        self
    }

    pub fn with_library(mut self, library: Arc<LibraryService>) -> Self {
        self.library = Some(library);
        self
    }

    pub fn with_wiki(mut self, wiki: Arc<WikiProxy>) -> Self {
        self.wiki = Some(wiki);
        self
    }

    /// Читалка вики (`/reader/wiki`).
    pub fn with_wiki_reader(mut self, reader: Arc<WikiReader>) -> Self {
        self.wiki_reader = Some(reader);
        self
    }

    /// Чат через шлюз ZeroClaw (`POST /chat`).
    pub fn with_chat(mut self, chat: Arc<ChatClient>) -> Self {
        self.chat = Some(chat);
        self
    }

    /// Агент операций ZeroClaw (`POST /ops/chat`, C.3).
    pub fn with_ops_chat(mut self, chat: Arc<ChatClient>) -> Self {
        self.ops_chat = Some(chat);
        self
    }

    /// Navigator agent of ZeroClaw (`POST /chat` with `agent: "navigator"`, maps 3c).
    pub fn with_mesh(mut self, mesh: Arc<crate::mesh::MeshApi>) -> Self {
        self.mesh = Some(mesh);
        self
    }

    pub(crate) fn mesh(&self) -> Option<&crate::mesh::MeshApi> {
        self.mesh.as_deref()
    }

    pub fn with_nav_chat(mut self, chat: Arc<ChatClient>) -> Self {
        self.nav_chat = Some(chat);
        self
    }

    /// Route reviewer agent of ZeroClaw (`POST /maps/review`).
    pub fn with_review_chat(mut self, chat: Arc<ChatClient>) -> Self {
        self.review_chat = Some(chat);
        self
    }

    pub fn with_llm(mut self, llm: Arc<crate::llm::Llm>) -> Self {
        self.llm = Some(llm);
        self
    }

    pub fn llm(&self) -> Option<&Arc<crate::llm::Llm>> {
        self.llm.as_ref()
    }

    /// Time limit of `POST /maps/review` (default 120 s).
    pub fn with_review_timeout(mut self, t: std::time::Duration) -> Self {
        self.review_timeout = t;
        self
    }

    pub(crate) fn review_timeout(&self) -> std::time::Duration {
        self.review_timeout
    }

    pub(crate) fn review_chat(&self) -> Option<&Arc<ChatClient>> {
        self.review_chat.as_ref()
    }

    pub fn with_open_ops(mut self, open: bool) -> Self {
        self.open_ops = open;
        self
    }

    pub(crate) fn open_ops(&self) -> bool {
        self.open_ops
    }

    /// Значение cookie сеанса UI: выводится из `ops_token` (переживает перезапуск);
    /// сам токен из него не восстановить.
    fn ui_session(&self) -> String {
        use sha2::{Digest, Sha256};
        match &self.ops_token {
            Some(t) => Sha256::digest(format!("rustmad-ui-session:{t}").as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            None => self.ui_session_fallback.to_string(),
        }
    }

    pub fn with_files(mut self, files: Arc<crate::files::FileStore>) -> Self {
        self.files = Some(files);
        self
    }

    pub fn with_zim(mut self, zim: Arc<crate::zim_api::Zim>) -> Self {
        self.zim = Some(zim);
        self
    }

    pub(crate) fn zim(&self) -> Option<&Arc<crate::zim_api::Zim>> {
        self.zim.as_ref()
    }

    pub(crate) fn files(&self) -> Option<&Arc<crate::files::FileStore>> {
        self.files.as_ref()
    }

    pub fn with_translator(mut self, translator: Arc<crate::translate::Translator>) -> Self {
        self.translator = Some(translator);
        self
    }

    pub(crate) fn translator(&self) -> Option<&Arc<crate::translate::Translator>> {
        self.translator.as_ref()
    }

    pub fn with_curator(mut self, curator: Arc<crate::curate::Curator>) -> Self {
        self.curator = Some(curator);
        self
    }

    pub(crate) fn curator(&self) -> Option<&Arc<crate::curate::Curator>> {
        self.curator.as_ref()
    }

    pub(crate) fn wiki_reader(&self) -> Option<&Arc<WikiReader>> {
        self.wiki_reader.as_ref()
    }

    pub fn with_ingest(mut self, ingest: Arc<IngestService>) -> Self {
        self.ingest = Some(ingest);
        self
    }

    /// Файл конфигурации для `ops.set_setting` (C.1).
    pub fn with_lang(mut self, lang: crate::i18n::Lang) -> Self {
        self.default_lang = lang;
        self
    }

    /// Current language: `ui.lang` from `rustmad.toml` (read each call, so a
    /// confirmed change applies without restart), else the start value.
    pub fn lang(&self) -> crate::i18n::Lang {
        crate::ops::get_settings(self)
            .ok()
            .and_then(|v| v["ui.lang"].as_str().and_then(|s| s.parse().ok()))
            .unwrap_or(self.default_lang)
    }

    pub fn with_config_path(mut self, path: std::path::PathBuf) -> Self {
        self.config_path = Some(Arc::new(path));
        self
    }

    /// Компоненты: реестр из `components.toml` и шина MQTT.
    pub fn with_geo(mut self, g: Arc<crate::geoindex::SharedGeo>) -> Self {
        self.geo = Some(g);
        self
    }

    pub(crate) fn geo(&self) -> Option<&Arc<crate::geoindex::SharedGeo>> {
        self.geo.as_ref()
    }

    pub fn with_index_dir(mut self, dir: std::path::PathBuf) -> Self {
        self.index_dir = Some(Arc::new(dir));
        self
    }

    /// Background tasks: core jobs, component jobs, the index migration.
    pub fn background_tasks(&self) -> Vec<crate::tasks::Task> {
        let now = crate::jobs::unix_now();
        let mut v: Vec<crate::tasks::Task> = self
            .ingest
            .as_ref()
            .map(|i| {
                i.list()
                    .iter()
                    .map(|j| crate::tasks::from_job(j, now))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(c) = &self.components {
            v.extend(c.component_tasks(now));
        }
        if let Some(t) = self
            .index_dir
            .as_ref()
            .and_then(|d| crate::tasks::from_migration(d, now))
        {
            v.push(t);
        }
        crate::tasks::collect(v, now)
    }

    pub fn with_components(mut self, c: Arc<crate::components::bus::Components>) -> Self {
        self.components = Some(c);
        self
    }

    pub(crate) fn components(&self) -> Option<&Arc<crate::components::bus::Components>> {
        self.components.as_ref()
    }

    pub fn with_web(mut self, web: Arc<crate::web::Web>) -> Self {
        self.web = Some(web);
        self
    }

    pub fn web(&self) -> Option<&Arc<crate::web::Web>> {
        self.web.as_ref()
    }

    /// The search index target (`index` — disk, `qdrant`) of the service list.
    pub fn index_target(&self) -> Option<&ServiceTarget> {
        self.services
            .iter()
            .find(|t| t.name == "index" || t.name == "qdrant")
    }

    pub fn with_services(mut self, targets: Vec<ServiceTarget>) -> Self {
        self.services = Arc::new(targets);
        self
    }

    // Доступ для MCP-инструментов (crate::mcp): те же сервисы, что и REST-обработчики.
    pub(crate) fn search(&self) -> &SearchService {
        self.search.as_ref()
    }

    pub(crate) fn library(&self) -> Option<&LibraryService> {
        self.library.as_deref()
    }

    pub(crate) fn ingest(&self) -> Option<&IngestService> {
        self.ingest.as_deref()
    }

    pub(crate) fn pending(&self) -> &crate::ops::PendingStore {
        &self.pending
    }

    pub(crate) fn config_path(&self) -> Option<&std::path::Path> {
        self.config_path.as_deref().map(|p| p.as_path())
    }

    pub(crate) fn themes_dir(&self) -> Option<&std::path::Path> {
        self.themes_dir.as_deref().map(|p| p.as_path())
    }

    pub(crate) async fn service_statuses(&self) -> Vec<crate::services::ServiceStatus> {
        check_all(&self.http, &self.services).await
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .merge(crate::sync_api::routes())
        .route("/", get(crate::ui::search_page))
        .route("/themes", get(themes_list))
        .route("/theme.css", get(theme_css))
        .route("/static/keys.js", get(keys_js))
        .route("/static/reader.js", get(reader_js))
        .route("/static/md.js", get(md_js))
        .route("/static/web-import.js", get(web_import_js))
        .route("/static/chat.js", get(chat_js))
        .route("/static/ops.js", get(ops_js))
        .route("/static/wiki.css", get(wiki_css))
        .route(
            "/static/wiki-bar.js",
            get(|| async {
                (
                    [(
                        header::CONTENT_TYPE,
                        "application/javascript; charset=utf-8",
                    )],
                    crate::ui::wiki_bar_js(),
                )
            }),
        )
        .route("/ui/ops", get(crate::ui::ops_page))
        .route("/ui/index", get(crate::ui::index_page))
        .route("/ui/files", get(crate::ui::index_page))
        .route("/ui/settings", get(crate::ui::settings_page))
        .route("/ui/library", get(crate::ui::library_page))
        .route("/ui/status", get(crate::ui::status_page))
        .route("/ui/catalog", get(crate::ui::catalog_page))
        .route(
            "/ops/upload",
            post(ops_upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/ops/files", get(ops_files))
        .route("/ops/files/events", get(ops_files_events))
        .route("/ops/files/{name}/index", post(ops_file_index))
        .route("/ops/files/{name}", axum::routing::delete(ops_file_delete))
        .route(
            "/ops/zim/sources",
            get(crate::zim_api::sources).post(crate::zim_api::add_source),
        )
        .route(
            "/ops/zim/sources/{id}",
            axum::routing::delete(crate::zim_api::remove_source),
        )
        .route("/ops/zim/catalog", get(crate::zim_api::catalog))
        .route("/ops/zim/download", post(crate::zim_api::download))
        .route("/ops/zim/queue", get(crate::zim_api::queue))
        .route("/ops/zim/cancel", post(crate::zim_api::cancel))
        .route("/ops/services", get(services))
        .route("/ops/chat", post(ops_chat))
        .route("/ops/pending", get(ops_pending))
        .route("/ops/pending/{id}/confirm", post(ops_confirm))
        .route("/ops/pending/{id}/cancel", post(ops_cancel))
        .route("/ops/jobs", get(ops_jobs))
        .route("/ops/geo/index", post(ops_geo_index))
        .route("/geo/near", get(geo_near))
        .route("/geo/along", post(geo_along))
        .route("/ops/jobs/{id}", get(ingest_status))
        .route("/chat", post(chat))
        .route("/maps/review", post(crate::review::http_review))
        .route("/web/summary", get(web_summary))
        .route("/ops/web/import", post(ops_web_import))
        .route("/ops/web/import/{id}", get(ops_web_import_status))
        .route("/search", get(search))
        .route("/mesh/search", get(crate::mesh::search))
        .route("/mesh/ask", post(crate::mesh::ask))
        .route("/mcp", post(crate::mcp::handle))
        .route("/mcp/ops", post(crate::mcp::handle_ops))
        .route("/mcp/public", post(crate::mcp::handle_public))
        .route("/ops/index", post(ops_index))
        .route("/ops/reindex", post(ops_reindex))
        .route("/ops/settings", get(ops_settings_get).post(ops_settings))
        .route("/services", get(services))
        .route("/ingest", post(start_ingest))
        .route("/ingest/{id}", get(ingest_status))
        .route("/library", get(library_list))
        .route("/library/{book}", get(library_book))
        .route("/library/{book}/", get(library_book))
        .route("/library/{book}/{*path}", get(library_article))
        .route("/reader", get(reader_article))
        .route("/reader/wiki", get(reader_wiki))
        .route("/reader/translation", get(reader_translation))
        .route("/reader/file", get(reader_file))
        .route(
            "/wiki",
            get(|| async { axum::response::Redirect::permanent("/wiki/") }),
        )
        .route("/wiki/", any(wiki_proxy))
        .route("/wiki/{*path}", any(wiki_proxy))
        .merge(crate::components::proxy::routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            migration_guard,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), require_token))
        .layer(middleware::from_fn_with_state(state.clone(), localize))
        .layer(middleware::from_fn(revalidate_static))
        .with_state(state)
}

/// Запись в индекс во время переезда: индексация, удаление файлов и импорт
/// из сети. Поиск и загрузка файлов работают.
fn is_index_write(method: &axum::http::Method, path: &str) -> bool {
    use axum::http::Method;
    let files_item = path
        .strip_prefix("/ops/files/")
        .is_some_and(|rest| !rest.is_empty() && rest != "events");
    match *method {
        Method::POST => {
            matches!(
                path,
                "/ingest" | "/ops/index" | "/ops/reindex" | "/ops/web/import"
            ) || (files_item && path.ends_with("/index"))
        }
        Method::DELETE => files_item,
        _ => false,
    }
}

/// Идёт переезд индекса — запись отвечает 503 «идёт переезд индекса».
async fn migration_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if state.search().store().is_migrating() && is_index_write(req.method(), req.uri().path()) {
        return error(StatusCode::SERVICE_UNAVAILABLE, "@@srv.t017@@");
    }
    next.run(req).await
}

/// Largest page or script that gets its `@@key@@` markers replaced.
const LOCALIZE_MAX: usize = 32 * 1024 * 1024;

/// Replaces language markers in HTML pages and scripts (`crate::i18n`).
async fn localize(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    let ct = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let esc = if ct.starts_with("text/html") {
        crate::i18n::Esc::Html
    } else if ct.starts_with("application/javascript") {
        crate::i18n::Esc::Js
    } else if ct.starts_with("application/json") {
        crate::i18n::Esc::Json
    } else {
        return res;
    };
    let small = res
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok())
        .is_none_or(|n| n <= LOCALIZE_MAX);
    if !small {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, LOCALIZE_MAX).await else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "response too large");
    };
    let text = match std::str::from_utf8(&bytes) {
        Ok(t) if t.contains("@@") => crate::i18n::localize(state.lang(), t, esc),
        _ => return Response::from_parts(parts, axum::body::Body::from(bytes)),
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(text))
}

/// Cookie сеанса UI (открытый режим операций).
const UI_SESSION_COOKIE: &str = "rustmad_ui";

/// Скрипты и тема встроены в бинарь и меняются с деплоем: браузер проверяет
/// свежесть при каждой загрузке (`no-cache`), а не держит старую копию.
async fn revalidate_static(req: Request, next: Next) -> Response {
    let is_static = {
        let p = req.uri().path();
        p.starts_with("/static/") || p == "/theme.css"
    };
    let mut res = next.run(req).await;
    if is_static {
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-cache"),
        );
    }
    res
}

/// Если токен задан — нужен `Authorization: Bearer <token>`, иначе 401.
/// Без токена — проверка `Host` (защита от DNS rebinding), иначе 403.
async fn require_token(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if is_cross_origin_write(&req) {
        return error(StatusCode::FORBIDDEN, "cross-origin request rejected");
    }
    // Mesh BBS component: its own token, only on `/mesh/*`; no mesh config — 404.
    if req.uri().path().starts_with("/mesh/") {
        let Some(mesh) = state.mesh() else {
            return error(StatusCode::NOT_FOUND, "not found");
        };
        if !constant_time_eq(bearer(&req).as_bytes(), mesh.token().as_bytes()) {
            return error(StatusCode::UNAUTHORIZED, "unauthorized");
        }
        return next.run(req).await;
    }
    // Sync component: its own token, only on `/ops/sync/*`; the ops token and the UI
    // session do not open it, and it opens nothing else.
    if req.uri().path().starts_with("/ops/sync/") {
        let Some(expected) = &state.sync_ops_token else {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "sync is disabled (no sync_ops_token)",
            );
        };
        if !constant_time_eq(bearer(&req).as_bytes(), expected.as_bytes()) {
            return error(StatusCode::UNAUTHORIZED, "unauthorized");
        }
        return next.run(req).await;
    }
    // Операции — только по своему токену; токен API их не открывает.
    // `/mcp/ops` (агент предлагает) и `/ops/*` (человек подтверждает) — разные токены:
    // токен агента не подтверждает его же предложения.
    if is_ops_path(req.uri().path()) {
        // Открытый режим: операции UI без токена (запрос с чужого Origin уже отклонён выше);
        // защита от DNS rebinding — проверка Host. MCP агента — всегда по токену.
        if state.open_ops && req.uri().path() != "/mcp/ops" {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !host_allowed(host, &state.allowed_hosts) {
                return error(StatusCode::FORBIDDEN, "host not allowed");
            }
            // Cookie сеанса UI выдаёт страница rustmad: агент (MCP) и чужие сайты её не имеют.
            // Так агент не подтвердит своё же предложение и без токенов в UI.
            let got = cookie_value(req.headers(), UI_SESSION_COOKIE).unwrap_or_default();
            let by_token = state
                .ops_token
                .as_ref()
                .is_some_and(|t| constant_time_eq(bearer(&req).as_bytes(), t.as_bytes()));
            if !by_token && !constant_time_eq(got.as_bytes(), state.ui_session().as_bytes()) {
                return error(
                    StatusCode::UNAUTHORIZED,
                    "open the rustmad page in the browser first",
                );
            }
            return next.run(req).await;
        }
        let (token, name) = if req.uri().path() == "/mcp/ops" {
            (&state.agent_ops_token, "agent_ops_token")
        } else {
            (&state.ops_token, "ops_token")
        };
        let Some(expected) = token else {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                &format!("operations are disabled (no {name})"),
            );
        };
        if !constant_time_eq(bearer(&req).as_bytes(), expected.as_bytes()) {
            return error(StatusCode::UNAUTHORIZED, "unauthorized");
        }
        return next.run(req).await;
    }
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // Оболочка UI публична по умолчанию: без токена, но с защитой от DNS rebinding.
    // Токен защищает остальные сервисы (API, MCP, индексация, запись в вики).
    if is_public_ui(req.uri().path(), req.method()) || is_public_chat(&req) {
        if !host_allowed(host, &state.allowed_hosts) {
            return error(StatusCode::FORBIDDEN, "host not allowed");
        }
        // Страница UI в открытом режиме выдаёт браузеру cookie сеанса для `/ops/*`.
        let is_page = {
            let p = req.uri().path();
            p == "/" || p.starts_with("/ui/") || is_component_page(p)
        };
        let mut res = next.run(req).await;
        if state.open_ops && is_page {
            let cookie = format!(
                "{UI_SESSION_COOKIE}={}; Path=/; HttpOnly; SameSite=Strict",
                state.ui_session()
            );
            if let Ok(v) = axum::http::HeaderValue::from_str(&cookie) {
                res.headers_mut().append(header::SET_COOKIE, v);
            }
        }
        return res;
    }
    if state.api_token.is_none() && !host_allowed(host, &state.allowed_hosts) {
        return error(StatusCode::FORBIDDEN, "host not allowed");
    }
    if let Some(expected) = &state.api_token {
        if !constant_time_eq(bearer(&req).as_bytes(), expected.as_bytes()) {
            return error(StatusCode::UNAUTHORIZED, "unauthorized");
        }
    }
    next.run(req).await
}

/// Маршруты операций C.1 и `api`/`events` компонентов (спека компонентов §8.1).
fn is_ops_path(path: &str) -> bool {
    path == "/mcp/ops"
        || path.starts_with("/ops/")
        || path == "/maps/review"
        || is_component_ops(path)
}

/// Страница компонента (не static/public): выдаёт cookie сеанса, как страницы UI.
fn is_component_page(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/c/") else {
        return false;
    };
    let sub = rest.split('/').nth(1).unwrap_or("");
    !matches!(sub, "static" | "public" | "api" | "events")
}

/// `/c/<id>/api/…` и `/c/<id>/events`: доступ как у `/ops/*`. Сегмент сравнивается
/// приведённым (`proxy::segment_name`): `%61pi`, `API`, `api;x`, `api.` — тоже под проверкой.
fn is_component_ops(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/c/") else {
        return false;
    };
    let sub = rest.split('/').nth(1).unwrap_or("");
    let sub = crate::components::proxy::segment_name(sub);
    sub == "api" || sub == "events"
}

/// Значение `Authorization: Bearer <token>`; нет — пустая строка.
fn bearer(req: &Request) -> &str {
    req.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
}

/// Запрос, меняющий данные, из браузера с другого origin (CSRF через HTML-форму).
/// Браузер всегда шлёт `Origin` для таких запросов; клиенты без браузера его не шлют.
fn is_cross_origin_write(req: &Request) -> bool {
    use axum::http::Method;
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    let Some(origin) = req.headers().get(header::ORIGIN) else {
        return false;
    };
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let origin_authority = origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://"))
        .map(|(_, rest)| rest.trim_end_matches('/'));
    match origin_authority {
        Some(a) => !a.eq_ignore_ascii_case(host),
        None => true, // `null` и мусор
    }
}

/// Публичные маршруты (только чтение, GET/HEAD): открыты без токена.
/// Оболочка UI, статика, тема + чтение библиотеки и вики (публичный справочник).
/// Запись в вики (не-GET `/wiki`) и API (`/search`, `/mcp`, `/ingest`) остаются под токеном.
fn is_public_ui(path: &str, method: &axum::http::Method) -> bool {
    use axum::http::Method;
    if !matches!(*method, Method::GET | Method::HEAD) {
        return false;
    }
    path == "/"
        || path == "/themes"
        || path == "/theme.css"
        || path.starts_with("/static/")
        || path == "/ui/ops"
        || path == "/ui/catalog"
        || path == "/ui/settings"
        || path == "/ui/index"
        || path == "/ui/files"
        || path == "/ui/library"
        || path == "/ui/status"
        || path == "/library"
        || path.starts_with("/library/")
        || path == "/reader"
        || path == "/reader/wiki"
        || path == "/reader/translation"
        || path == "/reader/file"
        // Articles near a point (library reading).
        || path == "/geo/near"
        // Сводка страницы из сети для окна импорта (чтение; запись — `/ops/web/import`).
        || path == "/web/summary"
        || path == "/wiki"
        || path.starts_with("/wiki/")
        // Страницы, static и public компонентов; api/events отобраны раньше (`is_ops_path`).
        || path.starts_with("/c/")
}

/// Чат публичен, как поиск в UI: агент `assistant` видит только инструменты чтения.
/// Защита — проверка Origin (выше), Host, длина сообщения и лимит шлюза.
fn is_public_chat(req: &Request) -> bool {
    *req.method() == axum::http::Method::POST
        && (req.uri().path() == "/chat" || req.uri().path() == "/geo/along")
}

/// Имя хоста без порта, в нижнем регистре: `localhost`, `127.0.0.1`, `[::1]`, а также `allowed`.
fn host_allowed(host: &str, allowed: &[String]) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let name = if host.starts_with('[') {
        // IPv6: `[addr]` или `[addr]:port`.
        match host.find(']') {
            Some(end) => &host[..=end],
            None => return false,
        }
    } else {
        host.split(':').next().unwrap_or("")
    };
    if name.is_empty() {
        return false;
    }
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
        || allowed.iter().any(|a| a.eq_ignore_ascii_case(name))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn services(State(state): State<AppState>) -> Response {
    let mut statuses = check_all(&state.http, &state.services).await;
    if let Some(z) = crate::llm::zeroclaw_status(&state).await {
        statuses.push(z);
    }
    Json(json!({ "services": statuses })).into_response()
}

/// Все параметры — строки: ошибки разбора отдаём JSON-ом, а не текстом axum.
#[derive(Deserialize)]
struct SearchParams {
    q: Option<String>,
    top_k: Option<String>,
    collection: Option<String>,
    /// `all` (default) or `public`.
    scope: Option<String>,
}

/// Ответ сериализуется напрямую (не через `json!`), чтобы `f32` не расширялся до `f64`.
#[derive(Serialize)]
struct SearchResponse {
    hits: Vec<SearchHit>,
}

async fn search(State(state): State<AppState>, Query(p): Query<SearchParams>) -> Response {
    let top_k = match p.top_k.as_deref().map(str::parse::<u64>) {
        None => DEFAULT_TOP_K,
        Some(Ok(k)) => k,
        Some(Err(_)) => return error(StatusCode::BAD_REQUEST, "top_k must be an integer"),
    };
    let collection = p.collection.as_deref().unwrap_or(DEFAULT_COLLECTION);
    let q = p.q.unwrap_or_default();
    let scope = match p.scope.as_deref().map(str::parse::<crate::search::Scope>) {
        None => crate::search::Scope::All,
        Some(Ok(s)) => s,
        Some(Err(e)) => return error(StatusCode::BAD_REQUEST, &e.to_string()),
    };

    match state
        .search
        .search_scoped(&q, top_k, collection, scope)
        .await
    {
        Ok(hits) => Json(SearchResponse { hits }).into_response(),
        Err(e) => match &e {
            SearchError::InvalidParams(_) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            SearchError::CollectionNotFound(_) => error(StatusCode::NOT_FOUND, &e.to_string()),
            // Детали апстрима (URL, тело ответа) — только в лог сервера.
            SearchError::Embed(_) => {
                eprintln!("rustmad-core: /search: {e}");
                error(StatusCode::BAD_GATEWAY, "embedding provider unavailable")
            }
            SearchError::Qdrant(_) => {
                eprintln!("rustmad-core: /search: {e}");
                error(StatusCode::BAD_GATEWAY, "vector store unavailable")
            }
        },
    }
}

/// Ответ операции C.1: успех — `ok_status`, ошибка — JSON `{error}` со статусом операции.
fn ops_response(
    r: Result<serde_json::Value, crate::ops::OpsError>,
    ok_status: StatusCode,
) -> Response {
    match r {
        Ok(v) => (ok_status, Json(v)).into_response(),
        Err(e) => error(
            StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            &e.message,
        ),
    }
}

async fn ops_index(
    State(state): State<AppState>,
    body: Option<Json<crate::ops::IndexRequest>>,
) -> Response {
    let req = body.map(|Json(r)| r).unwrap_or_default();
    ops_response(crate::ops::index(&state, &req), StatusCode::ACCEPTED)
}

async fn ops_pending(State(state): State<AppState>) -> Response {
    Json(crate::ops::pending_list(&state)).into_response()
}

/// Подтверждение человеком действия агента. Индексация — 202, настройка — 200.
async fn ops_confirm(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match crate::ops::confirm(&state, &id).await {
        Ok(v) => {
            let status = if v.get("job_id").is_some() {
                StatusCode::ACCEPTED
            } else {
                StatusCode::OK
            };
            (status, Json(v)).into_response()
        }
        Err(e) => ops_response(Err(e), StatusCode::OK),
    }
}

async fn ops_cancel(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    ops_response(crate::ops::cancel(&state, &id), StatusCode::OK)
}

#[derive(Deserialize, Default)]
struct ReindexRequest {
    collection: Option<String>,
}

async fn ops_reindex(
    State(state): State<AppState>,
    body: Option<Json<ReindexRequest>>,
) -> Response {
    let req = body.map(|Json(r)| r).unwrap_or_default();
    ops_response(
        crate::ops::reindex(&state, req.collection.as_deref()),
        StatusCode::ACCEPTED,
    )
}

#[derive(Deserialize)]
struct SettingRequest {
    key: String,
    value: String,
}

#[derive(Deserialize)]
struct UploadQuery {
    name: Option<String>,
}

/// `POST /ops/upload?name=` — тело запроса целиком файл (v3 G.1).
async fn ops_upload(
    State(state): State<AppState>,
    Query(q): Query<UploadQuery>,
    body: axum::body::Body,
) -> Response {
    use crate::files::FileError;
    let Some(store) = state.files() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "uploads are not configured",
        );
    };
    let name = q.name.unwrap_or_default();
    match store.receive(&name, body).await {
        Ok(entry) => (StatusCode::CREATED, Json(entry)).into_response(),
        Err(e) => {
            let code = match e {
                FileError::BadName => StatusCode::BAD_REQUEST,
                FileError::BadType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
                FileError::Exists | FileError::Busy => StatusCode::CONFLICT,
                FileError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                FileError::Aborted => StatusCode::BAD_REQUEST,
                FileError::NotFound => StatusCode::NOT_FOUND,
                FileError::Io(ref m) => {
                    eprintln!("rustmad-core: upload {name:?}: {m}");
                    return error(StatusCode::INTERNAL_SERVER_ERROR, "cannot store file");
                }
            };
            error(code, &e.to_string())
        }
    }
}

#[derive(Deserialize)]
struct IndexQuery {
    /// `1` — с нуля: офсет продолжения сброшен, полный проход чистит старые версии.
    #[serde(default)]
    from_start: Option<String>,
}

/// `POST /ops/files/{name}/index[?from_start=1]` — человек запускает индексацию файла (v3 G.3).
async fn ops_file_index(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(q): Query<IndexQuery>,
) -> Response {
    if state.files().is_none_or(|f| f.get(&name).is_none()) {
        return error(StatusCode::NOT_FOUND, "file not found");
    }
    let from_start = q
        .from_start
        .as_deref()
        .is_some_and(|v| v == "1" || v == "true");
    match crate::autoindex::start(&state, &name, from_start) {
        Ok(id) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "job_id": id })),
        )
            .into_response(),
        Err(StartError::Busy) => error(StatusCode::CONFLICT, "another job is running"),
        Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

/// `DELETE /ops/files/{name}` — человек удаляет файл и его фрагменты из индекса.
/// Удаление идёт в фоне: ответ 202, ход виден в списке файлов.
async fn ops_file_delete(State(state): State<AppState>, Path(name): Path<String>) -> Response {
    let Some(files) = state.files().cloned() else {
        return error(StatusCode::NOT_FOUND, "file not found");
    };
    if files.get(&name).is_none() {
        return error(StatusCode::NOT_FOUND, "file not found");
    }
    let Some(ingest) = state.ingest() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "ingest is not configured");
    };
    match ingest.delete_file(files, &name, crate::search::DEFAULT_COLLECTION) {
        Ok(()) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "deleting": name })),
        )
            .into_response(),
        Err(StartError::Busy) => error(StatusCode::CONFLICT, "file is being indexed or deleted"),
        Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

/// Снимок для страницы «Файлы»: файлы и статус их задач индексации.
fn files_snapshot(state: &AppState) -> serde_json::Value {
    let files = state
        .files()
        .and_then(|f| f.list().ok())
        .unwrap_or_default();
    let mut jobs = serde_json::Map::new();
    if let Some(ingest) = state.ingest() {
        for job in files.iter().filter_map(|f| f.job.as_deref()) {
            if let Some(s) = ingest.status(job) {
                jobs.insert(job.to_string(), serde_json::to_value(s).unwrap_or_default());
            }
        }
    }
    serde_json::json!({ "files": files, "jobs": jobs })
}

/// Как часто проверять изменения для потока событий.
const EVENTS_TICK: std::time::Duration = std::time::Duration::from_secs(1);

/// `GET /ops/files/events` — Server-Sent Events: снимок сразу, затем — только при изменении.
/// Страница обновляет таблицу на месте, без опроса и перерисовки.
async fn ops_files_events(State(state): State<AppState>) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    if state.files().is_none() {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "uploads are not configured",
        );
    }
    let stream = futures_util::stream::unfold((state, None::<String>), |(st, last)| async move {
        let mut wait = last.is_some();
        loop {
            if wait {
                tokio::time::sleep(EVENTS_TICK).await;
            }
            wait = true;
            let text = crate::i18n::localize(
                st.lang(),
                &files_snapshot(&st).to_string(),
                crate::i18n::Esc::Json,
            );
            if last.as_deref() != Some(text.as_str()) {
                let ev = Event::default().data(text.clone());
                return Some((Ok::<_, std::convert::Infallible>(ev), (st, Some(text))));
            }
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// `GET /ops/files` — список файлов библиотеки и их состояние.
async fn ops_files(State(state): State<AppState>) -> Response {
    let Some(store) = state.files() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "uploads are not configured",
        );
    };
    match store.list() {
        Ok(files) => Json(serde_json::json!({ "files": files })).into_response(),
        Err(e) => {
            eprintln!("rustmad-core: files list: {e}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read files manifest",
            )
        }
    }
}

async fn ops_settings_get(State(state): State<AppState>) -> Response {
    ops_response(crate::ops::get_settings(&state), StatusCode::OK)
}

async fn ops_settings(
    State(state): State<AppState>,
    body: Option<Json<SettingRequest>>,
) -> Response {
    let Some(Json(req)) = body else {
        return error(StatusCode::BAD_REQUEST, "body must be JSON {key, value}");
    };
    ops_response(
        crate::ops::apply_setting(&state, &req.key, &req.value).await,
        StatusCode::OK,
    )
}

#[derive(Deserialize)]
struct IngestRequest {
    path: String,
    collection: String,
    #[serde(default)]
    offset: usize,
}

async fn start_ingest(
    State(state): State<AppState>,
    body: Option<Json<IngestRequest>>,
) -> Response {
    let Some(ingest) = &state.ingest else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "ingest is not configured");
    };
    let Some(Json(req)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "body must be JSON {path, collection, offset?}",
        );
    };
    match ingest.start(&req.path, &req.collection, req.offset) {
        Ok(id) => (StatusCode::ACCEPTED, Json(json!({ "job_id": id }))).into_response(),
        Err(e @ StartError::Invalid(_)) => error(StatusCode::BAD_REQUEST, &e.to_string()),
        Err(e @ StartError::Busy) => error(StatusCode::CONFLICT, &e.to_string()),
    }
}

fn geo_hits(hits: Vec<crate::geoindex::GeoHit>) -> Json<serde_json::Value> {
    let v: Vec<serde_json::Value> = hits
        .into_iter()
        .map(|h| {
            let mut j = serde_json::json!(h);
            j["reader"] = crate::geoindex::reader_link(&h.book, &h.path).into();
            j
        })
        .collect();
    Json(serde_json::Value::Array(v))
}

async fn geo_near(
    State(state): State<AppState>,
    Query(q): Query<std::collections::BTreeMap<String, String>>,
) -> Response {
    let Some(geo) = state.geo() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "geo index is not configured",
        );
    };
    let num = |k: &str| {
        q.get(k)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
    };
    let (Some(lat), Some(lon)) = (num("lat"), num("lon")) else {
        return error(StatusCode::BAD_REQUEST, "lat and lon are required");
    };
    let radius = num("radius_km").unwrap_or(10.0).clamp(0.1, 100.0) * 1000.0;
    let limit = num("limit").unwrap_or(20.0).clamp(1.0, 100.0) as usize;
    geo_hits(geo.get().near(lat, lon, radius, limit)).into_response()
}

#[derive(serde::Deserialize)]
struct AlongReq {
    line: Vec<[f64; 2]>,
    #[serde(default = "default_along_radius")]
    radius_m: f64,
    #[serde(default = "default_along_limit")]
    limit: usize,
}

fn default_along_radius() -> f64 {
    3_000.0
}

fn default_along_limit() -> usize {
    100
}

async fn geo_along(
    State(state): State<AppState>,
    body: Result<Json<AlongReq>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(geo) = state.geo().cloned() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "geo index is not configured",
        );
    };
    let Ok(Json(r)) = body else {
        return error(StatusCode::BAD_REQUEST, "line, radius_m");
    };
    let limit = r.limit.clamp(1, 500);
    let res =
        tokio::task::spawn_blocking(move || geo.get().along(&r.line, r.radius_m, limit)).await;
    match res {
        Ok(Ok(hits)) => geo_hits(hits).into_response(),
        Ok(Err(e)) => error(StatusCode::BAD_REQUEST, &e),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "geo query failed"),
    }
}

/// Start the geo index job over the library (operations access).
async fn ops_geo_index(State(state): State<AppState>) -> Response {
    let (Some(ingest), Some(geo)) = (state.ingest.clone(), state.geo().cloned()) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "library is not configured");
    };
    let lib = ingest.library_dir().to_path_buf();
    let started = ingest.start_task("geo", "library", move |progress| async move {
        let g = geo.clone();
        let res = tokio::task::spawn_blocking(move || {
            let report = |i: usize, n: usize| {
                progress.set(&crate::ingest::IngestProgress {
                    articles_done: i,
                    articles_total: n,
                    ..Default::default()
                })
            };
            crate::geoindex::build_library(&lib, g.dir(), &report)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        geo.reload();
        match res {
            Ok(n) => Ok(crate::ingest::IngestProgress {
                articles_done: n,
                articles_total: n,
                ..Default::default()
            }),
            Err(e) => Err(crate::ingest::IngestError {
                resume_offset: 0,
                progress: Default::default(),
                cause: crate::ingest::IngestCause::Task(e),
            }),
        }
    });
    match started {
        Ok(id) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "job_id": id })),
        )
            .into_response(),
        Err(e) => error(StatusCode::CONFLICT, &e.to_string()),
    }
}

async fn ops_jobs(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "jobs": state.background_tasks() }))
}

async fn ingest_status(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.ingest.as_ref().and_then(|i| i.status(&id)) {
        Some(job) => Json(job).into_response(),
        None => error(StatusCode::NOT_FOUND, "job not found"),
    }
}

fn library_not_configured() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "library (kiwix) is not configured",
    )
}

async fn library_list(State(state): State<AppState>) -> Response {
    let Some(library) = state.library.as_deref() else {
        return library_not_configured();
    };
    match library.list().await {
        Ok(books) => Json(json!({ "books": books })).into_response(),
        Err(e) => {
            eprintln!("rustmad-core: /library: {e}");
            error(StatusCode::BAD_GATEWAY, "library (kiwix) unavailable")
        }
    }
}

async fn library_book(state: State<AppState>, Path(book): Path<String>) -> Response {
    library_redirect(&state, &book, "")
}

async fn library_article(
    state: State<AppState>,
    Path((book, path)): Path<(String, String)>,
) -> Response {
    library_redirect(&state, &book, &path)
}

/// Переход к статье в Kiwix (302). Имя книги и путь проверяются, сегменты кодируются заново.
fn library_redirect(state: &AppState, book: &str, path: &str) -> Response {
    let Some(library) = state.library.as_deref() else {
        return library_not_configured();
    };
    match library.content_url(book, path) {
        Ok(url) => (StatusCode::FOUND, [(header::LOCATION, url)]).into_response(),
        Err(e @ LibraryError::InvalidPath(_)) => error(StatusCode::BAD_REQUEST, &e.to_string()),
        Err(e) => {
            eprintln!("rustmad-core: /library: {e}");
            error(StatusCode::BAD_GATEWAY, "library (kiwix) unavailable")
        }
    }
}

#[derive(Deserialize)]
struct ReaderParams {
    book: Option<String>,
    path: Option<String>,
}

/// `GET /reader?book=&path=` — чистая статья из Kiwix фрагментом HTML (для модалки).
async fn reader_article(state: State<AppState>, Query(p): Query<ReaderParams>) -> Response {
    let Some(library) = state.library.as_deref() else {
        return library_not_configured();
    };
    let (Some(book), Some(path)) = (p.book.as_deref(), p.path.as_deref()) else {
        return error(StatusCode::BAD_REQUEST, "book and path are required");
    };
    if path.is_empty() {
        return error(StatusCode::BAD_REQUEST, "book and path are required");
    }
    if let Err(e) = crate::library::api_path(book, path) {
        return error(StatusCode::BAD_REQUEST, &e.to_string());
    }
    match library.article_following_stubs(book, path).await {
        Ok((html, final_path)) => {
            let original = match crate::library::api_path(book, &final_path) {
                Ok(o) => o,
                Err(e) => return error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
            // Разбор HTML — работа CPU; большие статьи не блокируют рантайм.
            let fragment = tokio::task::spawn_blocking(move || {
                crate::reader::article_fragment(&html, &original)
            })
            .await;
            match fragment {
                Ok(f) => html_fragment(f),
                Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "internal error"),
            }
        }
        Err(LibraryError::NotFound) => error(StatusCode::NOT_FOUND, "article not found"),
        Err(e @ LibraryError::InvalidPath(_)) => error(StatusCode::BAD_REQUEST, &e.to_string()),
        Err(e) => {
            eprintln!("rustmad-core: /reader: {e}");
            error(StatusCode::BAD_GATEWAY, "library (kiwix) unavailable")
        }
    }
}

/// Sausagewiki подключает только внешние скрипты из `_assets` и отключает сырой HTML.
const WIKI_CSP: &str = "default-src 'self'; script-src 'self'; object-src 'none'; \
    base-uri 'none'; frame-ancestors 'none'; form-action 'self'";

/// Прокси `/wiki/*` → Sausagewiki. Путь и запрос пересылаются в исходной кодировке.
async fn wiki_proxy(
    State(state): State<AppState>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some(wiki) = state.wiki.as_deref() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "wiki (sausagewiki) is not configured",
        );
    };
    let path = uri.path().strip_prefix("/wiki").unwrap_or("/");
    match wiki
        .forward(method, path, uri.query(), &headers, body)
        .await
    {
        Ok(mut r) => {
            // Страницы вики отдаются с origin API: без inline-скриптов и угадывания типа.
            r.headers.insert(
                header::CONTENT_SECURITY_POLICY,
                axum::http::HeaderValue::from_static(WIKI_CSP),
            );
            r.headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                axum::http::HeaderValue::from_static("nosniff"),
            );
            (r.status, r.headers, r.body).into_response()
        }
        Err(e @ WikiError::Method(_)) => error(StatusCode::METHOD_NOT_ALLOWED, &e.to_string()),
        Err(e @ WikiError::InvalidPath(_)) => error(StatusCode::BAD_REQUEST, &e.to_string()),
        Err(WikiError::NotFound) => error(StatusCode::NOT_FOUND, "wiki page not found"),
        Err(e @ (WikiError::Unavailable { .. } | WikiError::Unexpected(_))) => {
            eprintln!("rustmad-core: /wiki: {e}");
            error(StatusCode::BAD_GATEWAY, "wiki (sausagewiki) unavailable")
        }
    }
}

#[derive(Deserialize)]
struct ReaderWikiParams {
    page: Option<String>,
}

/// `GET /reader/wiki?page=` — отрисованная статья вики фрагментом HTML (для модалки).
/// Курированная страница (D.2): читалка теряет ссылки разметки, поэтому источники
/// добавляются из манифеста — ссылки на статьи ZIM в читалке.
fn with_curated_refs(state: &AppState, slug: &str, fragment: String) -> String {
    let refs = state
        .curator()
        .and_then(|c| c.manifest().ok())
        .and_then(|m| {
            m.topics
                .into_iter()
                .find(|t| t.slug == slug && t.status == crate::curate::Status::Done)
        })
        .map(|t| t.refs)
        .unwrap_or_default();
    if refs.is_empty() {
        return fragment;
    }
    let nav = format!(
        "<nav class=\"reader-refs\"><h2>@@srv.t032@@</h2>{}</nav>\n",
        crate::ui::refs_list(&refs)
    );
    match fragment.rfind("</article>") {
        Some(i) => format!("{}{nav}{}", &fragment[..i], &fragment[i..]),
        None => fragment + &nav,
    }
}

async fn reader_wiki(state: State<AppState>, Query(p): Query<ReaderWikiParams>) -> Response {
    let Some(reader) = state.wiki_reader.as_deref() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "wiki (sausagewiki) is not configured",
        );
    };
    let slug = p.page.unwrap_or_default();
    if !crate::wiki::is_page_slug(&slug) {
        return error(StatusCode::BAD_REQUEST, "invalid wiki page");
    }
    match reader.page(&slug).await {
        Ok(article) => {
            let original = format!(
                "/wiki/{}",
                percent_encoding::utf8_percent_encode(&slug, crate::library::SEGMENT)
            );
            let fragment = tokio::task::spawn_blocking(move || {
                let blocks = crate::zim_reader::html_to_blocks(&article.html);
                let title = (!article.title.is_empty()).then_some(article.title.as_str());
                crate::reader::render_fragment(title, &blocks, &original)
            })
            .await;
            match fragment {
                Ok(f) => html_fragment(with_curated_refs(&state, &slug, f)),
                Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "internal error"),
            }
        }
        Err(e @ WikiError::InvalidPath(_)) => error(StatusCode::BAD_REQUEST, &e.to_string()),
        Err(WikiError::NotFound) => error(StatusCode::NOT_FOUND, "wiki page not found"),
        Err(e) => {
            eprintln!("rustmad-core: /reader/wiki: {e}");
            error(StatusCode::BAD_GATEWAY, "wiki (sausagewiki) unavailable")
        }
    }
}

#[derive(Deserialize)]
struct ReaderTranslationParams {
    lang: Option<String>,
    key: Option<String>,
}

/// Перевод из кэша (E.1) во фрагменте читалки: язык, пометка и ссылка на оригинал.
async fn reader_translation(
    state: State<AppState>,
    Query(p): Query<ReaderTranslationParams>,
) -> Response {
    let Some(tr) = state.translator() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "translation is not configured",
        );
    };
    let (lang, key) = (p.lang.unwrap_or_default(), p.key.unwrap_or_default());
    if !crate::translate::is_lang_code(&lang) || !crate::translate::is_key(&key) {
        return error(StatusCode::BAD_REQUEST, "invalid translation reference");
    }
    match tr.cached(&lang, &key) {
        Some(t) => html_fragment(crate::reader::render_translation(&t)),
        None => error(StatusCode::NOT_FOUND, "translation not found"),
    }
}

#[derive(Deserialize)]
struct ReaderFileParams {
    name: Option<String>,
}

/// Предел размера документа для читалки: 50 МиБ.
const READER_MAX_BYTES: u64 = 50 * 1024 * 1024;

/// Загруженный документ в читалке (v3 G.2). Текст извлекается из файла заново.
async fn reader_file(state: State<AppState>, Query(p): Query<ReaderFileParams>) -> Response {
    let Some(store) = state.files().cloned() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "uploads are not configured",
        );
    };
    let name = p.name.unwrap_or_default();
    if !crate::files::is_upload_name(&name) {
        return error(StatusCode::BAD_REQUEST, "invalid file name");
    }
    // Публично читается только проиндексированный документ (как остальная библиотека).
    let Some(entry) = store
        .get(&name)
        .filter(|e| e.state == crate::files::FileState::Indexed)
    else {
        return error(StatusCode::NOT_FOUND, "file not found");
    };
    // Текст извлекается при каждом запросе: большой файл — не в читалке (защита от нагрузки).
    // У аудио и видео читается сохранённая расшифровка — размер медиафайла не важен.
    let is_media = matches!(
        entry.kind,
        crate::files::FileKind::Audio | crate::files::FileKind::Video
    );
    if !is_media && entry.size > READER_MAX_BYTES {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file is too large for the reader",
        );
    }
    let path = store.dir().join(&name);
    let transcript = store.transcript_path(&name);
    let doc = tokio::task::spawn_blocking(move || match entry.kind {
        // Аудио и видео: сохранённая расшифровка; заголовок — имя без расширения.
        crate::files::FileKind::Audio | crate::files::FileKind::Video => {
            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::fs::read_to_string(&transcript)
                .map(|text| (title, text))
                .map_err(|e| crate::docs::DocError::Read(e.to_string()))
        }
        kind => crate::docs::doc_text(&path, kind),
    })
    .await;
    match doc {
        Ok(Ok((title, text))) => html_fragment(crate::reader::render_document(&title, &text)),
        Ok(Err(e)) => error(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "internal error"),
    }
}

/// Фрагмент HTML читалки: тип и `nosniff`.
fn html_fragment(body: String) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response()
}

// --- UI: темы и клавиатура ---

/// Ванильный JS клавиатурного управления (встроен в бинарник).
const KEYS_JS: &str = include_str!("../static/keys.js");

/// `GET /static/keys.js` — скрипт клавиатурного управления.
async fn keys_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        KEYS_JS,
    )
        .into_response()
}

/// Ванильный JS модальной читалки (встроен в бинарник).
const READER_JS: &str = include_str!("../static/reader.js");

/// `GET /static/reader.js` — скрипт модальной читалки.
async fn reader_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        READER_JS,
    )
        .into_response()
}

/// Разбор Markdown ответов ассистента (встроен в бинарник).
const MD_JS: &str = include_str!("../static/md.js");

/// `GET /static/md.js` — безопасный показ Markdown.
async fn md_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        MD_JS,
    )
        .into_response()
}

/// Окно импорта из сети (встроено в бинарник).
const WEB_IMPORT_JS: &str = include_str!("../static/web-import.js");

/// `GET /static/web-import.js`.
async fn web_import_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        WEB_IMPORT_JS,
    )
        .into_response()
}

/// Оформление Sausagewiki поверх темы rustmad (nginx вставляет в страницы wiki.home).
const WIKI_CSS: &str = include_str!("../static/wiki.css");

/// `GET /static/wiki.css`.
async fn wiki_css() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        WIKI_CSS,
    )
        .into_response()
}

/// Ванильный JS чата (встроен в бинарник).
const OPS_JS: &str = include_str!("../static/ops.js");

/// `GET /static/ops.js` — меню управления (C.2).
async fn ops_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        OPS_JS,
    )
        .into_response()
}

const CHAT_JS: &str = include_str!("../static/chat.js");

/// `GET /static/chat.js` — скрипт чата.
async fn chat_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        CHAT_JS,
    )
        .into_response()
}

#[derive(Deserialize)]
struct ChatBody {
    message: Option<String>,
    session: Option<String>,
    /// `assistant` (default) or `navigator`.
    agent: Option<String>,
}

/// Sessions of the navigator agent: the server adds this prefix.
const NAV_SESSION_PREFIX: &str = "nav-";

/// `POST /chat` `{message, session?, agent?}` → `{answer, model, sources}` (прокси к ZeroClaw).
async fn chat(
    State(state): State<AppState>,
    body: Result<Json<ChatBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "body must be JSON {message, session?, agent?}",
        );
    };
    let navigator = match body.agent.as_deref() {
        None | Some("assistant") => false,
        Some("navigator") => true,
        Some(_) => return error(StatusCode::BAD_REQUEST, "agent: assistant or navigator"),
    };
    let client = if navigator {
        &state.nav_chat
    } else {
        &state.chat
    };
    let Some(client) = client else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            if navigator {
                "navigator (zeroclaw) is not configured"
            } else {
                "assistant (zeroclaw) is not configured"
            },
        );
    };
    let Some(message) = body.message else {
        return error(StatusCode::BAD_REQUEST, "message is required");
    };
    if let Err(ChatError::InvalidParams(m)) =
        crate::chat::validate(&message, body.session.as_deref())
    {
        return error(StatusCode::BAD_REQUEST, &m);
    }
    // Пространства `ops-` и `nav-` задаёт сервер (агент операций, навигатор).
    if body
        .session
        .as_deref()
        .is_some_and(|x| x.starts_with(OPS_SESSION_PREFIX) || x.starts_with(NAV_SESSION_PREFIX))
    {
        return error(StatusCode::BAD_REQUEST, "session id is reserved");
    }
    // Navigator: places and routes; no web search, no library sources.
    if navigator {
        let session = body
            .session
            .as_deref()
            .map(|s| format!("{NAV_SESSION_PREFIX}{s}"));
        return match client
            .ask_in(state.lang(), &message, session.as_deref())
            .await
        {
            Ok(reply) => Json(json!({
                "answer": reply.answer,
                "model": reply.model,
                "sources": [],
            }))
            .into_response(),
            Err(e) => chat_error(e),
        };
    }
    // Источники ищем сами, параллельно с ассистентом: ссылки есть, даже если
    // модель не вызвала инструмент поиска. Поиск в сети — до вопроса ассистенту
    // (ссылки идут в его сообщение), не дольше `search_timeout_ms`.
    let ask = async {
        let web = web_search(&state, &message).await;
        let text = match &web {
            Some((_, results)) => crate::web::prompt::with_links(&message, results),
            None => message.clone(),
        };
        (
            client
                .ask_in(state.lang(), &text, body.session.as_deref())
                .await,
            web,
        )
    };
    let ((reply, web), sources) = tokio::join!(ask, chat_sources(&state, &message));
    match reply {
        Ok(reply) => {
            let mut out = json!({
                "answer": reply.answer,
                "model": reply.model,
                "sources": sources,
            });
            if let Some((set, results)) = web {
                let results: Vec<_> = results
                    .iter()
                    .enumerate()
                    .map(|(n, r)| {
                        json!({"n": n, "title": r.title, "url": r.url, "host": r.host, "snippet": r.snippet})
                    })
                    .collect();
                out["web"] = json!({"set": set, "query": message, "results": results});
            }
            Json(out).into_response()
        }
        Err(e) => chat_error(e),
    }
}

/// Текст ошибки для истёкшего или неизвестного набора результатов.
pub const WEB_SET_EXPIRED: &str = "@@srv.t033@@";

/// Набор (32 hex) и номер ссылки из запроса.
#[derive(serde::Deserialize)]
struct WebItemQuery {
    set: String,
    n: usize,
}

fn is_set_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `GET /web/summary?set=&n=` — тип, заголовок и сводка страницы (кэш набора).
async fn web_summary(
    State(state): State<AppState>,
    q: Result<Query<WebItemQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Some(web) = state.web().cloned() else {
        return error(StatusCode::NOT_FOUND, "web search is not configured");
    };
    let Ok(Query(q)) = q else {
        return error(
            StatusCode::BAD_REQUEST,
            "query must be set=<32 hex>&n=<number>",
        );
    };
    if !is_set_id(&q.set) {
        return error(
            StatusCode::BAD_REQUEST,
            "query must be set=<32 hex>&n=<number>",
        );
    }
    let Some(item) = web.sets.item(&q.set, q.n) else {
        if web.sets.result_count(&q.set).is_none() {
            return error(StatusCode::NOT_FOUND, WEB_SET_EXPIRED);
        }
        return error(StatusCode::NOT_FOUND, "no such link in the result set");
    };
    // Один запрос готовит сводку ссылки; остальные ждут и берут её из кэша.
    let lock = web.item_lock(&q.set, q.n);
    let _guard = lock.lock().await;
    let cached = web.sets.cached_page(&q.set, q.n);
    let page = match cached {
        Some(p) if p.summary.is_some() => p,
        cached => {
            let Ok(_permit) = web.work.acquire().await else {
                return error(StatusCode::SERVICE_UNAVAILABLE, "summaries are stopped");
            };
            let mut p = match cached.filter(|p| !p.text_dropped) {
                Some(p) => p,
                None => match crate::web::import::load_page(&web, &item).await {
                    Ok(p) => p,
                    Err(e) => return error(StatusCode::BAD_GATEWAY, &e.to_string()),
                },
            };
            if p.summary.is_none() {
                match web.summarizer.summarize(&p.title, &p.text).await {
                    Ok(s) => p.summary = Some(s),
                    Err(e) => return error(StatusCode::BAD_GATEWAY, &e.to_string()),
                }
            }
            web.sets.cache_page(&q.set, q.n, p.clone());
            p
        }
    };
    Json(json!({
        "n": q.n,
        "kind": page.kind.name(),
        "title": page.title,
        "summary": page.summary,
        "importable": crate::web::import::importable(&page),
    }))
    .into_response()
}

#[derive(serde::Deserialize)]
struct WebImportBody {
    set: String,
    items: Vec<usize>,
    #[serde(default)]
    merge: bool,
}

/// `POST /ops/web/import` — сохранить выбранные страницы в библиотеку (фоном).
async fn ops_web_import(
    State(state): State<AppState>,
    body: Result<Json<WebImportBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(web) = state.web().cloned() else {
        return error(StatusCode::NOT_FOUND, "web search is not configured");
    };
    let Some(files) = state.files().cloned() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "uploads are not configured",
        );
    };
    let Ok(Json(b)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "body must be JSON {set, items: [n], merge}",
        );
    };
    if !is_set_id(&b.set) {
        return error(StatusCode::BAD_REQUEST, "set must be 32 hex");
    }
    let Some(count) = web.sets.result_count(&b.set) else {
        return error(StatusCode::NOT_FOUND, WEB_SET_EXPIRED);
    };
    // Повторы номеров убираются, порядок выбора сохраняется (важен для мержа).
    let mut seen = std::collections::HashSet::new();
    let items: Vec<usize> = b
        .items
        .iter()
        .copied()
        .filter(|n| seen.insert(*n))
        .collect();
    if items.is_empty() || items.iter().any(|&n| n >= count) {
        return error(
            StatusCode::BAD_REQUEST,
            "items must be link numbers from the set",
        );
    }
    let id = web.imports.start(b.merge);
    let job = id.clone();
    let merge = b.merge;
    tokio::spawn(async move {
        if merge {
            crate::web::merge::run_merge(&state, &web, &files, &job, &b.set, &items).await;
        } else {
            crate::web::import::run_plain(&web, &files, &job, &b.set, &items).await;
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response()
}

/// `GET /ops/web/import/{id}` — ход и итог импорта.
async fn ops_web_import_status(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let Some(web) = state.web() else {
        return error(StatusCode::NOT_FOUND, "web search is not configured");
    };
    match web.imports.get(&id) {
        Some(s) => Json(s).into_response(),
        None => error(StatusCode::NOT_FOUND, "no such import"),
    }
}

/// Поиск в сети по вопросу: id набора и ссылки. Выключено, пусто, ошибка — `None`.
async fn web_search(
    state: &AppState,
    message: &str,
) -> Option<(String, Vec<crate::web::searx::WebResult>)> {
    let web = state.web()?;
    match web.searx.search(message.trim()).await {
        Ok(results) if !results.is_empty() => {
            let set = web.sets.insert(message.to_string(), results.clone());
            Some((set, results))
        }
        Ok(_) => None,
        Err(e) => {
            eprintln!("rustmad-core: web search: {e}");
            None
        }
    }
}

/// Ошибка шлюза ZeroClaw → ответ клиенту (без деталей апстрима).
fn chat_error(e: ChatError) -> Response {
    match e {
        ChatError::InvalidParams(m) => error(StatusCode::BAD_REQUEST, &m),
        ChatError::RateLimited { retry_after } => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "assistant (zeroclaw) rate limit", "retry_after": retry_after })),
        )
            .into_response(),
        ChatError::Unavailable(detail) => {
            eprintln!("rustmad-core: chat: {detail}");
            error(StatusCode::BAD_GATEWAY, "assistant (zeroclaw) unavailable")
        }
    }
}

/// Префикс сессий агента операций.
const OPS_SESSION_PREFIX: &str = "ops-";

/// `POST /ops/chat` — агент операций (C.3). Токен операций проверяет `require_token`.
async fn ops_chat(
    State(state): State<AppState>,
    body: Result<Json<ChatBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(client) = &state.ops_chat else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "operations assistant (zeroclaw) is not configured",
        );
    };
    let Ok(Json(body)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "body must be JSON {message, session?}",
        );
    };
    let Some(message) = body.message else {
        return error(StatusCode::BAD_REQUEST, "message is required");
    };
    // Сессию задаёт сервер: префикс `ops-` не пересекается с публичным чатом.
    let session = format!(
        "{OPS_SESSION_PREFIX}{}",
        body.session.as_deref().unwrap_or("default")
    );
    if let Err(e) = crate::chat::validate(&message, Some(&session)) {
        return chat_error(e);
    }
    match client.ask_in(state.lang(), &message, Some(&session)).await {
        Ok(reply) => Json(json!({ "answer": reply.answer, "model": reply.model })).into_response(),
        Err(e) => chat_error(e),
    }
}

/// Сколько источников показывать рядом с ответом.
const CHAT_SOURCES: usize = 5;

/// Результаты поиска по вопросу: заголовок, счёт, ссылка читалки (если книга известна).
/// Ошибка поиска — пустой список: ответ ассистента важнее.
async fn chat_sources(state: &AppState, message: &str) -> Vec<serde_json::Value> {
    let hits = match state
        .search()
        // Запас: фрагменты одной статьи схлопываются в один источник.
        .search(
            message.trim(),
            (CHAT_SOURCES * 3) as u64,
            DEFAULT_COLLECTION,
        )
        .await
    {
        Ok(h) => h,
        Err(e) => {
            eprintln!("rustmad-core: chat sources: {e}");
            return Vec::new();
        }
    };
    let books = crate::ui::library_book_map(state).await;
    let mut seen = std::collections::HashSet::new();
    hits.iter()
        .filter(|h| seen.insert((h.source.clone(), h.url.clone())))
        .take(CHAT_SOURCES)
        .map(|h| {
            let source = crate::ui::source_label(&h.source);
            let mut v = json!({ "title": h.title, "score": h.score, "source": source });
            if let Some(href) = crate::ui::hit_reader(&books, h) {
                v["reader"] = json!(href);
            }
            v
        })
        .collect()
}

/// Значение cookie по ключу (простой разбор заголовка `Cookie`).
fn cookie_value(headers: &HeaderMap, key: &str) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    cookie.split(';').map(str::trim).find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| v.to_string())
    })
}

/// `GET /themes` — список тем из каталога.
async fn themes_list(State(state): State<AppState>) -> Response {
    let themes = state
        .themes_dir
        .as_ref()
        .map(|d| crate::themes::discover(d))
        .unwrap_or_default();
    Json(json!({ "themes": themes })).into_response()
}

/// `GET /theme.css` — CSS выбранной темы (cookie `theme`), иначе тема по умолчанию.
async fn theme_css(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(dir) = state.themes_dir.as_deref() else {
        return error(StatusCode::NOT_FOUND, "ui is not configured");
    };
    let requested = cookie_value(&headers, "theme").unwrap_or_default();
    let (css, _applied) = crate::themes::css(dir, &requested, &state.default_theme);
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], css).into_response()
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}
