//! Одна коллекция дискового индекса: redb (payload, место вектора, серии,
//! счётчики групп), файлы групп IVF, центры и BM25. Все операции синхронные
//! (вызывать в `spawn_blocking`). Один писатель: замок `write`.
//!
//! Смена раскладки файлов (перестройка, сжатие группы) — в две фазы:
//! новые файлы `.new` → транзакция redb с новыми местами и меткой `swap:…`
//! → `rename` → снятие метки. При открытии метка доводит смену до конца,
//! а `.new` без метки удаляются.

use crate::index::bm25::{body_of, Bm25};
use crate::index::lists::Lists;
use crate::index::{ids, kmeans, quant};
use crate::qdrant::{Hit, Point, PointId, QdrantError, StoredPoint};
use redb::{Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

/// id → payload JSON.
const POINTS: TableDefinition<[u8; 16], &[u8]> = TableDefinition::new("points");
/// id → (группа, слот) вектора.
const LOC: TableDefinition<[u8; 16], (u32, u64)> = TableDefinition::new("loc");
/// (серия, id) → ().
const SERIES: TableDefinition<(&str, [u8; 16]), ()> = TableDefinition::new("series");
/// группа → (записей в файле, удалённых).
const LISTS: TableDefinition<u32, (u64, u64)> = TableDefinition::new("lists");
/// служебные ключи: `dim`, `nlist`, `format`, `scroll_offset`, метки `swap:…`.
const CONFIG: TableDefinition<&str, &[u8]> = TableDefinition::new("config");

const FORMAT: u64 = 1;
/// Кэш страниц redb. По умолчанию у redb 1 ГиБ — слишком много для цели по RSS.
const DB_CACHE: usize = 32 * 1024 * 1024;
/// Порог автообучения: коллекция с одной группой обучается после стольких точек.
pub const AUTO_TRAIN_AT: u64 = 50_000;
/// Выборка для k-means.
pub const SAMPLE_MAX: usize = 200_000;
/// Итерации k-means.
pub const TRAIN_ITERS: usize = 15;
const SEED: u64 = 0x5eed_1df0;
const SWAP_LISTS: &str = "swap:lists";

/// id и запись вектора.
type Record = ([u8; 16], Vec<u8>);

pub(crate) fn io<E: std::fmt::Display>(e: E) -> QdrantError {
    QdrantError::Io(e.to_string())
}

fn decode_err(e: serde_json::Error) -> QdrantError {
    QdrantError::Decode(e.to_string())
}

pub struct Collection {
    dir: PathBuf,
    db: Database,
    lists: Lists,
    dim: usize,
    /// Центры групп; пусто — одна группа 0 (коллекция не обучена).
    centroids: RwLock<Vec<f32>>,
    write: Mutex<()>,
    /// Поиск — чтение, смена файлов групп — запись.
    layout: RwLock<()>,
    bm25: Mutex<Bm25>,
    auto_train_at: u64,
}

fn u64_bytes(n: u64) -> [u8; 8] {
    n.to_le_bytes()
}

fn read_u64(b: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[..8]);
    u64::from_le_bytes(a)
}

/// Серии из `sources[].series` payload.
fn series_of(payload: &Value) -> BTreeSet<String> {
    payload["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["series"].as_str().map(String::from))
        .collect()
}

fn select_keys(payload: Value, keys: &[&str]) -> Value {
    let Value::Object(m) = payload else {
        return Value::Object(Map::new());
    };
    Value::Object(
        m.into_iter()
            .filter(|(k, _)| keys.contains(&k.as_str()))
            .collect(),
    )
}

fn rename_if_exists(from: &Path, to: &Path) -> Result<(), QdrantError> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io(e)),
    }
}

fn remove_dir_if_exists(p: &Path) -> Result<(), QdrantError> {
    match std::fs::remove_dir_all(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io(e)),
    }
}

impl Collection {
    pub fn create(dir: &Path, dim: usize) -> Result<Collection, QdrantError> {
        std::fs::create_dir_all(dir).map_err(io)?;
        let db = Database::builder()
            .set_cache_size(DB_CACHE)
            .create(dir.join("meta.redb"))
            .map_err(io)?;
        let tx = db.begin_write().map_err(io)?;
        {
            let mut c = tx.open_table(CONFIG).map_err(io)?;
            c.insert("dim", u64_bytes(dim as u64).as_slice())
                .map_err(io)?;
            c.insert("nlist", u64_bytes(1).as_slice()).map_err(io)?;
            c.insert("format", u64_bytes(FORMAT).as_slice())
                .map_err(io)?;
            tx.open_table(POINTS).map_err(io)?;
            tx.open_table(LOC).map_err(io)?;
            tx.open_table(SERIES).map_err(io)?;
            tx.open_table(LISTS).map_err(io)?;
        }
        tx.commit().map_err(io)?;
        Self::finish_open(dir, db)
    }

    pub fn open(dir: &Path) -> Result<Collection, QdrantError> {
        let db = Database::builder()
            .set_cache_size(DB_CACHE)
            .open(dir.join("meta.redb"))
            .map_err(io)?;
        Self::finish_open(dir, db)
    }

    /// Порог автообучения (для проверок; по умолчанию `AUTO_TRAIN_AT`).
    pub fn with_auto_train_at(mut self, n: u64) -> Self {
        self.auto_train_at = n;
        self
    }

    fn config_u64(db: &Database, key: &str) -> Result<u64, QdrantError> {
        let tx = db.begin_read().map_err(io)?;
        let c = tx.open_table(CONFIG).map_err(io)?;
        let v = c.get(key).map_err(io)?.map(|v| read_u64(v.value()));
        Ok(v.unwrap_or(0))
    }

    fn swap_keys(db: &Database) -> Result<Vec<String>, QdrantError> {
        let tx = db.begin_read().map_err(io)?;
        let c = tx.open_table(CONFIG).map_err(io)?;
        let mut out = Vec::new();
        for r in c.range("swap:".."swap;").map_err(io)? {
            out.push(r.map_err(io)?.0.value().to_string());
        }
        Ok(out)
    }

    fn remove_config(db: &Database, keys: &[String]) -> Result<(), QdrantError> {
        if keys.is_empty() {
            return Ok(());
        }
        let tx = db.begin_write().map_err(io)?;
        {
            let mut c = tx.open_table(CONFIG).map_err(io)?;
            for k in keys {
                c.remove(k.as_str()).map_err(io)?;
            }
        }
        tx.commit().map_err(io)
    }

    /// Вторая фаза перестройки: `lists.new` → `lists`, `centroids.new` → `centroids.bin`.
    fn finish_dir_swap(dir: &Path) -> Result<(), QdrantError> {
        let (cur, new, old) = (
            dir.join("lists"),
            dir.join("lists.new"),
            dir.join("lists.old"),
        );
        if new.exists() {
            if cur.exists() {
                remove_dir_if_exists(&old)?;
                std::fs::rename(&cur, &old).map_err(io)?;
            }
            std::fs::rename(&new, &cur).map_err(io)?;
        }
        rename_if_exists(&dir.join("centroids.new"), &dir.join("centroids.bin"))?;
        remove_dir_if_exists(&old)
    }

    fn finish_open(dir: &Path, db: Database) -> Result<Collection, QdrantError> {
        let dim = Self::config_u64(&db, "dim")? as usize;
        // Доводим или откатываем незаконченную смену файлов.
        let swaps = Self::swap_keys(&db)?;
        if swaps.iter().any(|k| k == SWAP_LISTS) {
            Self::finish_dir_swap(dir)?;
        } else {
            remove_dir_if_exists(&dir.join("lists.new"))?;
            match std::fs::remove_file(dir.join("centroids.new")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
                _ => {}
            }
        }
        let lists = Lists::open(&dir.join("lists"), dim).map_err(io)?;
        for k in &swaps {
            if let Some(g) = k.strip_prefix("swap:").and_then(|g| g.parse::<u32>().ok()) {
                lists.swap_new(g).map_err(io)?;
            }
        }
        lists.drop_all_new().map_err(io)?;
        Self::remove_config(&db, &swaps)?;

        let nlist = Self::config_u64(&db, "nlist")?.max(1) as u32;
        let counts: HashMap<u32, u64> = {
            let tx = db.begin_read().map_err(io)?;
            let l = tx.open_table(LISTS).map_err(io)?;
            let mut counts = HashMap::new();
            for r in l.range(..).map_err(io)? {
                let (k, v) = r.map_err(io)?;
                counts.insert(k.value(), v.value().0);
            }
            counts
        };
        // Хвосты без коммита redb (сбой посреди пачки) обрезаются.
        for k in 0..nlist {
            let count = counts.get(&k).copied().unwrap_or(0);
            if lists.len(k).map_err(io)? > count {
                lists.truncate(k, count).map_err(io)?;
            }
        }
        let cpath = dir.join("centroids.bin");
        let centroids = if nlist > 1 {
            kmeans::load(&cpath).map_err(io)?.0
        } else {
            Vec::new()
        };
        let bm25 = Bm25::open(&dir.join("bm25"))?;
        Ok(Collection {
            dir: dir.to_path_buf(),
            db,
            lists,
            dim,
            centroids: RwLock::new(centroids),
            write: Mutex::new(()),
            layout: RwLock::new(()),
            bm25: Mutex::new(bm25),
            auto_train_at: AUTO_TRAIN_AT,
        })
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn nlist(&self) -> usize {
        let c = self.centroids.read().unwrap();
        (c.len() / self.dim.max(1)).max(1)
    }

    /// Число точек.
    pub fn len(&self) -> Result<u64, QdrantError> {
        let tx = self.db.begin_read().map_err(io)?;
        tx.open_table(LOC).map_err(io)?.len().map_err(io)
    }

    pub fn is_empty(&self) -> Result<bool, QdrantError> {
        Ok(self.len()? == 0)
    }

    fn group_of(&self, v: &[f32]) -> u32 {
        let c = self.centroids.read().unwrap();
        if c.is_empty() {
            0
        } else {
            kmeans::nearest(&c, self.dim, v)
        }
    }

    fn check_dim(&self, v: &[f32]) -> Result<(), QdrantError> {
        if v.len() != self.dim {
            return Err(QdrantError::DimMismatch {
                collection: self.dir.display().to_string(),
                expected: self.dim as u64,
                actual: v.len() as u64,
            });
        }
        Ok(())
    }

    /// Новые точки — в файлы групп (с fsync), затем одна транзакция redb.
    /// Существующая точка — только замена payload (тот же id — тот же текст).
    pub fn upsert(&self, points: Vec<Point>) -> Result<(), QdrantError> {
        let _w = self.write.lock().unwrap();
        let tx = self.db.begin_write().map_err(io)?;
        let mut docs: Vec<([u8; 16], String)> = Vec::new();
        {
            let mut pts = tx.open_table(POINTS).map_err(io)?;
            let mut loc = tx.open_table(LOC).map_err(io)?;
            let mut ser = tx.open_table(SERIES).map_err(io)?;
            let mut lst = tx.open_table(LISTS).map_err(io)?;
            // Новые точки пачки: id, группа, запись вектора, payload.
            let mut fresh: Vec<([u8; 16], u32, Vec<u8>, Value)> = Vec::new();
            let mut fresh_pos: HashMap<[u8; 16], usize> = HashMap::new();
            for p in points {
                let id = ids::encode(&p.id)?;
                if let Some(&i) = fresh_pos.get(&id) {
                    fresh[i].3 = p.payload;
                    continue;
                }
                if loc.get(&id).map_err(io)?.is_some() {
                    let old: Value = match pts.get(&id).map_err(io)? {
                        Some(g) => serde_json::from_slice(g.value()).map_err(decode_err)?,
                        None => Value::Null,
                    };
                    for s in series_of(&old) {
                        ser.remove((s.as_str(), id)).map_err(io)?;
                    }
                    for s in series_of(&p.payload) {
                        ser.insert((s.as_str(), id), ()).map_err(io)?;
                    }
                    let bytes = serde_json::to_vec(&p.payload).map_err(io)?;
                    pts.insert(&id, bytes.as_slice()).map_err(io)?;
                    docs.push((id, body_of(&p.payload)));
                } else {
                    self.check_dim(&p.vector)?;
                    let k = self.group_of(&p.vector);
                    fresh_pos.insert(id, fresh.len());
                    fresh.push((id, k, quant::encode(&p.vector), p.payload));
                }
            }
            let mut by_group: HashMap<u32, Vec<usize>> = HashMap::new();
            for (i, f) in fresh.iter().enumerate() {
                by_group.entry(f.1).or_default().push(i);
            }
            for (k, members) in by_group {
                let (count, dead) = lst.get(k).map_err(io)?.map(|g| g.value()).unwrap_or((0, 0));
                if self.lists.len(k).map_err(io)? != count {
                    self.lists.truncate(k, count).map_err(io)?;
                }
                let recs: Vec<([u8; 16], Vec<u8>)> = members
                    .iter()
                    .map(|&i| (fresh[i].0, std::mem::take(&mut fresh[i].2)))
                    .collect();
                let first = self.lists.append(k, &recs).map_err(io)?;
                for (j, &i) in members.iter().enumerate() {
                    let (id, _, _, payload) = &fresh[i];
                    for s in series_of(payload) {
                        ser.insert((s.as_str(), *id), ()).map_err(io)?;
                    }
                    let bytes = serde_json::to_vec(payload).map_err(io)?;
                    docs.push((*id, body_of(payload)));
                    pts.insert(id, bytes.as_slice()).map_err(io)?;
                    loc.insert(id, (k, first + j as u64)).map_err(io)?;
                }
                lst.insert(k, (first + members.len() as u64, dead))
                    .map_err(io)?;
            }
        }
        tx.commit().map_err(io)?;
        {
            let mut bm = self.bm25.lock().unwrap();
            for (id, body) in docs {
                bm.add(id, &body)?;
            }
            bm.commit()?;
        }
        if self.centroids.read().unwrap().is_empty() && self.len()? >= self.auto_train_at {
            // Не меньше 2 групп: иначе обучение не меняет раскладку.
            let k = kmeans::k_for(self.len()?).max(2);
            self.rebuild_locked(k, TRAIN_ITERS, SAMPLE_MAX)?;
        }
        Ok(())
    }

    pub fn get_points(&self, ids_: &[PointId]) -> Result<Vec<StoredPoint>, QdrantError> {
        let tx = self.db.begin_read().map_err(io)?;
        let pts = tx.open_table(POINTS).map_err(io)?;
        let mut out = Vec::new();
        for id in ids_ {
            let key = ids::encode(id)?;
            if let Some(g) = pts.get(&key).map_err(io)? {
                out.push(StoredPoint {
                    id: id.clone(),
                    payload: serde_json::from_slice(g.value()).map_err(decode_err)?,
                });
            }
        }
        Ok(out)
    }

    pub fn get_vectors(
        &self,
        ids_: &[PointId],
    ) -> Result<Vec<(PointId, Vec<f32>, Value)>, QdrantError> {
        let _l = self.layout.read().unwrap();
        let tx = self.db.begin_read().map_err(io)?;
        let pts = tx.open_table(POINTS).map_err(io)?;
        let loc = tx.open_table(LOC).map_err(io)?;
        let mut out = Vec::new();
        for id in ids_ {
            let key = ids::encode(id)?;
            let Some((l, s)) = loc.get(&key).map_err(io)?.map(|g| g.value()) else {
                continue;
            };
            let payload = match pts.get(&key).map_err(io)? {
                Some(g) => serde_json::from_slice(g.value()).map_err(decode_err)?,
                None => Value::Null,
            };
            let rec = self.lists.read_one(l, s).map_err(io)?;
            out.push((id.clone(), quant::decode(&rec), payload));
        }
        Ok(out)
    }

    /// Ids in key order after `after` (exclusive); the second value is the `after`
    /// of the next page, `None` on the last page.
    pub fn scroll_ids(
        &self,
        after: Option<&PointId>,
        limit: usize,
    ) -> Result<(Vec<PointId>, Option<PointId>), QdrantError> {
        let tx = self.db.begin_read().map_err(io)?;
        let loc = tx.open_table(LOC).map_err(io)?;
        let after = after.map(ids::encode).transpose()?;
        let iter = match after {
            Some(k) => loc.range(k..).map_err(io)?,
            None => loc.range(..).map_err(io)?,
        };
        let mut out = Vec::new();
        for e in iter {
            let key = e.map_err(io)?.0.value();
            if Some(key) == after {
                continue;
            }
            if out.len() == limit.max(1) {
                let next = out.last().cloned();
                return Ok((out, next));
            }
            out.push(ids::decode(key));
        }
        Ok((out, None))
    }

    /// For each id: is it in the collection.
    pub fn contains(&self, ids_: &[PointId]) -> Result<Vec<bool>, QdrantError> {
        let tx = self.db.begin_read().map_err(io)?;
        let loc = tx.open_table(LOC).map_err(io)?;
        ids_.iter()
            .map(|id| Ok(loc.get(&ids::encode(id)?).map_err(io)?.is_some()))
            .collect()
    }

    /// Заменяет ключи верхнего уровня payload. Смена `sources` меняет серии.
    pub fn set_payloads(&self, updates: Vec<(PointId, Value)>) -> Result<(), QdrantError> {
        let _w = self.write.lock().unwrap();
        let tx = self.db.begin_write().map_err(io)?;
        let mut docs: Vec<([u8; 16], String)> = Vec::new();
        {
            let mut pts = tx.open_table(POINTS).map_err(io)?;
            let mut ser = tx.open_table(SERIES).map_err(io)?;
            for (id, upd) in updates {
                let key = ids::encode(&id)?;
                let Some(b) = pts.get(&key).map_err(io)?.map(|g| g.value().to_vec()) else {
                    continue;
                };
                let mut payload: Value = serde_json::from_slice(&b).map_err(decode_err)?;
                let before = series_of(&payload);
                let body_changes = upd.get("text").is_some() || upd.get("sources").is_some();
                if let (Value::Object(dst), Value::Object(src)) = (&mut payload, upd) {
                    dst.extend(src);
                }
                let after = series_of(&payload);
                for s in before.difference(&after) {
                    ser.remove((s.as_str(), key)).map_err(io)?;
                }
                for s in after.difference(&before) {
                    ser.insert((s.as_str(), key), ()).map_err(io)?;
                }
                if body_changes {
                    docs.push((key, body_of(&payload)));
                }
                let bytes = serde_json::to_vec(&payload).map_err(io)?;
                pts.insert(&key, bytes.as_slice()).map_err(io)?;
            }
        }
        tx.commit().map_err(io)?;
        if docs.is_empty() {
            return Ok(());
        }
        let mut bm = self.bm25.lock().unwrap();
        for (id, body) in docs {
            bm.add(id, &body)?;
        }
        bm.commit()
    }

    /// Удаляет точки; группа с долей удалённых > 20 % сжимается.
    /// Возвращает группы, где удаляли.
    pub fn delete_points(&self, ids_: &[PointId]) -> Result<Vec<u32>, QdrantError> {
        let _w = self.write.lock().unwrap();
        let tx = self.db.begin_write().map_err(io)?;
        let mut touched = BTreeSet::new();
        let mut gone: Vec<[u8; 16]> = Vec::new();
        {
            let mut pts = tx.open_table(POINTS).map_err(io)?;
            let mut loc = tx.open_table(LOC).map_err(io)?;
            let mut ser = tx.open_table(SERIES).map_err(io)?;
            let mut lst = tx.open_table(LISTS).map_err(io)?;
            for id in ids_ {
                let key = ids::encode(id)?;
                let Some((l, _)) = loc.remove(&key).map_err(io)?.map(|g| g.value()) else {
                    continue;
                };
                if let Some(b) = pts.remove(&key).map_err(io)?.map(|g| g.value().to_vec()) {
                    let payload: Value = serde_json::from_slice(&b).map_err(decode_err)?;
                    for s in series_of(&payload) {
                        ser.remove((s.as_str(), key)).map_err(io)?;
                    }
                }
                let (count, dead) = lst.get(l).map_err(io)?.map(|g| g.value()).unwrap_or((0, 0));
                lst.insert(l, (count, dead + 1)).map_err(io)?;
                touched.insert(l);
                gone.push(key);
            }
        }
        tx.commit().map_err(io)?;
        if !gone.is_empty() {
            let mut bm = self.bm25.lock().unwrap();
            for id in gone {
                bm.delete(id)?;
            }
            bm.commit()?;
        }
        for &g in &touched {
            self.compact_if_needed(g)?;
        }
        Ok(touched.into_iter().collect())
    }

    /// Сжимает группу, если удалённых больше 20 %. Вызывать под замком записи.
    fn compact_if_needed(&self, g: u32) -> Result<(), QdrantError> {
        let (count, dead) = {
            let tx = self.db.begin_read().map_err(io)?;
            let lst = tx.open_table(LISTS).map_err(io)?;
            let v = lst.get(g).map_err(io)?.map(|v| v.value());
            v.unwrap_or((0, 0))
        };
        if dead * 5 <= count {
            return Ok(());
        }
        // Живые слоты: место точки в `loc` совпадает с (g, slot).
        let (gids, _) = self.lists.read(g, count).map_err(io)?;
        let alive: Vec<(u64, [u8; 16])> = {
            let tx = self.db.begin_read().map_err(io)?;
            let loc = tx.open_table(LOC).map_err(io)?;
            let mut alive = Vec::new();
            for (slot, id) in gids.into_iter().enumerate() {
                if loc.get(&id).map_err(io)?.map(|v| v.value()) == Some((g, slot as u64)) {
                    alive.push((slot as u64, id));
                }
            }
            alive
        };
        let keep: HashSet<u64> = alive.iter().map(|a| a.0).collect();
        let kept = self
            .lists
            .rewrite_new(g, count, |slot| keep.contains(&slot))
            .map_err(io)?;
        let key = format!("swap:{g}");
        let tx = self.db.begin_write().map_err(io)?;
        {
            let mut loc = tx.open_table(LOC).map_err(io)?;
            let mut lst = tx.open_table(LISTS).map_err(io)?;
            let mut cfg = tx.open_table(CONFIG).map_err(io)?;
            for (j, (_, id)) in alive.iter().enumerate() {
                loc.insert(id, (g, j as u64)).map_err(io)?;
            }
            lst.insert(g, (kept, 0)).map_err(io)?;
            cfg.insert(key.as_str(), u64_bytes(1).as_slice())
                .map_err(io)?;
        }
        {
            let _l = self.layout.write().unwrap();
            tx.commit().map_err(io)?;
            self.lists.swap_new(g).map_err(io)?;
        }
        Self::remove_config(&self.db, &[key])
    }

    /// Служебное значение из `config` (для переезда: офсет, эталон).
    pub fn get_meta(&self, key: &str) -> Result<Option<Vec<u8>>, QdrantError> {
        let tx = self.db.begin_read().map_err(io)?;
        let c = tx.open_table(CONFIG).map_err(io)?;
        let v = c.get(key).map_err(io)?.map(|v| v.value().to_vec());
        Ok(v)
    }

    /// Пишет служебные значения в `config` одной транзакцией.
    pub fn set_meta(&self, kv: &[(&str, &[u8])]) -> Result<(), QdrantError> {
        let _w = self.write.lock().unwrap();
        let tx = self.db.begin_write().map_err(io)?;
        {
            let mut c = tx.open_table(CONFIG).map_err(io)?;
            for (k, v) in kv {
                c.insert(*k, *v).map_err(io)?;
            }
        }
        tx.commit().map_err(io)
    }

    /// Ставит обученные центры пустой коллекции (переезд: центры — до записи точек).
    pub fn install_centroids(&self, cents: Vec<f32>) -> Result<(), QdrantError> {
        let _w = self.write.lock().unwrap();
        if !self.is_empty()? {
            return Err(QdrantError::Io(
                "centroids can be installed only into an empty collection".into(),
            ));
        }
        self.install_layout(cents)
    }

    /// Обучает центры заново на выборке и раскладывает все точки по новым группам.
    pub fn rebuild(&self, sample_max: usize, iters: usize) -> Result<(), QdrantError> {
        let _w = self.write.lock().unwrap();
        let k = kmeans::k_for(self.len()?);
        self.rebuild_locked(k, iters, sample_max)
    }

    /// Перестройка с заданным числом групп.
    pub fn rebuild_with_k(&self, k: usize, iters: usize) -> Result<(), QdrantError> {
        let _w = self.write.lock().unwrap();
        self.rebuild_locked(k, iters, SAMPLE_MAX)
    }

    /// Выборка векторов: первые `max` точек по порядку id (id — хеш, порядок случаен).
    fn sample(&self, max: usize) -> Result<Vec<f32>, QdrantError> {
        let tx = self.db.begin_read().map_err(io)?;
        let loc = tx.open_table(LOC).map_err(io)?;
        let mut out = Vec::new();
        for r in loc.range(..).map_err(io)?.take(max) {
            let (l, s) = r.map_err(io)?.1.value();
            out.extend(quant::decode(&self.lists.read_one(l, s).map_err(io)?));
        }
        Ok(out)
    }

    fn rebuild_locked(&self, k: usize, iters: usize, sample_max: usize) -> Result<(), QdrantError> {
        let sample = self.sample(sample_max)?;
        if sample.is_empty() {
            return Ok(());
        }
        let cents = kmeans::train(&sample, self.dim, k, iters, SEED);
        drop(sample);
        self.install_layout(cents)
    }

    /// Раскладывает все живые точки по группам новых центров и меняет файлы.
    fn install_layout(&self, cents: Vec<f32>) -> Result<(), QdrantError> {
        let k = cents.len() / self.dim;
        let new_dir = self.dir.join("lists.new");
        remove_dir_if_exists(&new_dir)?;
        let new_lists = Lists::open(&new_dir, self.dim).map_err(io)?;
        let old_nlist = self.nlist() as u32;
        let snap = self.db.begin_read().map_err(io)?;
        let old_lists = snap.open_table(LISTS).map_err(io)?;
        let old_loc = snap.open_table(LOC).map_err(io)?;
        let tx = self.db.begin_write().map_err(io)?;
        {
            let mut loc = tx.open_table(LOC).map_err(io)?;
            for g in 0..old_nlist {
                let count = old_lists
                    .get(g)
                    .map_err(io)?
                    .map(|v| v.value().0)
                    .unwrap_or(0);
                let (gids, recs) = self.lists.read(g, count).map_err(io)?;
                let rl = quant::record_len(self.dim);
                let mut buckets: HashMap<u32, Vec<Record>> = HashMap::new();
                for (slot, id) in gids.into_iter().enumerate() {
                    if old_loc.get(&id).map_err(io)?.map(|v| v.value()) != Some((g, slot as u64)) {
                        continue;
                    }
                    let rec = recs[slot * rl..(slot + 1) * rl].to_vec();
                    let nk = kmeans::nearest(&cents, self.dim, &quant::decode(&rec));
                    buckets.entry(nk).or_default().push((id, rec));
                }
                for (nk, recs) in buckets {
                    let first = new_lists.append_unsynced(nk, &recs).map_err(io)?;
                    for (j, (id, _)) in recs.iter().enumerate() {
                        loc.insert(id, (nk, first + j as u64)).map_err(io)?;
                    }
                }
            }
            let mut lst = tx.open_table(LISTS).map_err(io)?;
            lst.retain(|_, _| false).map_err(io)?;
            for nk in 0..k as u32 {
                new_lists.sync(nk).map_err(io)?;
                let n = new_lists.len(nk).map_err(io)?;
                if n > 0 {
                    lst.insert(nk, (n, 0)).map_err(io)?;
                }
            }
            let mut cfg = tx.open_table(CONFIG).map_err(io)?;
            cfg.insert("nlist", u64_bytes(k as u64).as_slice())
                .map_err(io)?;
            cfg.insert(SWAP_LISTS, u64_bytes(1).as_slice())
                .map_err(io)?;
        }
        drop(old_lists);
        drop(old_loc);
        drop(snap);
        kmeans::save(&self.dir.join("centroids.new"), &cents, self.dim).map_err(io)?;
        {
            let _l = self.layout.write().unwrap();
            tx.commit().map_err(io)?;
            Self::finish_dir_swap(&self.dir)?;
            *self.centroids.write().unwrap() = cents;
        }
        Self::remove_config(&self.db, &[SWAP_LISTS.to_string()])
    }

    /// Точки серии по порядку id, начиная с `offset`.
    pub fn scroll_series(
        &self,
        series: &str,
        limit: u64,
        offset: Option<PointId>,
        payload_keys: &[&str],
    ) -> Result<(Vec<StoredPoint>, Option<PointId>), QdrantError> {
        let tx = self.db.begin_read().map_err(io)?;
        let ser = tx.open_table(SERIES).map_err(io)?;
        let pts = tx.open_table(POINTS).map_err(io)?;
        let lo = match &offset {
            Some(o) => ids::encode(o)?,
            None => [0u8; 16],
        };
        let mut page = Vec::new();
        let mut next = None;
        for r in ser
            .range((series, lo)..=(series, [0xffu8; 16]))
            .map_err(io)?
        {
            let (k, _) = r.map_err(io)?;
            let id = k.value().1;
            if page.len() as u64 >= limit {
                next = Some(ids::decode(id));
                break;
            }
            if let Some(g) = pts.get(&id).map_err(io)? {
                let payload: Value = serde_json::from_slice(g.value()).map_err(decode_err)?;
                page.push(StoredPoint {
                    id: ids::decode(id),
                    payload: select_keys(payload, payload_keys),
                });
            }
        }
        Ok((page, next))
    }

    /// Ближайшие по смыслу: `nprobe` групп, int8-косинус, проверка места в `loc`.
    pub fn search_dense(
        &self,
        q: &[f32],
        top_k: usize,
        nprobe: usize,
    ) -> Result<Vec<Hit>, QdrantError> {
        self.check_dim(q)?;
        let mut q = q.to_vec();
        quant::normalize(&mut q);
        let _l = self.layout.read().unwrap();
        let groups: Vec<u32> = {
            let c = self.centroids.read().unwrap();
            if c.is_empty() {
                vec![0]
            } else {
                kmeans::top_n(&c, self.dim, &q, nprobe.max(1))
            }
        };
        let tx = self.db.begin_read().map_err(io)?;
        let lst = tx.open_table(LISTS).map_err(io)?;
        let loc = tx.open_table(LOC).map_err(io)?;
        let pts = tx.open_table(POINTS).map_err(io)?;
        let rec_len = quant::record_len(self.dim);
        let mut cands: Vec<(f32, [u8; 16], u32, u64)> = Vec::new();
        for k in groups {
            let count = lst.get(k).map_err(io)?.map(|g| g.value().0).unwrap_or(0);
            let (gids, recs) = self.lists.read(k, count).map_err(io)?;
            for (slot, id) in gids.into_iter().enumerate() {
                let r = &recs[slot * rec_len..(slot + 1) * rec_len];
                cands.push((quant::dot(&q, r), id, k, slot as u64));
            }
        }
        let keep = (4 * top_k).max(top_k);
        if cands.len() > keep {
            cands.select_nth_unstable_by(keep - 1, |a, b| b.0.total_cmp(&a.0));
            cands.truncate(keep);
        }
        cands.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut hits = Vec::new();
        for (score, id, k, slot) in cands {
            if hits.len() >= top_k {
                break;
            }
            // Старый слот точки (удалена и записана снова) — пропуск.
            if loc.get(&id).map_err(io)?.map(|g| g.value()) != Some((k, slot)) {
                continue;
            }
            let Some(g) = pts.get(&id).map_err(io)? else {
                continue;
            };
            hits.push(Hit {
                id: ids::decode(id),
                score,
                payload: serde_json::from_slice(g.value()).map_err(decode_err)?,
            });
        }
        Ok(hits)
    }

    /// Топ-`n` по BM25: id и счёт. Документы без точки отбрасываются.
    pub fn search_bm25(&self, query: &str, n: usize) -> Result<Vec<(PointId, f32)>, QdrantError> {
        let found = self.bm25.lock().unwrap().search(query, n)?;
        let tx = self.db.begin_read().map_err(io)?;
        let loc = tx.open_table(LOC).map_err(io)?;
        let mut out = Vec::new();
        for (id, score) in found {
            if loc.get(&id).map_err(io)?.is_some() {
                out.push((ids::decode(id), score));
            }
        }
        Ok(out)
    }

    /// Гибрид: dense и BM25 по `prefetch`, RRF `Σ 1 / (2 + rank)`.
    /// Нет слов запроса — только dense (первое место — 0,5).
    pub fn search_hybrid(
        &self,
        q: &[f32],
        query: &str,
        top_k: usize,
        prefetch: usize,
        nprobe: usize,
    ) -> Result<Vec<Hit>, QdrantError> {
        let dense = self.search_dense(q, prefetch, nprobe)?;
        let sparse = self.search_bm25(query, prefetch)?;
        // Порядок первого появления — для одинаковых счетов.
        let mut order: Vec<PointId> = Vec::new();
        let mut score: HashMap<PointId, f32> = HashMap::new();
        let mut payload: HashMap<PointId, Value> = HashMap::new();
        for (rank, h) in dense.into_iter().enumerate() {
            order.push(h.id.clone());
            score.insert(h.id.clone(), 1.0 / (2.0 + rank as f32));
            payload.insert(h.id, h.payload);
        }
        for (rank, (id, _)) in sparse.into_iter().enumerate() {
            let s = score.entry(id.clone()).or_insert_with(|| {
                order.push(id.clone());
                0.0
            });
            *s += 1.0 / (2.0 + rank as f32);
        }
        let mut ranked: Vec<(usize, PointId, f32)> = order
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                let s = score[&id];
                (i, id, s)
            })
            .collect();
        ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
        ranked.truncate(top_k);
        let missing: Vec<PointId> = ranked
            .iter()
            .filter(|(_, id, _)| !payload.contains_key(id))
            .map(|(_, id, _)| id.clone())
            .collect();
        for p in self.get_points(&missing)? {
            payload.insert(p.id, p.payload);
        }
        Ok(ranked
            .into_iter()
            .filter_map(|(_, id, score)| {
                let payload = payload.remove(&id)?;
                Some(Hit { id, score, payload })
            })
            .collect())
    }
}
