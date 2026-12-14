# Контракт компонентов — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> В этом проекте способ выполнения задан в `AGENTS.md`: **нативно** (`superpowers:executing-plans`), по TDD.

**Goal:** Ядро rustmad подключает компоненты на лету: манифест по MQTT → пункт меню, страницы `/c/<id>/…`, API через доступ ядра, события в SSE, инструменты компонента в MCP ядра (запись — через подтверждение человека); есть крейт-помощник и документ протокола.

**Architecture:** Общие типы манифеста и помощники компонента — крейт `rustmad-component`. Ядро: реестр (`components.toml` + кэш манифестов), подписчик MQTT (`rumqttc`), передача `/c/<id>/…` с обёрткой фрагмента в страницу ядра, SSE событий, шлюз MCP (префикс `<id>_`, `readOnlyHint` → чтение, иначе ожидающее действие). Приёмочный тест — пример-компонент `hello` + встроенный брокер `rumqttd` в тестах.

**Tech Stack:** Rust (axum 0.8, tokio, reqwest 0.12, serde), `rumqttc` (клиент MQTT), `rumqttd` (брокер, только dev-зависимость тестов), MCP JSON-RPC 2.0 поверх HTTP (как `crates/rustmad-core/src/mcp.rs`).

**Spec:** `docs/superpowers/specs/2026-11-19-components-contract-design.md` (одобрена 2026-11-19).

**Ветка:** `contract` от `main` в своём worktree (`git worktree add ../rustmad-contract -b contract main`). Ветки в общем каталоге не переключать.

## Global Constraints

- Контракт v1: манифест JSON ≤ 64 КБ; `id` = `[a-z][a-z0-9-]{0,31}`; неизвестные поля игнорируются; другая старшая версия `contract` — отказ.
- Темы MQTT — только под `rustmad/`: `rustmad/components/<id>/manifest` (retain, QoS 1), `rustmad/components/<id>/status` (retain, `online`|`offline`), `rustmad/<id>/events/<name>` (не retain, QoS 0, JSON `{"ts","data"}`, ≤ 64 КБ). Брокер общий (Mosquitto `aaaea`): мост в Home Assistant и чужие темы не трогать.
- Одна учётная запись MQTT `rustmad` (ядро и компоненты); пароль — только в конфигах (640), не в журнале и не в манифесте.
- Манифест принимается, только если `id` есть в реестре `components.toml` и `base_url` совпадает с записью.
- Ядро → компонент: `Authorization: Bearer <токен компонента>`; cookie пользователя компоненту не передаётся. Тайм-ауты: соединение 5 с, ответ 30 с; потоки — без буфера; недоступен → 503 «компонент <name> недоступен».
- Доступ в ядре: `/c/<id>/api/*` и `/c/<id>/events` — как `/ops/*` (cookie `rustmad_ui` или ops_token); `/c/<id>/`, `/c/<id>/static/*`, `/c/<id>/public/*` — публично.
- Страницы с фрагментом компонента — CSP `script-src 'self'`.
- Запись агента через компонент — только ожидающее действие (TTL 15 мин, максимум 20 — как сейчас).
- Без MQTT ядро работает: меню из кэша `/var/db/rustmad/components.json`, состояние «неизвестно».
- Тексты UI и документов — ASD-STE100 на русском.
- После каждой задачи: `cargo test --workspace`, `cargo clippy --workspace --all-targets` без предупреждений, `sh installer/tests/run.sh`.

## Review Focus

1. Компонент не отвечает или отвечает медленно → страница ядра, поиск и чат не ждут; `/c/<id>/…` → 503 за ≤ 6 с (соединение) / ≤ 31 с (ответ). Тест — задача 4.
2. Брокер недоступен при старте ядра или пропал во время работы → ядро стартует, меню из кэша, переподключение с паузой (без бесконечного журнала ошибок: не чаще раза в 30 с). Тест — задача 3.
3. Манифест-мусор (не JSON, > 64 КБ, неизвестный `id`, чужой `base_url`, `contract: 2`) → пропуск с записью в журнал, ядро не падает, прежний манифест компонента остаётся. Тест — задачи 1 и 2.
4. Агент вызывает инструмент записи компонента через `/mcp` (чтение) → отказ «нет такого инструмента»; через `/mcp/ops` → ожидающее действие, компонент не вызван до подтверждения. Тест — задача 7.
5. Клавиша меню компонента совпала с клавишей ядра или другого компонента → пункт без клавиши, клавиша ядра не меняется. Тест — задача 5.

---

### Task 1: Крейт `rustmad-component`: манифест

**Files:**
- Modify: `Cargo.toml` (workspace: добавить `crates/rustmad-component`)
- Create: `crates/rustmad-component/{Cargo.toml,src/lib.rs,src/manifest.rs}`
- Test: `crates/rustmad-component/tests/manifest.rs`

**Interfaces:**
- Produces:
  - `pub const CONTRACT: u32 = 1;`
  - `pub struct Manifest { pub contract: u32, pub id: String, pub name: String, pub version: String, pub base_url: String, pub health: String, pub menu: Vec<MenuItem>, pub ui: Option<UiPaths>, pub mcp: Option<McpPath>, pub events: Vec<EventSpec>, pub public: Option<String> }` (`Serialize`, `Deserialize`, неизвестные поля игнорируются).
  - `pub struct MenuItem { pub label: String, pub path: String, pub key: Option<char>, pub order: i32 }`; `pub struct UiPaths { pub pages: String, pub r#static: String }` (в JSON — `static`); `pub struct McpPath { pub path: String }`; `pub struct EventSpec { pub name: String, pub description: String }`.
  - `pub fn parse(raw: &[u8]) -> Result<Manifest, ManifestError>` — > 65 536 байт, не JSON, `contract != CONTRACT`, неверный `id`, `base_url` не `http(s)://`, пути не с `/`, `label` пустой или > 40 символов → `ManifestError` (с понятным текстом).
  - `pub fn is_component_id(s: &str) -> bool`.
  - Темы: `pub fn topic_manifest(id: &str) -> String`, `topic_status(id)`, `topic_event(id, name)`; `pub fn parse_topic(t: &str) -> Option<Topic>`; `pub enum Topic { Manifest(String), Status(String), Event { id: String, name: String } }`.

- [ ] **Step 1: Тесты.** `parses_spec_example` (пример из спеки 7 → поля); `rejects_bad_manifests` (каждый случай из `parse` → `Err`; `contract: 2` → текст содержит «contract»); `ignores_unknown_fields`; `topics_roundtrip` (`parse_topic(topic_event("maps","state"))` → `Event{maps,state}`; `rustmad/other/x` → `None`; `rustmad/components/BAD/manifest` → `None`).
- [ ] **Step 2: Запустить** `cargo test -p rustmad-component` → FAIL.
- [ ] **Step 3: Реализовать** `manifest.rs`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(component): contract v1 manifest types, validation, topic helpers`

### Task 2: Ядро: реестр компонентов

**Files:**
- Modify: `crates/rustmad-core/Cargo.toml` (`rustmad-component = { path = "../rustmad-component" }`), `src/config.rs`
- Create: `crates/rustmad-core/src/components/{mod.rs,registry.rs}`
- Test: `crates/rustmad-core/tests/components_registry.rs`

**Interfaces:**
- Consumes: `Manifest`, `parse` (задача 1).
- Produces:
  - Конфиг ядра: `components_file: PathBuf` (по умолчанию `/usr/local/etc/rustmad/components.toml`), `components_cache: PathBuf` (`/var/db/rustmad/components.json`), `mqtt: Option<MqttCfg>`; `pub struct MqttCfg { pub host: String, pub port: u16 /* 1883 */, pub user: String /* "rustmad" */, pub password: String, pub client_id: String /* "rustmad-core" */ }`.
  - `components.toml`: `[[component]] id = "maps"`, `base_url = "http://…:8096"`, `token = "…"` (≥ 32 символа).
  - `pub enum Status { Online, Offline, Unknown }`.
  - `pub struct Entry { pub id: String, pub base_url: String, pub token: String, pub manifest: Option<Manifest>, pub status: Status }`.
  - `pub struct Registry` (внутри `RwLock`): `load(file: &Path, cache: &Path) -> Result<Registry, String>` (нет файла → пустой реестр; манифесты из кэша, статус `Unknown`), `accept_manifest(&self, id: &str, raw: &[u8]) -> Result<bool /* изменился */, String>`, `set_status(&self, id: &str, s: Status)`, `clear(&self, id: &str)` (пустой манифест — компонент удалён), `get(&self, id: &str) -> Option<Entry>`, `list(&self) -> Vec<Entry>` (по `menu[0].order`, затем `id`), `save_cache(&self)` (атомарно; без токенов).

- [ ] **Step 1: Тесты.** `unknown_id_rejected` (манифест `id` не из файла → `Err`, `list` пуст); `base_url_must_match`; `garbage_keeps_previous_manifest` (верный, затем мусор → `Err`, манифест прежний); `cache_restores_manifests_without_tokens` (`save_cache` → в JSON нет строки токена; новый `load` → манифест есть, статус `Unknown`); `missing_file_is_empty_registry`; `short_token_rejected_at_load`.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test components_registry` → FAIL.
- [ ] **Step 3: Реализовать** конфиг и `registry.rs`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(core): component registry — components.toml, manifest checks (known id, same base_url), cache without tokens`

### Task 3: Ядро: подписчик MQTT

**Files:**
- Modify: `crates/rustmad-core/Cargo.toml` (`rumqttc`; dev: `rumqttd` — проверить зрелость обоих по crates.io перед добавлением: загрузки, дата выпуска)
- Create: `crates/rustmad-core/src/components/bus.rs`
- Modify: `crates/rustmad-core/src/main.rs` (запуск подписчика, если `mqtt` задан), `src/http.rs` (`AppState::with_components(Arc<Components>)`)
- Test: `crates/rustmad-core/tests/components_bus.rs` (брокер `rumqttd` в тесте на свободном порту)

**Interfaces:**
- Consumes: `Registry`, `parse_topic`.
- Produces:
  - `pub struct Components { pub registry: Registry, events: broadcast::Sender<(String /*id*/, String /*name*/, Value)> }`; `pub fn subscribe_events(&self) -> broadcast::Receiver<…>` (ёмкость 256; отставший получатель пропускает старое).
  - `pub fn handle_publish(c: &Components, topic: &str, payload: &[u8])` — `Manifest` → `accept_manifest` (пустой payload → `clear`), `Status` → `set_status`, `Event` → JSON ≤ 64 КБ → `events.send`; прочее — пропуск. Изменение реестра → `save_cache`.
  - `pub fn spawn_bus(c: Arc<Components>, cfg: MqttCfg) -> JoinHandle<()>` — подписка `rustmad/components/+/manifest`, `rustmad/components/+/status`, `rustmad/+/events/#`; обрыв → пауза 5 с, повтор; ошибка в журнал не чаще раза в 30 с.

- [ ] **Step 1: Тесты.** `handle_publish_routes_topics` (без брокера: манифест → в реестре; `offline` → `Offline`; событие → получатель видит `(maps, state, {..})`; событие > 64 КБ → нет); `bus_receives_retained_manifest` (rumqttd: компонент-тест публикует retain манифест и статус до старта ядра → после `spawn_bus` за ≤ 3 с реестр `Online` с манифестом); `bus_survives_broker_absent` (порт без брокера → `spawn_bus` не паникует; брокер появился → подключение за ≤ 10 с).
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test components_bus` → FAIL.
- [ ] **Step 3: Реализовать** `bus.rs`, запуск в `main.rs`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(core): MQTT bus — retained manifests and status, LWT, events fan-out, reconnect with throttled logs`

### Task 4: Ядро: передача `/c/<id>/…`

**Files:**
- Create: `crates/rustmad-core/src/components/proxy.rs` (`pub fn routes() -> Router<AppState>`; `.merge` в `http::router` до слоёв)
- Modify: `crates/rustmad-core/src/http.rs` (`is_ops_path`: ещё `/c/<id>/api/…` и `/c/<id>/events`), `src/ui.rs` (`pub fn component_page(title: &str, current: &str, fragment: &str) -> String` — каркас `page()` + шапка + фрагмент)
- Test: `crates/rustmad-core/tests/components_proxy.rs` (wiremock как компонент)

**Interfaces:**
- Consumes: `Components`, `Entry`, `ui::component_page`.
- Produces:
  - `GET /c/<id>` → 308 на `/c/<id>/`. `GET /c/<id>/{*p}` (не `static|api|public|events`) → `GET <base_url><ui.pages>/{p}`; ответ 200 `text/html` → `component_page(manifest.name, "/c/<id>/", тело)` + заголовок `Content-Security-Policy: script-src 'self'`; иной статус — как есть.
  - `GET /c/<id>/static/{*p}` → `<ui.static>/{p}`; `GET /c/<id>/public/{*p}` → `<public>/{p}`; `* /c/<id>/api/{*p}` → `/api/{p}` (метод, тело, query, `Content-Type`); везде — Bearer токена компонента; в ответ — статус, тело (поток), `Content-Type`, `Content-Encoding`, `Cache-Control`, `Content-Range`, `Accept-Ranges`.
  - Нет `id` в реестре → 404; нет манифеста или `Offline` → 503 «компонент <name> недоступен»; соединение/тайм-аут → 503.

- [ ] **Step 1: Тесты.** `page_wrapped_in_core_shell` (фрагмент `<p id=x>` → страница ядра с шапкой «rustmad · <name>», меню, `<p id=x>`, CSP); `api_needs_core_auth_and_forwards_token` (без cookie/токена → 401, wiremock не вызван; с ops_token → wiremock видит Bearer компонента и не видит cookie); `public_and_static_without_auth`; `offline_or_unknown_is_503_or_404`; `slow_component_is_503_in_time` (задержка 40 с → 503 за ≤ 31 с; соединение в никуда → 503 за ≤ 6 с).
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test components_proxy` → FAIL.
- [ ] **Step 3: Реализовать** `proxy.rs`, правки `is_ops_path`, `component_page`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(core): /c/<id>/ — fragment pages in the core shell (CSP), static/public/api proxy with component token, core auth for api, 503 on down/slow`

### Task 5: Ядро: меню на лету

**Files:**
- Modify: `crates/rustmad-core/src/ui.rs` (`menu()` получает пункты компонентов; `header()` — тоже), `crates/rustmad-core/tests/ui_menu.rs`
- Test: `crates/rustmad-core/tests/components_menu.rs`

**Interfaces:**
- Consumes: `Registry::list`.
- Produces: пункты компонентов — после пунктов ядра, по `order`; `href = /c/<id><path>`; `Offline`/`Unknown` → пункт с классом `menu-off` и `title="недоступно"`; клавиша, занятая ядром (`o f l w n t`) или более ранним компонентом → пункт без `accesskey` и запись в журнал один раз. Копия меню в `deploy/proxy/freebsd/nginx.conf` (шапка wiki.home) — **только пункты ядра** (решение Claude: nginx не видит реестр; записать в комментарий там и в the handoff notes).

- [ ] **Step 1: Тесты.** `online_component_in_menu`; `offline_component_marked`; `key_conflict_drops_accesskey` (компонент с `key: 'o'` → без `accesskey`, у `/ui/ops` по-прежнему `o`); `no_components_menu_unchanged` (существующие тесты `ui_menu.rs` проходят без правок).
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test components_menu` → FAIL.
- [ ] **Step 3: Реализовать** правки `ui.rs`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(core): component menu items on the fly — order, offline mark, key conflicts`

### Task 6: Ядро: события компонента в SSE

**Files:**
- Modify: `crates/rustmad-core/src/components/proxy.rs` (`GET /c/<id>/events`)
- Test: `crates/rustmad-core/tests/components_events.rs`

**Interfaces:**
- Consumes: `Components::subscribe_events`.
- Produces: SSE: на каждое событие компонента `<id>` — `event: <name>`, `data: <json data>`; события других компонентов не попадают; keep-alive как у `ops_files_events`; доступ — как `/ops/*`.

- [ ] **Step 1: Тесты.** `events_for_own_id_only` (два события `maps`, одно `hello` → клиент `/c/maps/events` получает два); `events_need_auth` (401 без cookie/токена).
- [ ] **Step 2: Запустить** → FAIL. **Step 3: Реализовать.** **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(core): /c/<id>/events — component MQTT events to SSE`

### Task 7: Ядро: шлюз MCP

**Files:**
- Create: `crates/rustmad-core/src/components/mcp_gateway.rs`
- Modify: `crates/rustmad-core/src/mcp.rs` (`initialize`: `instructions`; `tools/list`, `tools/call`, `resources/list`, `resources/read` — добавляют компоненты), `crates/rustmad-core/src/ops.rs` (`Action::Component { id: String, tool: String, args: Value }`; `pub async fn confirm(...)` — асинхронная; вызовы в `http.rs` — `.await`)
- Test: `crates/rustmad-core/tests/components_mcp.rs` (wiremock как MCP-сервер компонента)

**Interfaces:**
- Consumes: `Registry`, `Entry`.
- Produces:
  - `pub struct Gateway` (кэш на компонент: `tools: Vec<Value>`, `instructions: Option<String>`, `version` манифеста): `refresh(&self, e: &Entry)` (`initialize` + `tools/list` компонента; вызывать при новом манифесте или `online`; сбой — кэш пуст, журнал), `tools(&self, read_only: bool) -> Vec<Value>` (имя `<id>_<имя>`; `read_only = true` → только с `annotations.readOnlyHint == true`), `instructions(&self) -> String` (разделы `## <name>`), `call(&self, full_name: &str, args: &Value) -> Result<Value, String>` (`tools/call` компонента, тайм-аут 30 с), `is_read_only(&self, full_name: &str) -> Option<bool>`, `resources(&self)` / `read_resource(&self, uri: &str)` (URI `rustmad-<id>:<uri компонента>`).
  - `/mcp`: инструмент компонента только с `readOnlyHint: true`; иначе — «нет такого инструмента». `/mcp/ops`: только чтение → вызов сразу; иначе → `ops::store(Action::Component{…}, summary = "<name>: <tool> <аргументы ≤ 200 символов>")` → ответ `pending_confirmation`; `confirm` → `Gateway::call` → результат компонента; компонент 503/тайм-аут → действие возвращается в список (как 409/503 сейчас).
  - Текст `instructions` ядра: свой (короткий) + разделы компонентов.

- [ ] **Step 1: Тесты.** `read_tool_visible_and_called` (`/mcp` `tools/list` содержит `hello_echo`; `tools/call hello_echo` → ответ компонента); `write_tool_hidden_from_read_endpoint` (`/mcp`: `hello_save` нет в списке, вызов → ошибка); `write_tool_becomes_pending` (`/mcp/ops` `hello_save` → `pending_confirmation`, wiremock `tools/call` не вызван; `POST /ops/pending/<id>/confirm` → вызван один раз с теми же аргументами); `component_down_keeps_pending` (confirm при 503 → действие снова в списке); `instructions_include_component_section`; `resources_prefixed`.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test components_mcp` → FAIL; существующие тесты MCP и ops не ломать.
- [ ] **Step 3: Реализовать** `mcp_gateway.rs`, правки `mcp.rs`, `ops.rs` (`confirm` асинхронная), `http.rs`; `refresh` вызывать из `handle_publish` (задача 3) через `tokio::spawn`.
- [ ] **Step 4: Запустить** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat(core): MCP gateway — component tools as <id>_<tool>, readOnlyHint for /mcp, writes as pending actions, instructions and resources`

### Task 8: Крейт `rustmad-component`: помощники компонента и пример `hello`

**Files:**
- Create: `crates/rustmad-component/src/{presence.rs,auth.rs,mcp.rs,events.rs}`, `crates/rustmad-component/examples/hello.rs`
- Test: `crates/rustmad-component/tests/presence.rs` (rumqttd), `tests/mcp.rs`, `tests/auth.rs`

**Interfaces:**
- Consumes: задача 1.
- Produces:
  - `pub struct MqttCfg { host, port, user, password }` (как у ядра); `pub async fn presence::start(cfg: MqttCfg, manifest: Manifest) -> Result<Presence, String>` — LWT `status=offline` (retain), публикует манифест (retain, QoS 1) и `online`; `Presence::publish_event(&self, name: &str, data: Value)`; `Presence::shutdown(self)` — `offline`; переподключение — снова манифест и `online`.
  - `pub fn auth::require_token(token: String) -> axum::middleware::FromFnLayer<…>` — все пути, кроме `health`, без верного Bearer → 401 (сравнение за постоянное время).
  - `pub struct mcp::Server` : `new(name: &str, instructions: &str)`, `tool(name, description, input_schema: Value, read_only: bool, handler: impl Fn(Value) -> BoxFuture<Result<String, String>>)`, `resource(uri, name, handler)`, `router(self) -> Router` (`POST /mcp`: `initialize`, `tools/list` с `annotations.readOnlyHint`, `tools/call`, `resources/list`, `resources/read`).
  - Пример `hello`: меню «Привет» (`key: 'h'`), страница-фрагмент `/ui/` («Привет из компонента»), `/api/echo`, инструменты `echo` (чтение) и `save` (запись), событие `tick` раз в 5 с; конфиг — переменные окружения `HELLO_*`.

- [ ] **Step 1: Тесты.** `presence.rs`: `manifest_retained_and_lwt_on_drop` (rumqttd; после `start` второй клиент видит retain манифест и `online`; обрыв соединения компонента → `offline`); `mcp.rs`: `tools_list_has_read_only_hints`, `tools_call_dispatches`, `unknown_tool_is_error`; `auth.rs`: `health_public_rest_needs_token`.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-component` → FAIL.
- [ ] **Step 3: Реализовать** модули и пример.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(component): helpers — MQTT presence with LWT, token layer, MCP server builder; example component hello`

### Task 9: Приёмочный тест контракта (ядро + брокер + `hello`)

**Files:**
- Create: `crates/rustmad-core/tests/components_e2e.rs` (rumqttd, ядро в процессе теста, `hello` как библиотечный код примера или запуск `cargo run --example hello` — выбрать первое: вынести тело примера в `rustmad_component::example::hello_app(cfg) -> Router` за `#[cfg(feature = "example")]`)

**Interfaces:**
- Consumes: задачи 1–8.

- [ ] **Step 1: Тест** `component_appears_works_and_disappears`: старт брокера, ядра (реестр с `hello`), компонента → за ≤ 5 с в меню «Привет»; `GET /c/hello/` — фрагмент в шапке ядра; `GET /c/hello/api/echo?x=1` с ops_token → ответ; `/mcp` `tools/list` → `hello_echo`, без `hello_save`; `/mcp/ops` `hello_save` → pending; SSE `/c/hello/events` → событие `tick`; остановка компонента (обрыв) → пункт меню `menu-off`, `/c/hello/` → 503.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test components_e2e` → PASS (все части уже есть; падение = ошибка стыковки — исправить в задаче, где она).
- [ ] **Step 3: Commit** `test(core): end-to-end component contract — broker, core, hello`

### Task 10: Документ протокола

**Files:**
- Create: `docs/component-contract.md` (для авторов компонентов, на любом языке)
- Modify: `README.md` (ссылка), the handoff notes (раздел «Контракт компонентов»)

- [ ] **Step 1: Написать** документ: роли; жизненный цикл (установка, старт, LWT, остановка, удаление); манифест v1 (каждое поле, ограничения, пример); пути `/c/<id>/…` и доступ; фрагмент страницы (тема, CSP, скрипты-файлы); MQTT (темы, retain, QoS, размеры, одна учётная запись); MCP (методы, `readOnlyHint`, имена `<id>_<tool>`, инструкции, ресурсы); токен; PostgreSQL (своя роль и схема); версии контракта; пример запуска `hello`. Стиль — ASD-STE100.
- [ ] **Step 2: Проверить** пример манифеста из документа тестом: `crates/rustmad-component/tests/manifest.rs` — `doc_example_parses` (читает блок JSON из `docs/component-contract.md` между метками `<!-- manifest-example -->`).
- [ ] **Step 3: Запустить** `cargo test -p rustmad-component` → PASS.
- [ ] **Step 4: Commit** `docs: component contract v1 for component authors`

### Task 11: Установщик: компоненты и учётная запись MQTT

**Files:**
- Create: `installer/lib/components.sh` (`component_register <id> <base_url>` — новый токен, строка в `components.toml` ядра через `put` в джейл ядра (640 `root:rustmad`), токен — в конфиг компонента; `component_unregister <id>` — строку убрать, пустой retain-манифест опубликовать (`mosquitto_pub -r -n` из джейла брокера); `mqtt_account <jail>` — пользователь `rustmad` (`mosquitto_passwd -b`), в ACL `user rustmad` + `topic readwrite rustmad/#` (если строк ещё нет), `service mosquitto reload`; только с явным подтверждением в TUI или флагом `--mqtt-jail <jail>`)
- Modify: `installer/install.sh` (флаги `--mqtt-jail`, `--mqtt-host`; пароль MQTT — `ui_password`, без печати; `rustmad.toml`: секция `[mqtt]`), `installer/lib/config.sh`, `installer/README.md`
- Test: `installer/tests/test-components.sh` (поддельные `jexec`, `mosquitto_passwd`, `mosquitto_pub`, `service`, как в `test-install.sh`), `installer/tests/run.sh`

**Interfaces:**
- Produces: для части «карты»: `component_register maps http://<адрес>:8096` вызывается установщиком службы `maps` (план карт 1a).

- [ ] **Step 1: Тесты.** `mqtt_account_adds_user_acl_once` (повторный вызов — ACL без дублей; `reload` выполнен; строк про `netwatch` и мост не трогали — файл до/после совпадает вне новых строк); `mqtt_account_needs_confirmation` (без `--mqtt-jail` и без «да» в TUI → ничего не делает); `register_writes_toml_640_and_token_not_printed`; `unregister_clears_retain` (вызов `mosquitto_pub -r -n -t rustmad/components/maps/manifest`).
- [ ] **Step 2: Запустить** `sh installer/tests/run.sh` → FAIL.
- [ ] **Step 3: Реализовать** `components.sh`, правки установщика.
- [ ] **Step 4: Запустить** `sh installer/tests/run.sh`, `shellcheck installer/*.sh installer/lib/*.sh installer/tests/*.sh` → PASS.
- [ ] **Step 5: Commit** `feat(installer): components — registry entries with tokens, MQTT account rustmad (own topics only, confirmed), unregister clears retained manifest`

### Task 12: Развёртывание и живая проверка

- [ ] **Step 1: Сказать пользователю заранее**: в брокер `aaaea` добавляется пользователь `rustmad` и одна запись ACL `rustmad/#` (`installer/install.sh --mqtt-jail aaaea …` или вручную теми же командами); деплой ядра перезапускает rustmad (индексация ZIM продолжится с офсета).
- [ ] **Step 2: Развернуть** ядро по деплой-петле the handoff notes; `rustmad.toml` — `[mqtt]`; журнал ядра: подключение к брокеру, ошибок нет; мост HA работает (`netwatch/#` идёт как раньше — проверить у пользователя или по журналу брокера).
- [ ] **Step 3: Проверить** с `hello` временно (в джейле `zeroclaw`, `cargo run --example hello`, запись в `components.toml`): пункт «Привет» в меню `https://rustmad.home/`; страница `/c/hello/`; `/mcp` — `hello_echo`; `/mcp/ops` `hello_save` → в `/ui/ops` «Ожидают подтверждения».
- [ ] **Step 4: Проверить ZeroClaw** (открытый вопрос спеки 10): когда агент видит новые инструменты — сразу, на новом сеансе, после перезапуска демона. Записать в `docs/component-contract.md` и the handoff notes.
- [ ] **Step 5: Убрать** `hello`: `component_unregister hello` → пункт исчез. Commit `docs: component contract deployed — broker account, ZeroClaw tool refresh behaviour`.
