//! Наборы результатов поиска: живут в памяти `set_ttl_secs`.
//!
//! Браузер знает только id набора и номера ссылок; адреса — только здесь.

use super::fetch::PageKind;
use super::searx::WebResult;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Очищенная страница и её сводка (кэш на время жизни набора).
#[derive(Debug, Clone, PartialEq)]
pub struct CachedPage {
    pub kind: PageKind,
    pub title: String,
    pub text: String,
    pub summary: Option<String>,
    /// Текст был длиннее [`CACHE_TEXT_MAX`] и не хранится: импорт загрузит страницу снова.
    pub text_dropped: bool,
}

/// Предел наборов в памяти: при переполнении удаляется самый старый.
pub const MAX_SETS: usize = 100;

/// Предел текста страницы в кэше, байт. Длиннее — в кэше только тип и сводка.
pub const CACHE_TEXT_MAX: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct ResultSet {
    pub query: String,
    pub results: Vec<WebResult>,
    pub created: Instant,
    pages: HashMap<usize, CachedPage>,
}

pub struct SetStore {
    ttl: Duration,
    sets: Mutex<HashMap<String, ResultSet>>,
}

impl SetStore {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            sets: Mutex::new(HashMap::new()),
        }
    }

    /// Новый набор; id — 32 hex. Истёкшие наборы удаляются.
    pub fn insert(&self, query: String, results: Vec<WebResult>) -> String {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mut sets = self.sets.lock().unwrap();
        let ttl = self.ttl;
        sets.retain(|_, s| s.created.elapsed() < ttl);
        while sets.len() >= MAX_SETS {
            let Some(oldest) = sets
                .iter()
                .min_by_key(|(_, s)| s.created)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            sets.remove(&oldest);
        }
        sets.insert(
            id.clone(),
            ResultSet {
                query,
                results,
                created: Instant::now(),
                pages: HashMap::new(),
            },
        );
        id
    }

    fn with<T>(&self, id: &str, f: impl FnOnce(&mut ResultSet) -> Option<T>) -> Option<T> {
        let mut sets = self.sets.lock().unwrap();
        let set = sets.get_mut(id)?;
        if set.created.elapsed() >= self.ttl {
            sets.remove(id);
            return None;
        }
        f(set)
    }

    pub fn get(&self, id: &str) -> Option<ResultSet> {
        self.with(id, |s| Some(s.clone()))
    }

    pub fn item(&self, id: &str, n: usize) -> Option<WebResult> {
        self.with(id, |s| s.results.get(n).cloned())
    }

    /// Число наборов в памяти.
    pub fn len(&self) -> usize {
        self.sets.lock().unwrap().len()
    }

    /// Пусто ли хранилище.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Число ссылок набора без копирования набора. Нет набора — `None`.
    pub fn result_count(&self, id: &str) -> Option<usize> {
        self.with(id, |s| Some(s.results.len()))
    }

    pub fn cache_page(&self, id: &str, n: usize, mut page: CachedPage) {
        if page.text.len() > CACHE_TEXT_MAX {
            page.text = String::new();
            page.text_dropped = true;
        }
        self.with(id, |s| {
            (n < s.results.len()).then(|| s.pages.insert(n, page))
        });
    }

    pub fn cached_page(&self, id: &str, n: usize) -> Option<CachedPage> {
        self.with(id, |s| s.pages.get(&n).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(url: &str) -> WebResult {
        WebResult {
            title: "t".into(),
            url: url.into(),
            host: "h".into(),
            snippet: String::new(),
        }
    }

    #[test]
    fn sets_expire_after_ttl() {
        let s = SetStore::new(Duration::from_millis(50));
        let a = s.insert("q".into(), vec![r("https://a/")]);
        assert!(s.get(&a).is_some());
        std::thread::sleep(Duration::from_millis(80));
        let _b = s.insert("q2".into(), vec![]);
        assert!(s.get(&a).is_none());
        assert!(s.item(&a, 0).is_none());
    }

    #[test]
    fn sets_ids_are_32_hex_and_unique() {
        let s = SetStore::new(Duration::from_secs(60));
        let a = s.insert("q".into(), vec![]);
        let b = s.insert("q".into(), vec![]);
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn sets_item_out_of_range_is_none() {
        let s = SetStore::new(Duration::from_secs(60));
        let a = s.insert("q".into(), vec![r("https://a/")]);
        assert_eq!(s.item(&a, 0).unwrap().url, "https://a/");
        assert!(s.item(&a, 1).is_none());
        assert!(s.item("nope", 0).is_none());
    }

    #[test]
    fn sets_cap_evicts_oldest() {
        let s = SetStore::new(Duration::from_secs(60));
        let first = s.insert("q".into(), vec![r("https://a/")]);
        for _ in 0..MAX_SETS {
            s.insert("q".into(), vec![]);
        }
        assert!(s.get(&first).is_none(), "oldest set evicted");
        assert_eq!(s.len(), MAX_SETS);
    }

    #[test]
    fn cache_drops_long_text() {
        let s = SetStore::new(Duration::from_secs(60));
        let a = s.insert("q".into(), vec![r("https://a/")]);
        s.cache_page(
            &a,
            0,
            CachedPage {
                kind: PageKind::Html,
                title: "T".into(),
                text: "x".repeat(CACHE_TEXT_MAX + 1),
                summary: Some("s".into()),
                text_dropped: false,
            },
        );
        let p = s.cached_page(&a, 0).unwrap();
        assert!(p.text.is_empty());
        assert!(p.text_dropped);
        assert_eq!(p.summary.as_deref(), Some("s"));
        assert_eq!(s.result_count(&a), Some(1));
        assert_eq!(s.result_count("nope"), None);
    }

    #[test]
    fn sets_cache_page_roundtrip() {
        let s = SetStore::new(Duration::from_secs(60));
        let a = s.insert("q".into(), vec![r("https://a/")]);
        let p = CachedPage {
            kind: PageKind::Html,
            title: "T".into(),
            text: "x".into(),
            summary: Some("s".into()),
            text_dropped: false,
        };
        s.cache_page(&a, 0, p.clone());
        s.cache_page(&a, 5, p.clone());
        assert_eq!(s.cached_page(&a, 0), Some(p));
        assert_eq!(s.cached_page(&a, 5), None);
    }
}
