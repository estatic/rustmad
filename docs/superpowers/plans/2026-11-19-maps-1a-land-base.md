# Карты 1a — основная карта суши: регионы, вырезка VersaTiles, вкладка «Карты» — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> В этом проекте способ выполнения задан в `AGENTS.md`: **нативно** (`superpowers:executing-plans`), по TDD.

**Goal:** Пользователь выбирает регионы в дереве Geofabrik и масштаб, видит оценку размера, подтверждает загрузку; rustmad вырезает каждый регион из готовой планеты VersaTiles в свой файл PMTiles и показывает оффлайн-карту на вкладке «Карты».

**Architecture:** Отдельная служба `rustmad-maps` (свой крейт, бинарь, джейл, `maps.toml`; спека 6.5): каталог, выбор, вырезка, хранилище тайлов, состояние, локальный стиль, HTTP (`/api/*` со служебным токеном, публичные `/maps/*`). Ядро передаёт ей `/ops/maps/*` (после своей проверки доступа) и `/maps/*`; вкладка «Карты» — в UI ядра. Вырезка — CLI `versatiles` (Rust) в своей группе процессов (общий крейт `rustmad-proc`). Один PMTiles на регион; rustmad читает их крейтом `pmtiles` и раздаёт тайлы `/maps/tiles/{z}/{x}/{y}` из первого файла, где тайл есть (все файлы — вырезки одной планеты, тайлы на границах одинаковы). Клиент — MapLibre GL JS, всё локально в `<maps.dir>/assets`.

**Tech Stack:** Rust (axum 0.8, tokio, reqwest 0.12, serde), крейты `pmtiles` (0.28, чтение) и свой `rustmad-proc`, CLI `versatiles` (5.x, `cargo install`), MapLibre GL JS 4.x, стиль/шрифты/спрайты VersaTiles. Без Java, без osmium.

**Spec:** `docs/superpowers/specs/2026-11-19-maps-nav-design.md` — разделы 5, 6.2, 7. Этот план — часть **1a**. Растровые слои (рельеф, население, снимки) — план **1b**. PBF Geofabrik, граф и маршрут — часть 2; PostGIS и поиск мест — часть 3.

**Отклонения от спеки (решения Claude, согласовать с пользователем):**
- Размер у каждого узла дерева не показывается (в индексе Geofabrik его нет); размер — в оценке выбранного.
- Поиск мест на карте (7.3) — в части 3 (PostGIS).
- Прерванная вырезка региона начинается заново (временный файл удаляется); готовые регионы не трогаются.

**Ветка:** `maps-1a` от `main` в своём worktree (`git worktree add ../rustmad-maps -b maps-1a main`). Ветки в общем каталоге не переключать.

## Global Constraints

- FreeBSD, нативные джейлы, без Docker. `rustmad-maps` и вырезка — в своём джейле (служба установщика `maps`); ядро — в `aaael`; сборка бинарей — в джейле `zeroclaw` (деплой-петля the handoff notes).
- Служба карт слушает адрес своего джейла (`listen` в `maps.toml`, по умолчанию `0.0.0.0:8096`); `/api/*` — только `Authorization: Bearer <maps_token>`; токен — в `maps.toml` службы и в `rustmad.toml` ядра (`maps_token`), не печатается.
- Лёгкий стек: Rust; без Java; новые зависимости — с проверкой зрелости.
- Интернет — только на этапе подготовки; каждая загрузка — после явного подтверждения (`confirm: true`).
- UI без внешних CDN: скрипты, стиль, шрифты, спрайты — с `rustmad.home`.
- Тексты UI и документов — ASD-STE100 на русском. Атрибуция на карте: «© участники OpenStreetMap, VersaTiles».
- Запись — только `/ops/*` (cookie `rustmad_ui` или ops_token). Тайлы, ассеты, стиль, `/ui/maps` — публичные.
- Данные (в джейле карт): `<maps.dir>` = `/var/db/rustmad-maps`: `catalog.json`, `selection.json`, `state.json`, `tiles/<region>.pmtiles`, `assets/`.
- Масштаб: `max_zoom` 10…14 (по умолчанию 14).
- Меню шапки в `deploy/proxy/freebsd/nginx.conf` — копия `MENU_ITEMS` из `ui.rs`: менять вместе.
- После каждой задачи: `cargo test --workspace`, `cargo clippy --workspace --all-targets` без предупреждений, `sh installer/tests/run.sh`.

## Review Focus

1. Каталог Geofabrik вернул ссылку не на `https://download.geofabrik.de/` или регион без прямоугольника → регион отклоняется. Тест — задача 3.
2. Не хватает места на диске → отказ до загрузки с причиной (нужно / свободно). Тест — задача 7.
3. Служба перезапущена во время вырезки → `interrupted`; «Продолжить» вырезает только неготовые регионы, временный файл прерванного удалён. Тест — задача 7.
4. Новый выбор или загрузка во время работы → 409, задача не ломается; снятый с выбора регион — его файл удаляется только после успешной работы, не во время. Тест — задачи 7 и 8.
   Служба карт недоступна → ядро отвечает 503 «служба карт недоступна», а не 500 и не зависает (тайм-аут). Тест — задача 9.
5. Тайла нет ни в одном файле / файлов нет / битый PMTiles → 204 (пустой тайл) или 404, не 500; битый файл — в журнал и пропускается. Тест — задача 6.

---

### Task 1: Пробная сборка VersaTiles на FreeBSD (spike)

Пробная сборка: без тестов, результат — документ с решениями. Код не остаётся.

**Files:**
- Create: `docs/maps-spike-versatiles.md`

- [ ] **Step 1:** В джейле `zeroclaw` (там есть Rust): `cargo install --locked versatiles` (записать версию). Сборка не прошла → остановиться, записать ошибку, сообщить пользователю (запасной путь из спеки 6.2).
- [ ] **Step 2:** Найти адрес планеты на `download.versatiles.org` (файл `.versatiles`), записать адрес и дату сборки. `versatiles probe <адрес>` → схема тайлов (ожидается Shortbread), формат и сжатие тайлов, диапазон масштабов.
- [ ] **Step 3:** Вырезать Малопольское воеводство: прямоугольник из `index-v1.json` Geofabrik (`malopolskie`), `versatiles convert --bbox=… --max-zoom=14 <планета> /tmp/m.pmtiles`. Записать точные имена флагов (`--help`), время, размер файла; то же для `--max-zoom` 12 и 10. Записать размер PBF Малопольского (HEAD Geofabrik) → таблица `ratio(max_zoom) = размер тайлов / размер PBF`.
- [ ] **Step 4:** Найти стиль, шрифты (glyphs) и спрайты VersaTiles для этой схемы (репозитории `versatiles-style`, `versatiles-fonts` или иные): адреса релизов, лицензии, тёмный стиль (под тему «terminal»). Проверить: стиль открывается в MapLibre GL JS локально на `/tmp/m.pmtiles` без внешних запросов.
- [ ] **Step 5:** Прервать вырезку (Ctrl-C) → что остаётся на диске; повторный запуск в тот же файл — поведение.
- [ ] **Step 6:** Записать в `docs/maps-spike-versatiles.md`: версия CLI, адрес планеты, флаги, таблица `ratio`, адреса и sha256 ассетов, лицензии, сжатие тайлов (для `Content-Encoding`), поведение при прерывании. Commit `docs(maps): VersaTiles spike on FreeBSD — flags, planet URL, size ratios, style assets`.

### Task 2: Крейты `rustmad-proc` и `rustmad-maps` (каркас службы)

**Files:**
- Modify: `Cargo.toml` (workspace `members = ["crates/rustmad-core", "crates/rustmad-proc", "crates/rustmad-maps"]`)
- Create: `crates/rustmad-proc/{Cargo.toml,src/lib.rs}` (перенос `GroupKill` и `run` из `crates/rustmad-core/src/transcribe.rs`; зависимости `tokio` (process, time), `libc`, `thiserror`)
- Modify: `crates/rustmad-core/Cargo.toml` (`rustmad-proc = { path = "../rustmad-proc" }`), `crates/rustmad-core/src/transcribe.rs` (`rustmad_proc::run`, `From<ProcError> for TranscribeError`)
- Create: `crates/rustmad-maps/{Cargo.toml,src/lib.rs,src/main.rs,src/config.rs,src/error.rs}`
- Test: `crates/rustmad-maps/tests/config.rs`, `crates/rustmad-maps/tests/health.rs`, существующие `crates/rustmad-core/tests/transcribe.rs`

**Interfaces:**
- Produces:
  - `rustmad_proc::run(program: &Path, args: &[&OsStr], timeout: Option<Duration>) -> Result<(), ProcError>`; `pub enum ProcError { Missing(String), Failed { program: String, stderr: String }, Timeout(u64), Io(String) }`.
  - `rustmad_maps::config::Config { pub listen: String, pub maps_token: String, pub dir: PathBuf, pub catalog_url: String, pub versatiles: PathBuf, pub planet_url: String, pub ratio: BTreeMap<u8, f64> }` из `/usr/local/etc/rustmad/maps.toml` (путь — первый аргумент или `RUSTMAD_MAPS_CONFIG`). Значения по умолчанию: `listen=0.0.0.0:8096`, `dir=/var/db/rustmad-maps`, `catalog_url=https://download.geofabrik.de/index-v1.json`, `versatiles=/usr/local/bin/versatiles`, `planet_url` и `ratio` (10…14) — из `docs/maps-spike-versatiles.md`. `maps_token` обязателен, ≥ 32 символа.
  - `rustmad_maps::error::MapsError { Invalid(String), Io(String), Http(String), Busy, Extract(String), NoSpace { need: u64, free: u64 } }` (`thiserror`).
  - `rustmad_maps::http::router(token: String) -> Router` (задача 8 меняет на `router(token: String, svc: Arc<MapsService>) -> Router`) с `GET /health` → `{"ok":true}` (без токена); слой: `/api/*` без верного Bearer → 401 (сравнение за постоянное время, как в ядре).

- [ ] **Step 1: Тесты.** `config.rs`: `defaults_and_required_token` (нет `maps_token` → ошибка; короткий → ошибка; прочие поля — по умолчанию). `health.rs`: `health_is_public_api_needs_token` (`/health` → 200; `/api/state` без токена → 401, с чужим → 401). Ядро: `crates/rustmad-core/tests/transcribe.rs` без изменений.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-maps` → FAIL.
- [ ] **Step 3: Реализовать** крейты; перенос `proc` без изменения поведения.
- [ ] **Step 4: Запустить** `cargo test --workspace` → PASS (включая `timeout_kills_grandchildren`).
- [ ] **Step 5: Commit** `feat(maps): workspace crates rustmad-proc (process-group runner, moved from core) and rustmad-maps service skeleton (config, token, /health)`

### Task 3: Каталог регионов Geofabrik с прямоугольниками

**Files:**
- Create: `crates/rustmad-maps/src/catalog.rs`
- Create: `crates/rustmad-maps/tests/fixtures/geofabrik-index-sample.json` (вручную, формат `index-v1.json`: `FeatureCollection`, у каждого `properties {id, parent?, name, urls {pbf}}` и `geometry` (`Polygon`/`MultiPolygon`); регионы: `europe`; `poland` (`europe`); `malopolskie` (`poland`); `croatia`, `greece` (`europe`); `evil` (pbf на `http://example.com/x.osm.pbf`); `nogeom` (без `geometry`))
- Test: `crates/rustmad-maps/tests/catalog.rs`

**Interfaces:**
- Consumes: `MapsError` (задача 2).
- Produces:
  - `pub struct Region { pub id: String, pub name: String, pub parent: Option<String>, pub pbf_url: String, pub bbox: [f64; 4] }` (`[запад, юг, восток, север]`, из всех точек геометрии).
  - `pub struct Catalog`: `parse(raw: &[u8]) -> Result<Catalog, MapsError>`, `get(&self, id: &str) -> Option<&Region>`, `children(&self, parent: Option<&str>) -> Vec<&Region>` (по имени), `is_ancestor(&self, a: &str, b: &str) -> bool`, `tree_json(&self) -> serde_json::Value` (`[{"id","name","children":[…]}]`, без геометрии).
  - `pub async fn refresh(http: &reqwest::Client, url: &str, dir: &Path) -> Result<Catalog, MapsError>` — скачать, разобрать, записать в `catalog.json` **разобранный** каталог (без геометрии) атомарно; `pub fn load(dir: &Path) -> Result<Option<Catalog>, MapsError>`.

- [ ] **Step 1: Тесты.**
  - `parses_tree_and_bbox` — `children(None)` = `["europe"]`; `children(Some("europe"))` = `croatia, greece, poland`; `is_ancestor("europe","malopolskie")`; `bbox` у `malopolskie` = мин/макс точек фикстуры.
  - `rejects_foreign_url_and_missing_geometry` — `get("evil")`, `get("nogeom")` = `None`.
  - `region_with_unknown_parent_becomes_root`.
  - `refresh_writes_small_catalog_and_load_reads_it` — wiremock отдаёт фикстуру → `catalog.json` есть и не содержит `"coordinates"`; `load` = тот же каталог; второй ответ 500 → `Err(Http)`, старый `catalog.json` цел.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-maps --test catalog` → FAIL.
- [ ] **Step 3: Реализовать** `catalog.rs` (префикс адреса `https://download.geofabrik.de/`, суффикс `.osm.pbf`; `BTreeMap<String, Region>`).
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(maps): Geofabrik catalog — tree with region bboxes, only download.geofabrik.de links, small atomic catalog.json`

### Task 4: Выбор и оценка размера

**Files:**
- Create: `crates/rustmad-maps/src/selection.rs`
- Test: `crates/rustmad-maps/tests/selection.rs`

**Interfaces:**
- Consumes: `Catalog`, `Region`, `Config.ratio`.
- Produces:
  - `pub struct Selection { pub regions: Vec<String>, pub max_zoom: u8 }` (`Serialize`, `Deserialize`, `Default`: пусто, 14).
  - `impl Selection { pub fn normalize(&self, cat: &Catalog) -> Result<Selection, MapsError> }` — неизвестный регион, `max_zoom` вне 10…14, пустой список (`"выберите хотя бы один регион"`) → `Invalid`; регион с выбранным предком убирается; сортировка, без повторов.
  - `pub fn load(dir: &Path) -> Result<Selection, MapsError>`, `pub fn save(dir: &Path, s: &Selection) -> Result<(), MapsError>` (атомарно).
  - `pub async fn content_length(http: &reqwest::Client, url: &str) -> Result<u64, MapsError>` (HEAD; нет `Content-Length` → `Http`).
  - `pub struct Estimate { pub regions: Vec<(String, u64)>, pub total_bytes: u64 }`.
  - `pub async fn estimate(http: &reqwest::Client, s: &Selection, cat: &Catalog, ratio: &BTreeMap<u8, f64>) -> Result<Estimate, MapsError>` — для каждого региона `HEAD pbf_url × ratio[max_zoom]` (округление вниз); регион, файл которого уже есть с тем же `max_zoom` (по `state.json`, задача 7 — здесь параметр `done: &[String]`), — 0. Сигнатура с `done`: `estimate(http, s, cat, ratio, done: &[String])`.

- [ ] **Step 1: Тесты.**
  - `normalize_drops_children_of_selected_parent` — `["malopolskie","poland","croatia"]` → `["croatia","poland"]`.
  - `normalize_rejects_unknown_region_zoom_and_empty` — `["mars"]`, `max_zoom` 9 и 15, `[]` → `Invalid`.
  - `estimate_uses_pbf_heads_and_ratio` — HEAD `croatia` 100 000 000, `poland` 1 800 000 000; `ratio{14:1.5, 12:0.5}`; `max_zoom 14` → `total 2_850_000_000`; `max_zoom 12` → `950_000_000`; `done = ["croatia"]` при 14 → `2_700_000_000`.
  - `estimate_fails_on_missing_length` → `Err(Http)`.
  - `selection_roundtrip`.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-maps --test selection` → FAIL.
- [ ] **Step 3: Реализовать** `selection.rs`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(maps): region selection (parents absorb children, zoom 10–14) and size estimate from PBF HEAD × measured ratio`

### Task 5: Вырезка региона VersaTiles

**Files:**
- Create: `crates/rustmad-maps/src/extract.rs`
- Test: `crates/rustmad-maps/tests/extract.rs` (поддельный `versatiles` — sh-скрипт, как в `tests/transcribe.rs`: пишет аргументы в журнал и создаёт выходной файл)

**Interfaces:**
- Consumes: `rustmad_proc::run`, `Config`, `Region`.
- Produces:
  - `pub fn tiles_path(dir: &Path, region_id: &str) -> PathBuf` → `<dir>/tiles/<id>.pmtiles`.
  - `pub async fn region(cfg: &Config, r: &Region, max_zoom: u8) -> Result<PathBuf, MapsError>` — `versatiles convert` с флагами из `docs/maps-spike-versatiles.md` (прямоугольник `r.bbox`, `max_zoom`, источник `cfg.planet_url`) в `<id>.pmtiles.tmp` (расширение, которое принимает CLI, — из пробной сборки) → `rename` в `tiles_path`; сбой → временный файл удалён, старый файл региона цел, `Err(Extract(хвост stderr))`. Без предела времени.
  - `pub fn remove_stale_tmp(dir: &Path) -> usize` — удаляет `tiles/*.tmp*` (вызов при старте службы).

- [ ] **Step 1: Тесты.**
  - `extract_passes_bbox_zoom_source_and_renames` — журнал: `convert`, прямоугольник `malopolskie` в формате флага, `max_zoom 12`, `planet_url`; итоговый файл есть, временного нет.
  - `extract_failure_keeps_old_file` — старый `malopolskie.pmtiles` («old»); поддельный CLI пишет `.tmp` и падает → `Err(Extract)` с stderr, `.tmp` нет, старый файл = «old».
  - `remove_stale_tmp_counts` — два `.tmp` и один `.pmtiles` → `2`, `.pmtiles` остался.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-maps --test extract` → FAIL.
- [ ] **Step 3: Реализовать** `extract.rs`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(maps): region extract via versatiles CLI — temp file, atomic rename, old file kept on failure`

### Task 6: Хранилище тайлов, раздача, ассеты, локальный стиль

**Files:**
- Create: `crates/rustmad-maps/src/tiles.rs`, `crates/rustmad-maps/src/style.rs`
- Modify: `crates/rustmad-maps/Cargo.toml` (`pmtiles = "0.28"` — чтение из файла; без лишних features)
- Test: `crates/rustmad-maps/tests/tiles.rs` (небольшой PMTiles-образец: вырезка 1–2 тайлов из пробной сборки → `crates/rustmad-maps/tests/fixtures/maps-sample.pmtiles`, ≤ 200 КБ)

**Interfaces:**
- Produces:
  - `pub struct TileStore` : `open(dir: &Path) -> TileStore` (все `tiles/*.pmtiles`; битый файл — `eprintln!` и пропуск), `reload(&self)` (после вырезки), `get(&self, z: u8, x: u32, y: u32) -> Option<(Bytes, Option<&'static str>)>` (тело тайла и `Content-Encoding` по заголовку PMTiles: `gzip`, `br` или нет), `regions(&self) -> Vec<String>`, `bounds(&self) -> Option<[f64; 4]>` (объединение прямоугольников — для начального вида карты).
  - `pub fn asset_path(assets: &Path, rel: &str) -> Option<PathBuf>` — только сегменты `[A-Za-z0-9._ -]+`, без `..`, не абсолютный; `fonts/Noto Sans Regular/0-255.pbf` допустим.
  - `pub fn localize(style: serde_json::Value) -> serde_json::Value` — векторный источник стиля → `{"type":"vector","tiles":["/maps/tiles/{z}/{x}/{y}"],"minzoom":0,"maxzoom":<из TileStore>}`; `glyphs` → `/maps/assets/fonts/{fontstack}/{range}.pbf`; `sprite` → `/maps/assets/sprites/<имя>`; иные источники и их слои удалены; в результате нет `http://` и `https://`.

- [ ] **Step 1: Тесты.**
  - `store_serves_tile_from_any_file` — образец скопирован как `a.pmtiles` и `b.pmtiles` → тайл образца есть, `Content-Encoding` как в заголовке; координаты вне образца → `None`.
  - `broken_file_is_skipped` — `bad.pmtiles` (мусор) + образец → `open` не паникует, тайл образца есть, `regions()` без `bad`.
  - `asset_path_rejects_traversal` — `../x`, `/etc/passwd`, `a/../../b` → `None`; допустимый путь глифа → `Some`.
  - `localize_points_to_local_tiles` — фрагмент стиля VersaTiles (источник `versatiles-shortbread` с `https://…` и второй источник raster) → один источник с `"/maps/tiles/{z}/{x}/{y}"`, слой raster удалён, JSON без `http`.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-maps --test tiles` → FAIL.
- [ ] **Step 3: Реализовать** `tiles.rs`, `style.rs`.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(maps): tile store over per-region PMTiles (pmtiles crate), safe asset paths, style localized to local tiles/glyphs/sprites`

### Task 7: Служба карт: состояние, вырезка по регионам, место, перезапуск

**Files:**
- Create: `crates/rustmad-maps/src/service.rs`
- Modify: `crates/rustmad-maps/src/main.rs` (служба из `Config`, `extract::remove_stale_tmp` при старте)
- Test: `crates/rustmad-maps/tests/service.rs` (поддельный `versatiles` с настраиваемой задержкой и сбоем по имени региона; wiremock для HEAD)

**Interfaces:**
- Consumes: задачи 3–6.
- Produces:
  - `pub enum Phase { Idle, Working, Ready, Failed, Interrupted }` (serde `snake_case`).
  - `pub struct RegionState { pub id: String, pub state: String, pub max_zoom: Option<u8>, pub bytes: Option<u64>, pub error: Option<String> }` (`pending|working|done|failed`).
  - `pub struct MapsState { pub phase: Phase, pub regions: Vec<RegionState>, pub error: Option<String>, pub updated: Option<String> }` → `<dir>/state.json` (атомарно, при каждой смене).
  - `pub struct MapsService` : `new(cfg: Config, http: reqwest::Client) -> Arc<Self>` (загрузка `state.json`; `Working` → `Interrupted`, «прервано перезапуском службы»; каталог — `catalog::load`; `TileStore::open`), `state()`, `catalog()`, `set_catalog(Catalog)`, `tiles() -> &TileStore`, `cfg()`, `start(self: &Arc<Self>, sel: Selection, est: Estimate) -> Result<(), MapsError>`, `resume(self: &Arc<Self>) -> Result<(), MapsError>`.
  - `start`: `Busy`, если `Working`; `check_space`; затем в фоне: каждый регион выбора, у которого нет файла с этим `max_zoom`, — `extract::region` по одному, `TileStore::reload` после каждого; после успеха всех — файлы регионов, которых нет в выборе, удаляются; `Ready`. Сбой региона → он `failed`, остальные продолжаются; в конце `Failed`, если есть `failed`.
  - `resume`: `Interrupted`/`Failed` → `estimate` заново по `selection.json` (с `done`) → `start`.
  - `pub fn check_space(need: u64, free: u64) -> Result<(), MapsError>` — `need × 1.2 > free` → `NoSpace`; `free` — `libc::statvfs` на `dir` (`f_bavail × f_frsize`).

- [ ] **Step 1: Тесты.**
  - `pipeline_extracts_regions_and_is_ready` — два региона → `Ready`, оба файла есть, `TileStore::regions()` = оба.
  - `second_start_while_working_is_busy` — задержка CLI 1 с → второй `start` → `Err(Busy)`; первый → `Ready`.
  - `restart_marks_interrupted_and_resume_skips_done` — `state.json`: `working`, `croatia` `done` (файл есть), `poland` `working` → `new` → `Interrupted`; `resume` → CLI вызван только для `poland`.
  - `deselected_region_file_removed_after_success` — был `greece.pmtiles`, выбор `croatia` → после `Ready` файла `greece` нет; при сбое `croatia` — `greece` цел.
  - `failed_region_does_not_stop_others` — CLI падает на `croatia` → `poland` `done`, `croatia` `failed` с текстом, фаза `Failed`.
  - `check_space_rules` — `(100,119)` → `NoSpace{need:100,free:119}`; `(100,120)` → `Ok`.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-maps --test service` → FAIL.
- [ ] **Step 3: Реализовать** `service.rs`, правки `main.rs` службы.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(maps): maps service — per-region extract pipeline, state.json, disk space check, interrupted/resume, deselected files removed after success`

### Task 8: HTTP API службы карт

**Files:**
- Modify: `crates/rustmad-maps/src/http.rs` (маршруты к каркасу задачи 2; `router(token: String, svc: Arc<MapsService>) -> Router`), `crates/rustmad-maps/src/main.rs`
- Test: `crates/rustmad-maps/tests/http.rs`

**Interfaces:**
- Consumes: задачи 2–7.
- Produces (JSON; `Invalid` → 400, `Busy` → 409, `NoSpace` → 507 с `need`, `free`; `Http` → 502):
  - Под токеном: `GET /api/catalog` → `{"tree": [...], "regions": <число>}` (каталога нет → `{"tree": [], "regions": 0}`); `POST /api/catalog/refresh` → `{"regions": <число>}`; `GET|POST /api/selection` (`Selection`, нормализованный, сохраняется); `POST /api/estimate` → `Estimate` по сохранённому выбору; `POST /api/download` `{"confirm": true}` → оценка → `start` → 202 (без `confirm: true` → 400 «подтвердите загрузку»; выбора нет → 400); `POST /api/resume` → 202; `GET /api/state`; `GET /api/events` (SSE: снимок `MapsState` при изменении, опрос раз в 1 с, как `ops_files_events` ядра).
  - Публично: `GET /maps/tiles/{z}/{x}/{y}` (тело, `Content-Type: application/x-protobuf`, `Content-Encoding` из хранилища; нет тайла → 204; z > 20 или x/y вне 2^z → 400); `GET /maps/assets/{*path}` (`asset_path`; тип по расширению `.js .css .json .pbf .png`); `GET /maps/style.json` (`localize` стиля `assets/style/style.json`, `maxzoom` — из хранилища; нет стиля → 404); `GET /maps/bounds` → `{"bbox": [...] | null}`.

- [ ] **Step 1: Тесты.** `download_requires_confirm` (400 без `confirm`; после выбора и HEAD-моков — 202); `selection_errors_are_400`; `busy_is_409`; `public_tiles_style_assets_without_token` (тайл образца → 200 с `Content-Encoding`; нет тайла → 204; `x` ≥ 2^z → 400; `/maps/style.json` без `http`; `/maps/assets/../x` → 404); `events_stream_sends_state` (первое событие содержит `"phase"`).
- [ ] **Step 2: Запустить** `cargo test -p rustmad-maps --test http` → FAIL.
- [ ] **Step 3: Реализовать** маршруты.
- [ ] **Step 4: Запустить** → PASS.
- [ ] **Step 5: Commit** `feat(maps): service HTTP API — catalog, selection, estimate, confirmed download, resume, state/SSE under token; public tiles, assets, style, bounds`

### Task 9: Ядро передаёт запросы службе карт

**Files:**
- Modify: `crates/rustmad-core/src/config.rs` (`maps_url: String` — пусто = карты не настроены; `maps_token: Option<String>`)
- Create: `crates/rustmad-core/src/maps_proxy.rs` (`pub fn routes() -> Router<AppState>`; в `http::router` — `.merge(...)` до слоёв)
- Modify: `crates/rustmad-core/src/http.rs` (`AppState::with_maps(MapsClient)`, `pub(crate) fn maps(&self) -> Option<&MapsClient>`), `src/main.rs`, `src/lib.rs`
- Test: `crates/rustmad-core/tests/maps_proxy.rs` (wiremock как служба карт)

**Interfaces:**
- Produces:
  - `pub struct MapsClient { base: String, token: Option<String>, http: reqwest::Client }` (тайм-аут соединения 5 с; ответа — 30 с, кроме SSE).
  - `/ops/maps/{*rest}` (любой метод; доступ — как у прочих `/ops/*`, слой `require_token`) → `<maps_url>/api/{rest}` с `Authorization: Bearer <maps_token>`; тело, статус и `Content-Type` — как есть; `/ops/maps/events` — поток без буфера (тело ответа службы → `Body::from_stream`).
  - `/maps/{*rest}` (только GET, без доступа) → `<maps_url>/maps/{rest}`; передаются `Content-Type`, `Content-Encoding`, `Cache-Control`.
  - Карты не настроены → 503 «карты не настроены»; служба недоступна или тайм-аут → 503 «служба карт недоступна». Токен ядра службе в ответах клиенту не попадает.

- [ ] **Step 1: Тесты.** `ops_maps_forwarded_with_service_token` (wiremock проверяет `Authorization: Bearer <maps_token>` и путь `/api/selection`; ответ 409 → ядро отдаёт 409); `ops_maps_need_session_or_token` (без cookie/токена, не открытый режим → 401, wiremock не вызван); `public_maps_forwarded_with_encoding` (тайл с `Content-Encoding: gzip` → тот же заголовок); `maps_down_is_503` (служба не слушает → 503 за ≤ 6 с); `not_configured_is_503`; `events_are_streamed` (первое событие приходит до конца потока службы).
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test maps_proxy` → FAIL.
- [ ] **Step 3: Реализовать** `maps_proxy.rs`, `MapsClient`, конфиг.
- [ ] **Step 4: Запустить** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat(core): proxy /ops/maps/* (after core auth, with service token) and public /maps/* to rustmad-maps; 503 when down`

### Task 10: Вкладка «Карты»

**Files:**
- Modify: `crates/rustmad-core/src/ui.rs` (`MENU_ITEMS` → 7: `("/ui/maps", "m", "Карты")` после «Вики»; `pub async fn maps_page(State<AppState>) -> Html<String>`)
- Modify: `crates/rustmad-core/src/http.rs` (`/ui/maps`, `/static/maps.js`)
- Create: `crates/rustmad-core/static/maps.js`, `crates/rustmad-core/static/tests/maps.test.js`, `crates/rustmad-maps/tests/js.rs` (как `tests/md_js.rs`)
- Modify: `deploy/proxy/freebsd/nginx.conf` (копия меню), `crates/rustmad-core/tests/ui_menu.rs` (7 пунктов, `/ui/maps` → `m`)
- Test: `crates/rustmad-core/tests/ui_maps.rs`

**Interfaces:**
- Consumes: `/ops/maps/*` и `/maps/*` ядра (задача 9).
- Produces:
  - Страница: шапка «rustmad · Карты», `aria-current`; `<div id="map">`; панель `<section id="maps-download">`: дерево `<ul id="region-tree">` с флажками, выбор `max_zoom` (10–14), кнопки «Обновить каталог», «Оценить», «Загрузить», «Продолжить»; строка оценки; таблица регионов (`#maps-state`, по SSE); `/maps/assets/maplibre-gl.css`, `/maps/assets/maplibre-gl.js`, `/static/maps.js`; атрибуция «© участники OpenStreetMap, VersaTiles».
  - `maps.js` (чистые функции экспортируются для node, как в `md.js`): `toggleRegion(tree, selected: Set<string>, id: string) -> Set<string>` (выбор узла убирает выбранных потомков; выбор потомка при выбранном предке — без изменений; повторный выбор снимает); `formatBytes(n) -> string` (`"1,8 ГБ"`, `"950 МБ"`); `confirmText(estimate) -> string` («Будет загружено около X. Загрузить?»). Карта: стиль `/maps/style.json`, начальный вид — `/maps/bounds`; нет регионов → «Карта не загружена. Выберите регионы ниже».
  - Загрузка — только после `window.confirm(confirmText(...))`, затем `POST /ops/maps/download {"confirm": true}`.

- [ ] **Step 1: Тесты.**
  - `ui_maps.rs`: `maps_page_has_map_tree_and_scripts` — 200; `id="map"`, `id="region-tree"`, `/maps/assets/maplibre-gl.js`, `/static/maps.js`, атрибуция, `aria-current="page"` у `/ui/maps`.
  - `ui_menu.rs`: семь пунктов, клавиши уникальны, `/ui/maps` → `m`.
  - `maps.test.js`: `toggleRegion` (три случая выше), `formatBytes(1_800_000_000)` → `"1,8 ГБ"`, `confirmText` содержит размер.
- [ ] **Step 2: Запустить** `cargo test -p rustmad-core --test ui_maps --test ui_menu --test maps_js` → FAIL.
- [ ] **Step 3: Реализовать** страницу, `maps.js`, пункт меню; копию меню в `nginx.conf`.
- [ ] **Step 4: Запустить** `cargo test -p rustmad-core`, `sh installer/tests/run.sh` → PASS.
- [ ] **Step 5: Commit** `feat(maps): «Карты» tab — offline MapLibre map, region tree with zoom, estimate and confirmed download, live state`

### Task 11: Установка: служба maps в установщике, versatiles, ассеты

**Files:**
- Create: `deploy/rustmad-maps/freebsd/provision.sh` (по образцу `deploy/rustmad-core/freebsd/provision.sh`: `pkg_add rust`; пользователь `rustmad-maps`; сборка `rustmad-maps` из `git archive`; сборка `versatiles` той же версии, что в пробной сборке (`cargo install --locked versatiles@<версия>`), установка в `/usr/local/bin/`; каталоги `/var/db/rustmad-maps{,/tiles,/assets}`; `maps.toml` 640 `root:rustmad-maps` из `MAPS_TOML`; rc.d; `fetch-assets.sh`; `svc_up`; `rust_cleanup`)
- Create: `deploy/rustmad-maps/freebsd/rc.d/rustmad_maps` (по образцу `rc.d/rustmad`)
- Create: `deploy/rustmad-maps/fetch-assets.sh`, `deploy/rustmad-maps/assets.sha256` (`<sha256>  <путь в assets>  <url>`), `deploy/rustmad-maps/README.md` (источники и лицензии: MapLibre BSD-3; стиль, шрифты, спрайты VersaTiles — по пробной сборке; OSM — ODbL), `deploy/rustmad-maps/test-fetch-assets.sh`
- Modify: `installer/lib/deps.sh` (`SERVICES="qdrant llm kiwix sausagewiki maps core"`; порт `maps` — 8096), `installer/install.sh` (`maps)` → `provision rustmad-maps MAPS_TOML=…` с новым `maps_token`; без лимитов Sylve, как `core`), `installer/lib/config.sh` (`maps_url`, `maps_token` в `rustmad.toml`, если служба есть), `installer/tests/test-templates.sh`, `installer/tests/test-install.sh` (новая служба), `installer/README.md`

**Interfaces:**
- Produces: в `assets/`: `maplibre-gl.js`, `maplibre-gl.css`, `style/style.json`, `sprites/<имя>{,@2x}.{json,png}`, `fonts/<fontstack>/<range>.pbf`; архивы распаковываются после проверки sha256. Ядро после установки знает `maps_url = "http://<адрес джейла maps>:8096"` и `maps_token`.

- [ ] **Step 1: Тесты.** `test-fetch-assets.sh` (поддельный `fetch`: верное тело → файл на месте; неверный sha256 → код ≠ 0, файла нет; повтор при верных файлах — без загрузки). `test-templates.sh`: `maps` — порядок команд (сборка `rustmad-maps`, `versatiles`, каталоги, `maps.toml` 640, rc.d, ассеты, `svc_up`), без операций на хосте. `test-install.sh`: `maps` в списке; токен ядра и службы совпадает; токен не печатается.
- [ ] **Step 2: Запустить** `sh deploy/rustmad-maps/test-fetch-assets.sh`, `sh installer/tests/run.sh` → FAIL.
- [ ] **Step 3: Реализовать** шаблон, rc.d, скрипт ассетов, правки установщика.
- [ ] **Step 4: Запустить** оба набора, `shellcheck deploy/rustmad-maps/*.sh deploy/rustmad-maps/freebsd/*.sh installer/*.sh installer/lib/*.sh` → PASS.
- [ ] **Step 5: Commit** `feat(installer): maps service — rustmad-maps jail template, versatiles built in the jail, pinned client assets, core gets maps_url/maps_token`

### Task 12: Развёртывание и живая проверка

**Files:**
- Modify: the handoff notes (раздел «Карты 1a»), `README.md` (карты: данные, лицензии, атрибуция), `rustmad.example.toml` (`[maps]` с комментариями)

- [ ] **Step 1: Предупредить пользователя**: деплой ядра перезапускает rustmad; индексация ZIM продолжится с офсета (потеря ≤ ~10 с работы). Создать джейл карт установщиком (`installer/install.sh add maps`); обновить ядро по деплой-петле the handoff notes (+ `maps_url`, `maps_token` в `rustmad.toml` aaael).
- [ ] **Step 2: Проверить живьём** `https://rustmad.home/ui/maps`: «Обновить каталог» → дерево; `malopolskie`, zoom 14 → «Оценить» → подтвердить → регион `done`, фаза `ready`; карта Кракова видна; в журнале браузера нет внешних запросов; `curl -k https://rustmad.home/maps/tiles/10/568/351` → 200.
- [ ] **Step 3: Проверить перезапуск**: начать `poland` → `service rustmad restart` → `interrupted` → «Продолжить» → `poland` вырезан, `malopolskie` не тронут.
- [ ] **Step 4: Записать** время и размеры (регион, zoom, файл) в the handoff notes; commit `docs: maps 1a deployed — sizes, times, checks`.
