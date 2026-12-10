//! Источники ZIM для панели «Добавить книги»: встроенные (каталог Kiwix, подборки) и
//! свои (OPDS или папка с файлами), кэш списков на диске (24 ч), отметки «уже есть» /
//! «есть новее». Спека: `2026-12-10-zim-catalog-design.md`, §4.2–4.3.

use crate::zim_catalog::{book_key, parse_dir_listing, parse_opds, CatalogEntry};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// Подборки, встроенные в программу.
pub const COLLECTIONS: &str = include_str!("../../../deploy/zim/collections.toml");

/// Каталог Kiwix по умолчанию (все записи одним запросом).
pub const KIWIX_CATALOG: &str = "https://opds.library.kiwix.org/catalog/v2/entries?count=-1";

/// Зеркала для книг каталога Kiwix. Первое — по умолчанию: оно само отправляет к
/// ближайшему зеркалу.
pub const MIRRORS: &[&str] = &[
    "https://download.kiwix.org/",
    "https://mirrors.dotsrc.org/kiwix/",
    "https://ftp.fau.de/kiwix/",
    "https://mirror.accum.se/mirror/kiwix.org/",
];

/// Срок жизни кэша списка.
pub const CACHE_TTL: u64 = 86_400;
const TIMEOUT: Duration = Duration::from_secs(60);
/// Сколько файлов без размера в списке папки уточнять запросом HEAD.
const HEAD_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Kiwix,
    Opds,
    Dir,
    Collections,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
    pub url: String,
    pub builtin: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub title_en: String,
    pub title_ru: String,
    pub files: Vec<String>,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CatalogView {
    pub entries: Vec<CatalogEntry>,
    pub groups: Vec<Group>,
    pub fetched_at: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Have,
    Newer,
    None,
}

#[derive(Deserialize)]
struct CollectionsFile {
    collection: Vec<Collection>,
}

#[derive(Deserialize)]
struct Collection {
    id: String,
    title_en: String,
    title_ru: String,
    books: Vec<BookRef>,
}

#[derive(Deserialize)]
struct BookRef {
    name: String,
    #[serde(default)]
    flavour: String,
}

#[derive(Serialize, Deserialize)]
struct Cache {
    fetched_at: u64,
    entries: Vec<CatalogEntry>,
}

pub struct Sources {
    dir: PathBuf,
    collections: Vec<Collection>,
    kiwix_url: String,
    http: reqwest::Client,
    lock: Mutex<()>,
}

impl Sources {
    /// `state_dir` — папка состояния ядра; `collections` — текст `collections.toml`;
    /// `kiwix_url` — адрес каталога Kiwix. Ошибка в подборках даёт пустой список подборок.
    pub fn new(state_dir: PathBuf, collections: &str, kiwix_url: &str) -> Self {
        let collections = match toml::from_str::<CollectionsFile>(collections) {
            Ok(c) => c.collection,
            Err(e) => {
                eprintln!("rustmad-core: zim collections: {e}");
                Vec::new()
            }
        };
        Sources {
            dir: state_dir,
            collections,
            kiwix_url: kiwix_url.to_string(),
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .build()
                .unwrap_or_default(),
            lock: Mutex::new(()),
        }
    }

    pub fn state_dir(&self) -> &Path {
        &self.dir
    }

    fn custom_path(&self) -> PathBuf {
        self.dir.join("zim-sources.json")
    }

    fn custom(&self) -> Vec<Source> {
        std::fs::read(self.custom_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save_custom(&self, list: &[Source]) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let tmp = self.dir.join("zim-sources.json.tmp");
        let body = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.custom_path()).map_err(|e| e.to_string())
    }

    /// Встроенные источники, затем свои.
    pub fn list(&self) -> Vec<Source> {
        let mut v = vec![
            Source {
                id: "kiwix".into(),
                name: "Kiwix".into(),
                kind: SourceKind::Kiwix,
                url: self.kiwix_url.clone(),
                builtin: true,
            },
            Source {
                id: "collections".into(),
                name: "Collections".into(),
                kind: SourceKind::Collections,
                url: String::new(),
                builtin: true,
            },
        ];
        v.extend(self.custom());
        v
    }

    /// Свой источник: вид `opds` или `dir`, адрес `http(s)://`.
    pub fn add(&self, name: &str, kind: SourceKind, url: &str) -> Result<Source, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err("name: 1–80 characters".into());
        }
        if !matches!(kind, SourceKind::Opds | SourceKind::Dir) {
            return Err("kind: opds or dir".into());
        }
        let url = url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() > 2000 {
            return Err("url: http:// or https:// only".into());
        }
        let _g = self.lock.lock().unwrap();
        let mut list = self.custom();
        let n = list
            .iter()
            .filter_map(|s| s.id.strip_prefix("custom-")?.parse::<u64>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let s = Source {
            id: format!("custom-{n}"),
            name: name.to_string(),
            kind,
            url: url.to_string(),
            builtin: false,
        };
        list.push(s.clone());
        self.save_custom(&list)?;
        Ok(s)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let mut list = self.custom();
        let before = list.len();
        list.retain(|s| s.id != id);
        if list.len() == before {
            return Err(format!("no custom source {id:?}"));
        }
        let _ = std::fs::remove_file(self.cache_path(id));
        self.save_custom(&list)
    }

    fn cache_path(&self, id: &str) -> PathBuf {
        self.dir.join("zim-catalog").join(format!("{id}.json"))
    }

    fn read_cache(&self, id: &str) -> Option<Cache> {
        let b = std::fs::read(self.cache_path(id)).ok()?;
        serde_json::from_slice(&b).ok()
    }

    fn write_cache(&self, id: &str, c: &Cache) {
        let p = self.cache_path(id);
        let tmp = p.with_extension("json.tmp");
        let ok = p
            .parent()
            .map(std::fs::create_dir_all)
            .transpose()
            .and_then(|_| std::fs::write(&tmp, serde_json::to_vec(c).unwrap_or_default()))
            .and_then(|_| std::fs::rename(&tmp, &p));
        if let Err(e) = ok {
            eprintln!("rustmad-core: zim catalog cache {}: {e}", p.display());
        }
    }

    /// Список источника: из кэша, если он моложе суток и `refresh == false`; иначе из
    /// сети. Ошибка сети — последний кэш (если есть) и текст ошибки.
    pub async fn catalog(&self, id: &str, refresh: bool, now: u64) -> CatalogView {
        let Some(src) = self.list().into_iter().find(|s| s.id == id) else {
            return CatalogView {
                error: Some(format!("unknown source {id:?}")),
                ..Default::default()
            };
        };
        if src.kind == SourceKind::Collections {
            let kiwix = self.list().remove(0);
            let mut v = self.load(&kiwix, refresh, now).await;
            let (entries, groups) = self.resolve(&v.entries);
            v.entries = entries;
            v.groups = groups;
            return v;
        }
        self.load(&src, refresh, now).await
    }

    async fn load(&self, src: &Source, refresh: bool, now: u64) -> CatalogView {
        let cached = self.read_cache(&src.id);
        if let Some(c) = &cached {
            if !refresh && now.saturating_sub(c.fetched_at) < CACHE_TTL {
                return CatalogView {
                    entries: c.entries.clone(),
                    fetched_at: Some(c.fetched_at),
                    ..Default::default()
                };
            }
        }
        match self.download(src).await {
            Ok(entries) => {
                let c = Cache {
                    fetched_at: now,
                    entries,
                };
                self.write_cache(&src.id, &c);
                CatalogView {
                    entries: c.entries,
                    fetched_at: Some(now),
                    ..Default::default()
                }
            }
            Err(e) => {
                eprintln!("rustmad-core: zim source {}: {e}", src.id);
                CatalogView {
                    fetched_at: cached.as_ref().map(|c| c.fetched_at),
                    entries: cached.map(|c| c.entries).unwrap_or_default(),
                    error: Some(e),
                    ..Default::default()
                }
            }
        }
    }

    async fn download(&self, src: &Source) -> Result<Vec<CatalogEntry>, String> {
        let r = self
            .http
            .get(&src.url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("{}: {e}", src.url))?;
        let text = r.text().await.map_err(|e| format!("{}: {e}", src.url))?;
        match src.kind {
            SourceKind::Dir => {
                let mut entries = parse_dir_listing(&text, &src.url);
                for e in entries
                    .iter_mut()
                    .filter(|e| e.size.is_none())
                    .take(HEAD_LIMIT)
                {
                    let Some(u) = e.url.clone() else { continue };
                    if let Ok(r) = self.http.head(&u).send().await {
                        e.size = r
                            .headers()
                            .get(reqwest::header::CONTENT_LENGTH)
                            .and_then(|v| v.to_str().ok()?.parse().ok());
                    }
                }
                Ok(entries)
            }
            _ => parse_opds(&text),
        }
    }

    /// Подборки по каталогу Kiwix: самая свежая дата каждой книги; нет в каталоге —
    /// в `missing`.
    fn resolve(&self, kiwix: &[CatalogEntry]) -> (Vec<CatalogEntry>, Vec<Group>) {
        let mut entries: Vec<CatalogEntry> = Vec::new();
        let mut groups = Vec::new();
        for c in &self.collections {
            let mut g = Group {
                id: c.id.clone(),
                title_en: c.title_en.clone(),
                title_ru: c.title_ru.clone(),
                ..Default::default()
            };
            for b in &c.books {
                let best = kiwix
                    .iter()
                    .filter(|e| e.name == b.name && e.flavour == b.flavour && e.url.is_some())
                    .max_by(|x, y| x.date.cmp(&y.date));
                match best {
                    Some(e) => {
                        g.files.push(e.file.clone());
                        if !entries.iter().any(|x| x.file == e.file) {
                            entries.push(e.clone());
                        }
                    }
                    None if b.flavour.is_empty() => g.missing.push(b.name.clone()),
                    None => g.missing.push(format!("{} ({})", b.name, b.flavour)),
                }
            }
            groups.push(g);
        }
        (entries, groups)
    }
}

/// «Уже есть»: в библиотеке та же книга с той же или более новой датой. «Есть новее»:
/// в библиотеке только более старые версии книги.
pub fn mark(entry: &CatalogEntry, library: &[String]) -> Mark {
    if library.iter().any(|f| *f == entry.file) {
        return Mark::Have;
    }
    let Some((name, date)) = book_key(&entry.file) else {
        return Mark::None;
    };
    let mut older = false;
    for f in library {
        if let Some((n, d)) = book_key(f) {
            if n == name {
                if d >= date {
                    return Mark::Have;
                }
                older = true;
            }
        }
    }
    if older {
        Mark::Newer
    } else {
        Mark::None
    }
}
