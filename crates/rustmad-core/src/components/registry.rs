//! Реестр компонентов: записи из `components.toml` (id, base_url, токен) и их манифесты.
//!
//! Манифест принимается, только если `id` есть в файле и `base_url` совпадает с записью.
//! Кэш манифестов (`components.json`) хранит только манифесты, без токенов: после
//! перезапуска меню есть и без брокера, статус — «неизвестно».

use rustmad_component::Manifest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Минимальная длина токена компонента.
pub const MIN_TOKEN_CHARS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Online,
    Offline,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub base_url: String,
    pub token: String,
    pub manifest: Option<Manifest>,
    pub status: Status,
}

#[derive(Deserialize)]
struct FileEntry {
    id: String,
    base_url: String,
    token: String,
}

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    component: Vec<FileEntry>,
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    #[serde(default)]
    manifests: BTreeMap<String, Manifest>,
}

pub struct Registry {
    cache: PathBuf,
    entries: RwLock<BTreeMap<String, Entry>>,
}

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

impl Registry {
    /// Читает реестр. Нет файла — пустой реестр. Неверная запись — ошибка (весь файл).
    /// Кэш берётся только для записей с тем же `base_url`; битый кэш пропускается.
    pub fn load(file: &Path, cache: &Path) -> Result<Registry, String> {
        let text = match std::fs::read_to_string(file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
        };
        let parsed: File =
            toml::from_str(&text).map_err(|e| format!("invalid {}: {e}", file.display()))?;
        let mut entries = BTreeMap::new();
        for c in parsed.component {
            if !rustmad_component::is_component_id(&c.id) {
                return Err(format!(
                    "component id {:?}: need [a-z][a-z0-9-]{{0,31}}",
                    c.id
                ));
            }
            if !(c.base_url.starts_with("http://") || c.base_url.starts_with("https://")) {
                return Err(format!(
                    "component {}: base_url must be http:// or https://",
                    c.id
                ));
            }
            if c.token.chars().count() < MIN_TOKEN_CHARS {
                return Err(format!(
                    "component {}: token must have at least {MIN_TOKEN_CHARS} characters",
                    c.id
                ));
            }
            if entries.contains_key(&c.id) {
                return Err(format!("component {}: duplicate id", c.id));
            }
            entries.insert(
                c.id.clone(),
                Entry {
                    id: c.id,
                    base_url: c.base_url,
                    token: c.token,
                    manifest: None,
                    status: Status::Unknown,
                },
            );
        }
        let cached: Cache = std::fs::read(cache)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        for (id, m) in cached.manifests {
            if let Some(e) = entries.get_mut(&id) {
                if m.id == id && same_url(&m.base_url, &e.base_url) {
                    e.manifest = Some(m);
                }
            }
        }
        Ok(Registry {
            cache: cache.to_path_buf(),
            entries: RwLock::new(entries),
        })
    }

    /// Принимает манифест из темы компонента `id`. `Ok(true)` — манифест изменился.
    /// Ошибка — прежний манифест остаётся.
    pub fn accept_manifest(&self, id: &str, raw: &[u8]) -> Result<bool, String> {
        let m = rustmad_component::parse(raw).map_err(|e| format!("component {id}: {e}"))?;
        if m.id != id {
            return Err(format!(
                "component {id}: manifest id {:?} differs from topic",
                m.id
            ));
        }
        let mut entries = self.entries.write().unwrap_or_else(|p| p.into_inner());
        let e = entries
            .get_mut(id)
            .ok_or_else(|| format!("component {id}: not in the registry"))?;
        if !same_url(&m.base_url, &e.base_url) {
            return Err(format!(
                "component {id}: manifest base_url {:?} differs from the registry",
                m.base_url
            ));
        }
        let changed = e.manifest.as_ref() != Some(&m);
        e.manifest = Some(m);
        Ok(changed)
    }

    pub fn set_status(&self, id: &str, s: Status) {
        let mut entries = self.entries.write().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = entries.get_mut(id) {
            e.status = s;
        }
    }

    /// Пустой манифест в теме: компонент удалён. Запись из файла остаётся.
    pub fn clear(&self, id: &str) {
        let mut entries = self.entries.write().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = entries.get_mut(id) {
            e.manifest = None;
        }
    }

    pub fn get(&self, id: &str) -> Option<Entry> {
        self.entries
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned()
    }

    /// Все записи: по `menu[0].order` (без меню — в конце), затем по `id`.
    pub fn list(&self) -> Vec<Entry> {
        let mut v: Vec<Entry> = self
            .entries
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        let order = |e: &Entry| {
            e.manifest
                .as_ref()
                .and_then(|m| m.menu.first())
                .map_or(i32::MAX, |i| i.order)
        };
        v.sort_by(|a, b| order(a).cmp(&order(b)).then_with(|| a.id.cmp(&b.id)));
        v
    }

    /// Пишет кэш манифестов атомарно (tmp + fsync + rename). Токенов в кэше нет.
    pub fn save_cache(&self) -> Result<(), String> {
        let cache = Cache {
            manifests: self
                .entries
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .filter_map(|e| e.manifest.clone().map(|m| (e.id.clone(), m)))
                .collect(),
        };
        let body = serde_json::to_vec_pretty(&cache).map_err(|e| e.to_string())?;
        let io = |e: std::io::Error| format!("cannot write {}: {e}", self.cache.display());
        let tmp = self.cache.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp).map_err(io)?;
            f.write_all(&body).map_err(io)?;
            f.sync_all().map_err(io)?;
        }
        std::fs::rename(&tmp, &self.cache).map_err(io)?;
        if let Some(dir) = self.cache.parent() {
            let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
        }
        Ok(())
    }
}
