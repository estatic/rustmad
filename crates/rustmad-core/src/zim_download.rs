//! Загрузка ZIM через очередь `rustmad-fetch` (заказчик `core`): проверка места,
//! задания в очередь, отмена, состояние; после загрузки файл получает состояние `New`,
//! а с флажком «индексировать» — пометку `force_index`. Спека §4.4, §4.6.

use crate::files::{FileState, FileStore};
use crate::zim_catalog::valid_zim_file;
use rustmad_component::fetch::FetchClient;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Запас места сверх суммы размеров: 1 ГиБ.
pub const MARGIN: u64 = 1_073_741_824;
/// Папка библиотеки ядра в разделе `core` очереди.
pub const DEST_DIR: &str = "library";
/// Законченные загрузки видны в списке час.
const KEEP_SECS: u64 = 3600;
const MAX_REF: usize = 96;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub url: String,
    pub file: String,
    pub size: u64,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    NoSpace { short: u64 },
    BadFile(String),
    FetchOffline,
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::NoSpace { short } => write!(f, "not enough space: {short} bytes short"),
            PlanError::BadFile(s) => write!(f, "bad file: {s}"),
            PlanError::FetchOffline => write!(f, "the download queue is offline"),
        }
    }
}

/// Что ставить в очередь: без повторов и без файлов, что уже есть; проверка имён,
/// адресов и места (`сумма + MARGIN <= free`).
pub fn plan(picks: &[Pick], have: &[String], free: u64) -> Result<Vec<Pick>, PlanError> {
    let mut out: Vec<Pick> = Vec::new();
    for p in picks {
        if !valid_zim_file(&p.file) {
            return Err(PlanError::BadFile(p.file.clone()));
        }
        if !(p.url.starts_with("https://") || p.url.starts_with("http://")) {
            return Err(PlanError::BadFile(p.url.clone()));
        }
        if have.contains(&p.file) || out.iter().any(|x| x.file == p.file) {
            continue;
        }
        out.push(p.clone());
    }
    let need = out.iter().map(|p| p.size).fold(MARGIN, u64::saturating_add);
    if need > free {
        return Err(PlanError::NoSpace { short: need - free });
    }
    Ok(out)
}

/// Ref задания: `zim:<имя без .zim>`; длинное имя — хэш.
fn ref_of(file: &str) -> String {
    let stem = file.trim_end_matches(".zim");
    let r = format!("zim:{stem}");
    if r.len() <= MAX_REF {
        return r;
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    stem.hash(&mut h);
    format!("zim:{}-{:016x}", &stem[..40.min(stem.len())], h.finish())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Item {
    file: String,
    title: String,
    size: u64,
    index_after: bool,
    /// `queued`, затем последнее состояние очереди; `done`/`failed`/`cancelled` — итог.
    state: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    finished_at: Option<u64>,
}

fn is_final(s: &str) -> bool {
    matches!(s, "done" | "failed" | "cancelled")
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueueItem {
    pub r#ref: String,
    pub file: String,
    pub title: String,
    pub state: String,
    pub reason: Option<String>,
    pub done: Option<u64>,
    pub total: Option<u64>,
}

pub struct Downloads {
    path: PathBuf,
    fetch: Arc<FetchClient>,
    lock: Mutex<()>,
}

impl Downloads {
    /// `state_dir` — папка состояния ядра (там `zim-downloads.json`).
    pub fn new(state_dir: PathBuf, fetch: Arc<FetchClient>) -> Arc<Self> {
        Arc::new(Downloads {
            path: state_dir.join("zim-downloads.json"),
            fetch,
            lock: Mutex::new(()),
        })
    }

    pub fn fetch_online(&self) -> bool {
        self.fetch.is_online()
    }

    fn load(&self) -> BTreeMap<String, Item> {
        std::fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, m: &BTreeMap<String, Item>) {
        let tmp = self.path.with_extension("json.tmp");
        let r = self
            .path
            .parent()
            .map(std::fs::create_dir_all)
            .transpose()
            .and_then(|_| std::fs::write(&tmp, serde_json::to_vec_pretty(m).unwrap_or_default()))
            .and_then(|_| std::fs::rename(&tmp, &self.path));
        if let Err(e) = r {
            eprintln!("rustmad-core: {}: {e}", self.path.display());
        }
    }

    /// Ставит выбранные файлы в очередь `fetch`. Возвращает refs поставленных заданий.
    pub fn start(
        &self,
        picks: Vec<Pick>,
        index_after: bool,
        have: &[String],
        free: u64,
    ) -> Result<Vec<String>, PlanError> {
        if !self.fetch.is_online() {
            return Err(PlanError::FetchOffline);
        }
        let _g = self.lock.lock().unwrap();
        let mut m = self.load();
        // Активные загрузки уже заняли место — их файлы не ставятся повторно.
        let mut busy: Vec<String> = have.to_vec();
        busy.extend(
            m.values()
                .filter(|i| !is_final(&i.state))
                .map(|i| i.file.clone()),
        );
        let todo = plan(&picks, &busy, free)?;
        let mut refs = Vec::new();
        for p in todo {
            let r = ref_of(&p.file);
            let body = json!({
                "op": "download",
                "ref": r,
                "url": p.url,
                "dest": format!("{DEST_DIR}/{}", p.file),
                "label": p.title,
            });
            if let Err(e) = self.fetch.send(body) {
                eprintln!("rustmad-core: zim download {}: {e}", p.file);
                continue;
            }
            m.insert(
                r.clone(),
                Item {
                    file: p.file,
                    title: p.title,
                    size: p.size,
                    index_after,
                    state: "queued".into(),
                    reason: None,
                    finished_at: None,
                },
            );
            refs.push(r);
        }
        self.save(&m);
        Ok(refs)
    }

    pub fn cancel(&self, r#ref: &str) -> Result<(), String> {
        let m = self.load();
        match m.get(r#ref) {
            Some(i) if !is_final(&i.state) => {
                self.fetch.send(json!({"op": "cancel", "ref": r#ref}))
            }
            Some(_) => Err("the download is over".into()),
            None => Err(format!("no download {ref:?}", ref = r#ref)),
        }
    }

    pub fn queue(&self) -> Vec<QueueItem> {
        self.load()
            .into_iter()
            .map(|(r, i)| {
                let (done, total) = match self.fetch.progress(&r) {
                    Some((d, t)) => (Some(d), t.or(Some(i.size))),
                    None => (None, Some(i.size)),
                };
                // A finished download is complete: the last progress event may predate it.
                let done = if i.state == "done" { total } else { done };
                QueueItem {
                    file: i.file,
                    title: i.title,
                    state: i.state,
                    reason: i.reason,
                    done,
                    total,
                    r#ref: r,
                }
            })
            .collect()
    }

    /// Сверка с очередью: итог загрузки записывается; готовый файл — `New` и, с флажком,
    /// `force_index`. Старые итоги (дольше часа) удаляются.
    pub fn poll(&self, files: &FileStore) {
        let _g = self.lock.lock().unwrap();
        let mut m = self.load();
        let now = crate::jobs::unix_now();
        let mut changed = false;
        for (r, i) in m.iter_mut() {
            if is_final(&i.state) {
                continue;
            }
            let Some(s) = self.fetch.state(r) else {
                continue;
            };
            if s == i.state {
                continue;
            }
            changed = true;
            i.state = s.clone();
            if s == "done" {
                if let Err(e) = files.set_state(&i.file, FileState::New, None, None) {
                    eprintln!("rustmad-core: zim {}: {e}", i.file);
                }
                if i.index_after {
                    if let Err(e) = files.set_force_index(&i.file) {
                        eprintln!("rustmad-core: zim {}: {e}", i.file);
                    }
                }
            }
            if is_final(&s) {
                i.finished_at = Some(now);
                i.reason = self.fetch.reason(r);
            }
        }
        let before = m.len();
        m.retain(|_, i| {
            i.finished_at
                .is_none_or(|t| now.saturating_sub(t) < KEEP_SECS)
        });
        if changed || m.len() != before {
            self.save(&m);
        }
    }

    /// Сверка при каждом изменении очереди (и раз в минуту).
    pub fn spawn_watch(self: &Arc<Self>, files: Arc<FileStore>) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut rx = me.fetch.changes();
            loop {
                me.poll(&files);
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(60), rx.changed()).await;
            }
        });
    }
}
