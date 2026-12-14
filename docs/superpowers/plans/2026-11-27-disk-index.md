# Дисковый индекс вместо Qdrant — план работ

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Поиск по смыслу и по словам из файлов на диске внутри `rustmad-core`, с переездом данных из Qdrant без пересчёта эмбеддингов.

**Architecture:** Перечисление `Store { Qdrant, Disk }` заменяет `QdrantClient` у всех вызывающих. `DiskIndex` хранит payload и служебные таблицы в redb, векторы — в файлах групп IVF (int8 с масштабом, чтение `pread`), слова — в tantivy. Команда `migrate-index` переносит коллекции из Qdrant и проверяет качество; переключение — настройкой `[index] backend`.

**Tech Stack:** Rust 2021, tokio, redb 5, tantivy 0.27, rust-stemmers (уже есть), std::thread::scope для k-means.

**Spec:** `docs/superpowers/specs/2026-11-26-disk-index-design.md`

## Global Constraints

- Память: RSS процесса `rustmad-core` — десятки–сотни МБ, не растёт с числом запросов. Векторы — только `pread`, без mmap.
- В простое — ноль работы: нет фоновых потоков и таймеров у `DiskIndex`.
- Не больше 4 одновременных поисков (семафор).
- IVF: до 4096 центров, `nprobe` 16 (настройка), выборка k-means 200 000, итераций 10–20.
- int8: масштаб `s = max|v|` нормированного вектора (f32, 4 байта) + 768 байт `round(v / s × 127)`.
- BM25: одно поле `body` = заголовки + текст; стандартный BM25 tantivy; токены — `lexical::tokens`.
- Сбой посреди пачки не портит индекс: redb откатывает транзакцию, хвосты файлов групп обрезаются при открытии.
- Переезд: порог dense recall@10 ≥ 0,9 против точного перебора, 50 фиксированных запросов; иначе стоп, переключения нет.
- Во время переезда записи в Qdrant запрещены: ответ «идёт переезд индекса».
- Qdrant-бэкенд остаётся рабочим; `backend = "qdrant"` по умолчанию.
- Зависимости — чистый Rust; сборка проверяется в джейле `aaaeo` (FreeBSD 15).
- TDD; тексты для людей — ASD-STE100 на русском.

## Review Focus

1. Повторный `upsert` той же точки после `delete_points` — поиск не должен вернуть её дважды (старый слот в файле группы). Тест: `disk_reupsert_after_delete_single_hit` (Task 4).
2. Обрыв процесса между дописыванием файла группы и коммитом redb — после открытия поиск не видит «сирот», новые записи не смещаются. Тест: `disk_truncates_orphan_tail_on_open` (Task 4).
3. Запрос из одних служебных слов (пустой BM25) — гибрид работает как dense, счёт 0..1. Тест: `disk_hybrid_empty_sparse_is_dense_only` (Task 5).
4. Повторный запуск `migrate-index` после сбоя — продолжает с офсета, без дублей и с тем же эталоном recall. Тест: `migrate_resumes_from_offset` (Task 8).
5. Ядро с `backend = "qdrant"` и файлом `MIGRATING` — поиск работает, любая запись отвечает «идёт переезд индекса». Тест: `qdrant_writes_blocked_while_migrating` (Task 8).

---

## Файлы

- `src/store.rs` — `Store`, делегирование, guard `MIGRATING`.
- `src/index/mod.rs` — `DiskIndex` (async-обёртка, `spawn_blocking`, семафор, карта коллекций).
- `src/index/quant.rs` — int8 с масштабом, косинус, нормировка.
- `src/index/ids.rs` — `PointId` ↔ 16 байт.
- `src/index/lists.rs` — файлы групп `lists/<k>.i8` / `.ids`: дописать, прочитать `count` записей, обрезать.
- `src/index/kmeans.rs` — обучение центров, ближайший центр, `centroids.bin`.
- `src/index/collection.rs` — одна коллекция: redb + группы + tantivy; синхронные операции.
- `src/index/bm25.rs` — схема tantivy, токенайзер, поиск, RRF.
- `src/index/migrate.rs` — переезд, эталон, отчёт.
- `data/index-check-queries.txt` — 50 запросов проверки.
- Тесты: `tests/index_quant.rs`, `tests/index_lists.rs`, `tests/index_kmeans.rs`, `tests/index_disk.rs`, `tests/index_bm25.rs`, `tests/store_contract.rs`, `tests/index_migrate.rs`.

---

### Task 1: `Store` вместо `QdrantClient` у вызывающих

**Files:**
- Create: `crates/rustmad-core/src/store.rs`
- Modify: `src/lib.rs`, `src/qdrant.rs` (добавить `scroll_series`, `QdrantError::Migrating`, `QdrantError::Io`), `src/ingest.rs:291-310,720-745`, `src/jobs.rs:70,93,550`, `src/search.rs:56-141`, `src/web/merge.rs:205`, `src/main.rs:79-85`, `src/http.rs:606`, `src/mcp.rs:268`, `src/jobs.rs:700`
- Test: `tests/store_contract.rs`

**Interfaces:**
- Produces:
  - `pub enum Store { Qdrant(QdrantClient), Disk(crate::index::DiskIndex) }` — вариант `Disk` добавляет Task 4; в Task 1 только `Qdrant`.
  - Методы `Store` (сигнатуры как у `QdrantClient`, кроме отмеченных): `ensure_collection`, `collection_schema`, `delete_collection`, `upsert`, `search(name, vector, top_k)` (без `filter`), `search_using`, `get_vectors`, `search_hybrid`, `get_points`, `set_payloads`, `delete_points`, `scroll_series(name, series: &str, limit, offset, payload_keys) -> Result<(Vec<StoredPoint>, Option<PointId>), QdrantError>`.
  - `Store::with_migrating_flag(self, path: PathBuf) -> Self` (используется в Task 8).
  - `SearchService::store(&self) -> &Store` (вместо `qdrant()`); `SearchService::new(store: Arc<Store>, embedder)`; `IngestService::new(Arc<Store>, …)`; `Ingestor::new(&Store, …)`.
  - Ошибки: тип остаётся `QdrantError` (решение: 30+ мест сопоставляют `Status { status: 404 }` для «нет коллекции»; `DiskIndex` отдаёт тот же 404). Новые варианты: `Migrating` (текст `"идёт переезд индекса"`), `Io(String)`.
  - Тексты ответов HTTP/MCP: `"vector store unavailable"` вместо `"vector store (qdrant) unavailable"`; для `Migrating` — HTTP 503 с текстом ошибки.

- [ ] **Step 1: Тест контракта на Qdrant**

`tests/store_contract.rs`: функция `async fn contract(store: &Store)` и тест `qdrant_store_contract` с `FakeQdrant`. Проверки (векторы размерности 4, коллекция `c`):
```rust
assert_eq!(store.ensure_collection("c", 4).await?, Schema::Hybrid);
store.upsert("c", vec![pt(1, [1.,0.,0.,0.], "альфа", "s1"), pt(2, [0.,1.,0.,0.], "бета", "s2")]).await?;
let hits = store.search("c", vec![1.,0.,0.,0.], 1).await?;
assert_eq!(hits[0].id, PointId::Num(1));
let (page, _) = store.scroll_series("c", "s2", 10, None, &["sources"]).await?;
assert_eq!(page.iter().map(|p| p.id.clone()).collect::<Vec<_>>(), vec![PointId::Num(2)]);
store.delete_points("c", &[PointId::Num(1)]).await?;
assert!(store.get_points("c", &[PointId::Num(1)]).await?.is_empty());
assert!(matches!(store.collection_schema("nope").await, Err(QdrantError::Status { status: 404, .. })));
```
`pt(id, v, text, series)` строит `Point` с payload `{"type":"chunk","text":text,"sources":[{"series":series,"title":text}]}` и `sparse: Some(lexical::doc_vector(text, &[text]))`. Если `FakeQdrant` не понимает фильтр `sources[].series` — дописать его разбор в `tests/common/fake_qdrant.rs`.

- [ ] **Step 2: Запуск — FAIL**

Run: `cargo test -p rustmad-core --test store_contract`
Expected: ошибка компиляции «unresolved import `rustmad_core::store`».

- [ ] **Step 3: `src/store.rs` и перевод вызывающих**

`Store` делегирует в `QdrantClient`; `scroll_series` строит фильтр `{"must":[{"key":"sources[].series","match":{"value":series}}]}` (перенос из `ingest.rs:720`). Вызывающие меняют тип и имя `qdrant()` → `store()`. Поведение не меняется.

- [ ] **Step 4: Весь набор — PASS**

Run: `cargo test -p rustmad-core 2>&1 | tail -5 && cargo clippy -p rustmad-core --all-targets -- -D warnings`
Expected: 0 failed; clippy без предупреждений.

- [ ] **Step 5: Commit** — `refactor(core): Store enum over QdrantClient; scroll_series`

---

### Task 2: Настройка `[index]`

**Files:**
- Modify: `src/config.rs`, `rustmad.example.toml`
- Test: `tests/config.rs`

**Interfaces:**
- Produces: `pub struct IndexCfg { pub backend: Backend, pub dir: PathBuf, pub nprobe: usize }`, `pub enum Backend { Qdrant, Disk }` (serde `lowercase`), поле `Config::index: IndexCfg` с `#[serde(default)]`. Умолчания: `Qdrant`, `/var/db/rustmad/index`, `16`. Переменные окружения: `RUSTMAD_INDEX_BACKEND`, `RUSTMAD_INDEX_DIR`.

- [ ] **Step 1: Тесты** `index_defaults_to_qdrant` (нет секции → `Backend::Qdrant`, `dir == "/var/db/rustmad/index"`, `nprobe == 16`), `index_disk_from_toml` (`backend = "disk"`, `dir = "/tmp/x"`), `index_backend_bad_value_is_error` (`backend = "lance"` → `Err`).
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test config index_` — Expected: FAIL (нет поля).
- [ ] **Step 3: Реализация** в `config.rs` по образцу `WebCfg`; закомментированная секция `[index]` в `rustmad.example.toml`.
- [ ] **Step 4: Run** тот же — Expected: PASS.
- [ ] **Step 5: Commit** — `feat(config): [index] backend/dir/nprobe`

---

### Task 3: Примитивы формата: int8, id, файлы групп, k-means

**Files:**
- Create: `src/index/mod.rs` (пока только `pub mod`), `src/index/quant.rs`, `src/index/ids.rs`, `src/index/lists.rs`, `src/index/kmeans.rs`
- Modify: `src/lib.rs`
- Test: `tests/index_quant.rs`, `tests/index_lists.rs`, `tests/index_kmeans.rs`

**Interfaces:**
- Produces:
  - `quant::RECORD_LEN(dim) = 4 + dim`; `quant::encode(v: &[f32]) -> Vec<u8>` (нормирует, пишет `s` LE + int8); `quant::decode(rec: &[u8]) -> Vec<f32>` (нормированный вектор); `quant::dot(q: &[f32], rec: &[u8]) -> f32` (q нормирован; результат — косинус); `quant::normalize(v: &mut [f32])`.
  - `ids::encode(&PointId) -> Result<[u8;16], QdrantError>` (UUID → 16 байт; `Num(n)` → 8 нулей + `n` BE); `ids::decode([u8;16]) -> PointId` (первые 8 байт нули → `Num`).
  - `lists::Lists::open(dir: &Path, dim: usize) -> io::Result<Lists>`; `append(&self, k: u32, recs: &[(/*id*/[u8;16], /*rec*/Vec<u8>)]) -> io::Result<u64 /*первый слот*/>` (с `sync_data`); `read(&self, k: u32, count: u64) -> io::Result<(Vec<[u8;16]>, Vec<u8>)>` (`pread` через `FileExt::read_exact_at`, без mmap); `truncate(&self, k: u32, count: u64)`; `rewrite(&self, k, keep: impl Fn(u64)->bool) -> io::Result<u64>` (сжатие во временный файл + `rename`).
  - `kmeans::train(sample: &[f32], dim: usize, k: usize, iters: usize, seed: u64) -> Vec<f32>` (центры нормированы, сферический k-means, потоки `std::thread::scope` по `available_parallelism`); `kmeans::nearest(centroids: &[f32], dim, v: &[f32]) -> u32`; `kmeans::top_n(centroids, dim, q, n) -> Vec<u32>`; `kmeans::save(path, &[f32], dim)` / `load(path) -> (Vec<f32>, dim)`; `kmeans::k_for(n: u64) -> usize = clamp(n / 2048, 1, 4096)`.

- [ ] **Step 1: Тесты**
  - `quant_roundtrip_cosine_close`: случайный вектор 768 → `dot(normalize(v), encode(v)) > 0.999`.
  - `quant_small_components_keep_precision`: вектор с компонентами ≤ 0.01 и одной 0.05 → косинус восстановленного с исходным > 0.99 (ловит формулу `× 127` без масштаба).
  - `quant_zero_vector_no_nan`: нулевой вектор → `dot` возвращает `0.0`, не NaN.
  - `ids_roundtrip_uuid_and_num`: оба вида туда-обратно равны.
  - `lists_append_read_truncate`: дописать 3 записи в группу 5, прочитать `count=2` → 2 id в порядке; `truncate(5,1)`, размер файла = 1 × `RECORD_LEN`.
  - `lists_rewrite_drops_marked`: 4 записи, `keep = |slot| slot != 1` → прочитано 3, порядок id сохранён.
  - `kmeans_separates_clusters`: 3 облака точек вокруг осей e0/e1/e2 (dim 8, по 100 точек), `k=3` → у каждой точки облака один и тот же `nearest`, у разных облаков — разные.
  - `kmeans_k_for_bounds`: `k_for(0)==1`, `k_for(50_000)==24`, `k_for(8_400_000)==4096`, `k_for(u64::MAX)==4096`.
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test index_quant --test index_lists --test index_kmeans` — Expected: FAIL (нет модулей).
- [ ] **Step 3: Реализация** по сигнатурам выше. Начальные центры k-means — k случайных точек выборки (ГПСЧ с `seed`, без новой зависимости: xorshift). Пустой кластер — взять случайную точку выборки.
- [ ] **Step 4: Run** тот же — Expected: PASS.
- [ ] **Step 5: Commit** — `feat(index): int8+scale, ids, IVF list files, k-means`

---

### Task 4: `DiskIndex`: запись, чтение, dense-поиск, восстановление после сбоя

**Files:**
- Create: `src/index/collection.rs`
- Modify: `src/index/mod.rs`, `src/store.rs` (вариант `Disk`), `Cargo.toml` (`redb = "5"`)
- Test: `tests/index_disk.rs`, `tests/store_contract.rs` (тест `disk_store_contract`)

**Interfaces:**
- Consumes: Task 3 целиком; `QdrantError` (Task 1).
- Produces:
  - `DiskIndex::open(dir: PathBuf, nprobe: usize) -> Result<DiskIndex, QdrantError>`; `Clone` (внутри `Arc`). Все методы `Store` из Task 1 с теми же сигнатурами; каждый — `spawn_blocking` над `Collection`. Нет каталога коллекции → `QdrantError::Status { status: 404, body: "collection not found" }`.
  - `Collection` (синхронный): `create(dir, dim)`, `open(dir)`, методы-аналоги.
  - redb `meta.redb`, таблицы: `points: &[u8;16] → (list u32, slot u64, payload JSON bytes)`; `series: (&str, &[u8;16]) → ()`; `lists: u32 → (count u64, dead u64)`; `config: &str → &[u8]` (`dim`, `nlist`, `format=1`, `scroll_offset` — для Task 8).
  - `DiskIndex::search_dense(name, q, top_k) -> Vec<Hit>` — общий для `search` и `search_using` (параметры `using`/`rescore` игнорируются).
  - Пока коллекция не обучена: `nlist = 1`, все точки в группе 0 (обучение — Task 6).

Алгоритмы:
- `upsert`: под `Mutex` записи коллекции; для каждой точки: есть в `points` → заменить payload (вектор не трогать); нет → `kmeans::nearest` (или 0), собрать по группам, `lists.append`, затем одна транзакция redb: `points`, `series` (по каждому `sources[].series`), `lists.count`. Порядок «файл → fsync → коммит» обязателен.
- `open`: для каждой группы, если длина файла > `count × RECORD_LEN` — `truncate` до `count`.
- `search_dense`: `top_n` центров (`nprobe`) → чтение групп → `dot` → куча top `4 × top_k` → проверка в `points`: точка есть и `(list, slot)` совпадают, иначе пропуск → первые `top_k` с payload.
- `delete_points`: удалить из `points` и `series`, `lists.dead += 1`.
- `set_payloads`: слить ключи верхнего уровня в payload; если меняется `sources` — пересобрать строки `series` точки.
- `scroll_series`: диапазон `series` по префиксу серии, сортировка по id; `offset` — id, с которого начать.
- `get_vectors`: `pread` одной записи по `(list, slot)` → `quant::decode`.
- `collection_schema` → всегда `Schema::Hybrid`; `ensure_collection` проверяет `dim` (`DimMismatch`).

- [ ] **Step 1: Тесты** (`tempdir` в `std::env::temp_dir()` с уникальным именем; помощник в тесте)
  - `disk_store_contract`: тот же `contract()` из Task 1 на `Store::Disk`.
  - `disk_reupsert_after_delete_single_hit`: upsert id A, delete A, upsert A с тем же вектором → `search` топ-5 содержит A ровно один раз.
  - `disk_truncates_orphan_tail_on_open`: upsert 2 точки; дописать в `lists/0.i8` и `.ids` лишнюю запись вручную (`lists.append` без redb); переоткрыть → поиск возвращает 2 точки; новый upsert → 3 точки, слоты корректны (`get_vectors` нового id ≈ его вектор, косинус > 0.99).
  - `disk_upsert_existing_keeps_vector`: upsert A с вектором e0 и payload p1; upsert A с вектором e1 и payload p2 → `get_points` даёт p2, `get_vectors` ≈ e0.
  - `disk_set_payloads_updates_series`: точка с `sources` серии s1; `set_payloads` с `sources` серии s2 → `scroll_series(s1)` пусто, `scroll_series(s2)` = [A].
  - `disk_scroll_series_pages`: 5 точек серии s → `limit 2` даёт 2+2+1 и `None` в конце, без повторов.
  - `disk_dim_mismatch`: `ensure_collection("c",4)`, затем `("c",8)` → `Err(DimMismatch)`.
  - `disk_missing_collection_is_404`: `search` по `"nope"` → `Status { status: 404 }`.
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test index_disk --test store_contract` — Expected: FAIL (нет `DiskIndex`).
- [ ] **Step 3: Реализация** по разделу «Алгоритмы».
- [ ] **Step 4: Run** тот же — Expected: PASS. Затем весь набор и clippy — 0 failed.
- [ ] **Step 5: Commit** — `feat(index): DiskIndex storage, dense search, crash-safe append`

---

### Task 5: BM25 на tantivy и гибрид

**Files:**
- Create: `src/index/bm25.rs`
- Modify: `src/index/collection.rs`, `src/index/mod.rs`, `Cargo.toml` (`tantivy = "0.27"`)
- Test: `tests/index_bm25.rs`

**Interfaces:**
- Consumes: `lexical::tokens` (существующий), `Collection` (Task 4).
- Produces:
  - `Bm25::create(dir)`, `Bm25::open(dir)`; `add(&mut self, id: [u8;16], body: &str)`; `delete(&mut self, id)`; `commit(&mut self)`; `search(&self, query: &str, n: usize) -> Vec<([u8;16], f32)>`.
  - Схема: `id` — `BytesField` (INDEXED | STORED), `body` — текст с токенайзером `"rustmad"` (обёртка над `lexical::tokens`), без хранения.
  - `body` = все `sources[].title` через перевод строки + `text` из payload.
  - `DiskIndex::search_hybrid(name, dense, _sparse, top_k, prefetch)` — `_sparse` не используется; текст запроса для BM25 берётся из нового параметра. Решение: `Store::search_hybrid` получает дополнительный аргумент `query: &str`; `SearchService::search` его передаёт; `QdrantClient` его игнорирует.
  - RRF: `score(id) = Σ 1 / (2 + rank)`, `rank` с 0, по спискам dense (`prefetch`) и BM25 (`prefetch`). Пустой список токенов запроса → только dense. Так первое место даёт 0,5, как у Qdrant, и нормировка в `search.rs:174-186` не меняется.
  - Семафор поисков: `tokio::sync::Semaphore` на 4 разрешения в `DiskIndex`, берётся в `search`, `search_using`, `search_hybrid`.
  - Писатель tantivy: один на коллекцию, бюджет 50 МБ, коммит в конце каждого `upsert`/`delete_points` (после коммита redb). Сбой между коммитами: при `open` сверить — точки без документа не критичны (найдутся dense-поиском); документ без точки отбрасывается проверкой в `points`.

- [ ] **Step 1: Тесты**
  - `disk_bm25_finds_by_stem`: точка с текстом «звёздная навигация по Полярной», запрос «навигации» → BM25 первым возвращает её id.
  - `disk_bm25_title_counts`: точка A: заголовок «Секстант», текст без слова; точка B: без слова → запрос «секстант» находит A.
  - `disk_hybrid_rrf_first_place_half`: одна точка, совпадение по обоим спискам → `search_hybrid` счёт = 1.0 до нормировки (0,5 + 0,5).
  - `disk_hybrid_empty_sparse_is_dense_only`: запрос «и в на» → результат = dense топ, счёт первого = 0,5.
  - `disk_delete_removes_from_bm25`: delete A → запрос по её слову A не возвращает.
  - `disk_search_semaphore_limits_to_4`: 8 одновременных поисков; счётчик активных внутри (тестовый хук `DiskIndex::active_searches()`) не превышает 4.
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test index_bm25` — Expected: FAIL.
- [ ] **Step 3: Реализация.** Чтение tantivy — стандартный `MmapDirectory` (по дизайну; замена на `pread` — только если замер Task 9 покажет рост RSS).
- [ ] **Step 4: Run** тот же, весь набор, clippy — PASS / 0 failed.
- [ ] **Step 5: Commit** — `feat(index): tantivy BM25 and RRF hybrid with search semaphore`

---

### Task 6: Обучение центров, перестройка, сжатие групп

**Files:**
- Modify: `src/index/collection.rs`, `src/index/mod.rs`, `src/main.rs` (подкоманда `rebuild-index`)
- Test: `tests/index_disk.rs`

**Interfaces:**
- Consumes: `kmeans::*`, `lists::*` (Task 3).
- Produces:
  - `Collection::rebuild(&self, sample_max: usize /*200_000*/, iters: usize /*15*/)` — выборка (первые `sample_max` по порядку id в `points`: id — хеш содержимого, порядок случаен), `k = k_for(n)`, обучение, новые группы в `lists.new/`, затем одна транзакция redb с новыми `(list, slot)` и `nlist`, `rename` каталогов, `centroids.bin`.
  - Автообучение: в `upsert`, когда `nlist == 1` и число точек ≥ 50 000 — `rebuild` после коммита пачки.
  - Сжатие: после `delete_points`, группа с `dead > count / 5` → `lists.rewrite` и обновление слотов в одной транзакции.
  - `DiskIndex::rebuild(name) -> Result<(), QdrantError>`.
  - CLI: `rustmad-core rebuild-index [--collection NAME] [CONFIG]` — без `--collection` все коллекции из `<dir>`. Разбор аргументов: первый аргумент `rebuild-index` или `migrate-index` → подкоманда; иначе путь конфига, как сейчас.

- [ ] **Step 1: Тесты**
  - `disk_rebuild_keeps_all_points`: 3 облака × 300 точек (dim 8); `Collection::rebuild_with_k(3, 10)` (`rebuild` вызывает его с `k_for(n)`); после — каждый id находится `search` своим вектором первым; `nlist == 3`.
  - `disk_compaction_after_deletes`: 10 точек в группе, удалить 3 → файл группы содержит 7 записей; поиск находит оставшиеся 7.
  - `disk_auto_train_threshold`: порог — константа `AUTO_TRAIN_AT = 50_000`; тест через `Collection::with_auto_train_at(20)` — после 20 точек `nlist > 1`.
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test index_disk rebuild compaction auto_train` — Expected: FAIL.
- [ ] **Step 3: Реализация.**
- [ ] **Step 4: Run** тот же, весь набор — PASS.
- [ ] **Step 5: Commit** — `feat(index): k-means training, rebuild-index, list compaction`

---

### Task 7: Выбор бэкенда при старте

**Files:**
- Modify: `src/main.rs:79-85`, `src/services.rs` (статус служб: при `disk` строка «индекс: диск» вместо проверки Qdrant)
- Test: `tests/store_contract.rs`

**Interfaces:**
- Consumes: `IndexCfg` (Task 2), `DiskIndex::open` (Task 4).
- Produces: `pub fn store_from_config(cfg: &Config) -> Result<Store, QdrantError>` в `src/store.rs`. `Disk` — открывает `DiskIndex` и удаляет `<dir>/MIGRATING`, если он есть. `Qdrant` — `QdrantClient::new(&cfg.qdrant_url)` с `with_migrating_flag(<dir>/MIGRATING)`. Один `Store` (в `Arc`) для поиска и индексации — у `DiskIndex` один писатель.

- [ ] **Step 1: Тесты** `store_from_config_disk_clears_migrating` (создать `MIGRATING`, backend disk → файла нет, `Store::Disk`); `store_from_config_qdrant_default` (`Store::Qdrant`).
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test store_contract store_from_config` — Expected: FAIL.
- [ ] **Step 3: Реализация**: один `Arc<Store>` передаётся в `SearchService::new` и `IngestService::new`.
- [ ] **Step 4: Run** весь набор и clippy — 0 failed.
- [ ] **Step 5: Commit** — `feat(core): choose index backend from [index] config`

---

### Task 8: Переезд `migrate-index`

**Files:**
- Create: `src/index/migrate.rs`, `crates/rustmad-core/data/index-check-queries.txt`
- Modify: `src/qdrant.rs` (`scroll_vectors`), `src/store.rs` (guard), `src/main.rs`
- Test: `tests/index_migrate.rs`, `tests/store_contract.rs`

**Interfaces:**
- Consumes: `Store`, `DiskIndex`, `Collection::rebuild` (Task 6), `Embedder::embed_query`.
- Produces:
  - `QdrantClient::scroll_vectors(name, limit, offset: Option<PointId>) -> Result<(Vec<(PointId, Vec<f32>, Value)>, Option<PointId>), QdrantError>` — все точки, `with_vector: ["dense"]` (гибрид) или `true` (dense-схема), `with_payload: true`.
  - `QdrantClient::list_collections() -> Result<Vec<String>, QdrantError>`; `QdrantClient::count_points(name) -> Result<u64, QdrantError>` (`points_count` из `GET /collections/{name}`).
  - Guard: `Store::Qdrant` с флагом — `upsert`, `set_payloads`, `delete_points`, `delete_collection`, `ensure_collection` (создание) при существующем файле флага → `Err(QdrantError::Migrating)`. Чтение не блокируется.
  - `pub async fn migrate(qdrant: &QdrantClient, disk: &DiskIndex, embedder: &Embedder, queries: &[String], only: Option<&str>, report: &mut dyn Write) -> Result<MigrateReport, QdrantError>`.
  - `pub struct MigrateReport { pub collection: String, pub points: u64, pub recall_at_10: f32, pub hybrid_overlap_at_10: f32, pub passed: bool }` (по коллекции; функция возвращает `Vec<MigrateReport>`).
  - CLI: `rustmad-core migrate-index --from-qdrant [--collection NAME] [CONFIG]`. Выход 0 — все коллекции прошли порог; 1 — нет (отчёт в stdout).

Алгоритм `migrate` для коллекции:
1. Создать `<dir>/MIGRATING` (если нет). Векторы 50 запросов — `embed_query`, нормировать.
2. Если в `config` коллекции нет `nlist` > 1 и нет `scroll_offset`: проход-выборка — первые 200 000 точек `scroll_vectors` → `kmeans::train` с `k_for(число точек Qdrant)` → `centroids.bin`. Число точек — `count_points`.
3. Основной проход пачками по 1000 от `scroll_offset`: `upsert` в `DiskIndex` (BM25 строится там же); эталон — для каждого из 50 запросов держать топ-10 по точному косинусу полных float-векторов. После пачки в одной транзакции redb: `scroll_offset` и эталон (JSON, 50 × 10 пар id/счёт).
4. Конец: dense-поиск `DiskIndex` по 50 векторам, recall@10 к эталону, среднее. Для отчёта — `search_hybrid` Qdrant и `DiskIndex` по тем же 50 запросам, доля общих id в топ-10.
5. `passed = recall_at_10 >= 0.9`. Не прошла хоть одна коллекция — удалить `MIGRATING`, выход 1. Все прошли — флаг остаётся до старта ядра с `backend = "disk"` (Task 7).

- [ ] **Step 1: Тесты** (FakeQdrant с 2 коллекциями по 500 точек dim 8, `FakeEmbeddings`)
  - `migrate_copies_all_points_and_payload`: после `migrate` — `get_points` в `DiskIndex` по всем id совпадает с payload FakeQdrant; отчёты по обеим коллекциям, `passed == true`.
  - `migrate_resumes_from_offset`: упасть после 2 пачек (тестовый хук `MigrateHooks::fail_after_batches(2)`, пачка 100) → повторный `migrate` без хука: число точек = 500, дублей нет, `recall_at_10` равен значению из прогона без сбоя.
  - `migrate_gate_fails_below_threshold`: `nprobe = 1` и 10 центров на равномерных данных → `recall < 0.9`, `passed == false`, файла `MIGRATING` нет.
  - `qdrant_writes_blocked_while_migrating`: `Store::Qdrant` с флагом, файл есть → `upsert` = `Err(Migrating)`, `search` работает; HTTP `POST /ingest` отвечает 503 с текстом «идёт переезд индекса».
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test index_migrate --test store_contract migrating` — Expected: FAIL.
- [ ] **Step 3: Реализация.** Файл `data/index-check-queries.txt`: 50 запросов, по одному в строке, смесь русского и английского по темам библиотеки (вики, навигация, электроника, медицина, история и т.п.); загружается через `include_str!`.
- [ ] **Step 4: Run** тот же, весь набор, clippy — PASS / 0 failed.
- [ ] **Step 5: Commit** — `feat(index): migrate-index from Qdrant with resume and recall gate`

---

### Task 9: Сборка во FreeBSD, документация

**Files:**
- Modify: the handoff notes, `README.md`, `docs/disk-index.md` (новый), `installer/lib/config.sh` (ключ `[index]` не пишется — ядро по умолчанию на Qdrant; только комментарий в шаблоне, если он есть)
- Test: сборка и тесты в `aaaeo`

- [ ] **Step 1: Сборка в `aaaeo`** — синхронизировать исходники в `/root/rustmad-src` и выполнить `cargo build --release -p rustmad-core && cargo test -p rustmad-core --test index_disk --test index_bm25`. Expected: `Finished`, 0 failed.
- [ ] **Step 2: Замер памяти на синтетике** — тестовый бинарь `cargo test --release -p rustmad-core --test index_disk -- --ignored disk_rss_bench`: 200 000 случайных точек dim 768, 1000 поисков; печать RSS до и после (через `libc::getrusage`). Expected: рост RSS после первых 100 поисков < 50 МБ. Если больше из-за tantivy — записать в ledger и сделать `Directory` на `pread` отдельной задачей.
- [ ] **Step 3: `docs/disk-index.md`** — как запустить переезд, что значит отчёт, как переключиться и откатиться (текст из раздела «Переезд с Qdrant» дизайна). HANDOFF: раздел «Дисковый индекс», состояние «не развёрнуто».
- [ ] **Step 4: Commit** — `docs: disk index migration and rollback`

Живой переезд на `aaael` — после слияния, с согласия пользователя, отдельным шагом (не в этом плане).
