//! v3 G.1: загруженные файлы библиотеки и их учёт (манифест `files.json`).
//!
//! Файл приходит потоком во временный `<dir>/.upload-<uuid>`, затем `rename` под своё имя.
//! Обрыв, превышение размера или ошибка записи удаляют временный файл: записи нет.
//! Манифест пишется атомарно (временный файл + `rename`) под замком.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::io::AsyncWriteExt;

/// Предел размера загрузки по умолчанию — 64 ГиБ.
pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 200;
const MAX_NAME_BYTES: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    Zim,
    Markdown,
    Html,
    Pdf,
    Audio,
    Video,
}

impl FileKind {
    /// Тип по расширению (без учёта регистра). Неизвестное — `None`.
    pub fn from_name(name: &str) -> Option<FileKind> {
        let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match ext.as_str() {
            "zim" => FileKind::Zim,
            "md" | "markdown" => FileKind::Markdown,
            "html" | "htm" => FileKind::Html,
            "pdf" => FileKind::Pdf,
            "mp3" | "wav" | "ogg" | "flac" | "m4a" => FileKind::Audio,
            "mp4" | "mkv" | "webm" => FileKind::Video,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    New,
    Indexing,
    Indexed,
    Failed,
    /// Идёт удаление: источники из индекса, затем файл и запись.
    Deleting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
    pub uploaded: String,
    pub state: FileState,
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// ZIM: статьи `[0, resume)` уже в индексе. Задача продолжит с этого офсета.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<usize>,
    /// ZIM: UUID архива, к которому относится `resume` (цепочка проходов начата с 0).
    /// Нет — офсет прежних версий rustmad: продолжение без очистки в конце.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_uuid: Option<String>,
    /// ZIM: статей не прочитано прежними частями цепочки (очистка в конце не идёт).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_failed: Option<u64>,
    /// Задачу прервал перезапуск службы: очередь продолжит файл и без автоиндекса.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// Индексировать и без автоиндекса (импорт с мержем: иначе следующий мерж
    /// не увидит его фрагменты). Снимается, когда файл проиндексирован.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force_index: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    files: Vec<FileEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("invalid file name")]
    BadName,
    #[error("unsupported file type")]
    BadType,
    #[error("file already exists")]
    Exists,
    #[error("file is too large")]
    TooLarge,
    #[error("upload interrupted")]
    Aborted,
    #[error("file not found")]
    NotFound,
    #[error("file is being indexed or deleted")]
    Busy,
    #[error("storage: {0}")]
    Io(String),
}

/// Невидимые символы и символы направления текста (bidi): ими подделывают расширение
/// («doc\u{202E}fdp.md» выглядит как «docdm.pdf»).
fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

fn clear_resume(f: &mut FileEntry) {
    f.resume = None;
    f.resume_uuid = None;
    f.resume_failed = None;
}

/// Имя загрузки: один сегмент, не скрытый, без управляющих и невидимых символов,
/// ≤ 200 символов и ≤ 240 байт (NAME_MAX = 255; запас под «.txt» расшифровки).
pub fn is_upload_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(|c| c.is_control() || is_invisible(c))
}

pub struct FileStore {
    dir: PathBuf,
    manifest: PathBuf,
    max_bytes: u64,
    lock: Mutex<()>,
}

impl FileStore {
    pub fn new(dir: PathBuf, manifest: PathBuf) -> Self {
        Self {
            dir,
            manifest,
            max_bytes: DEFAULT_MAX_BYTES,
            lock: Mutex::new(()),
        }
    }

    pub fn with_max_bytes(mut self, max: u64) -> Self {
        self.max_bytes = max;
        self
    }

    /// Каталог библиотеки.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Сохранённая расшифровка аудио/видео (H.1): `<dir>/.transcripts/<имя>.txt`.
    /// Скрытый каталог: не попадает в список файлов и в Kiwix.
    pub fn transcript_path(&self, name: &str) -> PathBuf {
        self.dir.join(".transcripts").join(format!("{name}.txt"))
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn load(&self) -> Result<Manifest, FileError> {
        match std::fs::read(&self.manifest) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| FileError::Io(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Manifest {
                version: 1,
                files: Vec::new(),
            }),
            Err(e) => Err(FileError::Io(e.to_string())),
        }
    }

    fn save(&self, m: &Manifest) -> Result<(), FileError> {
        let io = |e: std::io::Error| FileError::Io(e.to_string());
        let tmp = self.manifest.with_extension("json.tmp");
        let body = serde_json::to_vec_pretty(m).map_err(|e| FileError::Io(e.to_string()))?;
        // Данные на диске до rename: при отключении питания — старый или новый файл,
        // но не пустой. Манифест пишется после каждой пачки ZIM.
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp).map_err(io)?;
            f.write_all(&body).map_err(io)?;
            f.sync_all().map_err(io)?;
        }
        std::fs::rename(&tmp, &self.manifest).map_err(io)?;
        if let Some(dir) = self.manifest.parent() {
            let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
        }
        Ok(())
    }

    /// Все файлы: записи манифеста и `.zim` библиотеки без записи (до v3 — уже в индексе).
    pub fn list(&self) -> Result<Vec<FileEntry>, FileError> {
        let _g = self.guard();
        let mut files = self.load()?.files;
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            let mut extra: Vec<FileEntry> = rd
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let meta = e.metadata().ok()?;
                    (meta.is_file()
                        && is_upload_name(&name)
                        && FileKind::from_name(&name) == Some(FileKind::Zim)
                        && !files.iter().any(|f| f.name == name))
                    .then(|| FileEntry {
                        name,
                        kind: FileKind::Zim,
                        size: meta.len(),
                        uploaded: String::new(),
                        state: FileState::Indexed,
                        job: None,
                        error: None,
                        resume: None,
                        resume_uuid: None,
                        resume_failed: None,
                        interrupted: false,
                        force_index: false,
                    })
                })
                .collect();
            extra.sort_by(|a, b| a.name.cmp(&b.name));
            files.extend(extra);
        }
        Ok(files)
    }

    pub fn get(&self, name: &str) -> Option<FileEntry> {
        self.list().ok()?.into_iter().find(|f| f.name == name)
    }

    /// Новое состояние файла. Файла нет в манифесте (старый ZIM) — запись создаётся.
    /// Итог `indexed` очищает офсет продолжения. `failed` его хранит: повторный запуск
    /// (кнопка «Индексировать») продолжит большой ZIM, а не начнёт с нуля.
    /// Любое новое состояние снимает пометку перезапуска.
    pub fn set_state(
        &self,
        name: &str,
        state: FileState,
        job: Option<String>,
        error: Option<String>,
    ) -> Result<(), FileError> {
        let done = state == FileState::Indexed;
        self.update(name, |f| {
            f.state = state;
            f.job = job;
            f.error = error;
            f.interrupted = false;
            if done {
                clear_resume(f);
                f.force_index = false;
            }
        })
    }

    /// Пометить файл: очередь индексирует его и при выключенном автоиндексе.
    pub fn set_force_index(&self, name: &str) -> Result<(), FileError> {
        self.update(name, |f| f.force_index = true)
    }

    /// Начало индексации или удаления: проверка и смена состояния под одним замком.
    /// Файл уже в `indexing` или `deleting` — `Busy`. Возвращает запись до смены.
    pub fn begin(&self, name: &str, state: FileState) -> Result<FileEntry, FileError> {
        let entry = self.get(name).ok_or(FileError::NotFound)?;
        let _g = self.guard();
        let mut m = self.load()?;
        let busy = |f: &FileEntry| matches!(f.state, FileState::Indexing | FileState::Deleting);
        let before = match m.files.iter_mut().find(|f| f.name == name) {
            Some(f) => {
                if busy(f) {
                    return Err(FileError::Busy);
                }
                let before = f.clone();
                f.state = state;
                f.job = None;
                f.error = None;
                f.interrupted = false;
                before
            }
            None => {
                if busy(&entry) {
                    return Err(FileError::Busy);
                }
                m.files.push(FileEntry {
                    state,
                    job: None,
                    error: None,
                    ..entry.clone()
                });
                entry
            }
        };
        self.save(&m)?;
        Ok(before)
    }

    /// Возвращает запись как была (отмена `begin`, если задачу не удалось начать).
    pub fn restore(&self, entry: FileEntry) -> Result<(), FileError> {
        let name = entry.name.clone();
        self.update(&name, |f| *f = entry)
    }

    /// Офсет продолжения индексации ZIM (после каждой пачки статей).
    /// Только офсет; `None` сбрасывает и версию архива («С начала», готово).
    pub fn set_resume(&self, name: &str, resume: Option<usize>) -> Result<(), FileError> {
        self.update(name, |f| match resume {
            Some(_) => f.resume = resume,
            None => clear_resume(f),
        })
    }

    /// Офсет вместе с версией архива и ошибками чтения цепочки проходов.
    /// `uuid = None` — версия неизвестна (прежняя запись остаётся без версии).
    pub fn set_resume_chain(
        &self,
        name: &str,
        offset: usize,
        uuid: Option<&str>,
        failed: u64,
    ) -> Result<(), FileError> {
        self.update(name, |f| {
            f.resume = Some(offset);
            f.resume_uuid = uuid.map(str::to_string);
            f.resume_failed = uuid.map(|_| failed);
        })
    }

    /// Node sync: a file that another node copied into the folder gets its entry.
    /// `indexed` — its points came too (no indexing); else `new` (the queue indexes it).
    /// An entry that exists stays as it is. Only a regular file (not a symlink).
    pub fn adopt(&self, name: &str, indexed: bool) -> Result<(), FileError> {
        if !is_upload_name(name) {
            return Err(FileError::BadName);
        }
        let kind = FileKind::from_name(name).ok_or(FileError::BadType)?;
        let meta = match std::fs::symlink_metadata(self.dir.join(name)) {
            Ok(m) => m,
            Err(_) => return Err(FileError::NotFound),
        };
        if !meta.file_type().is_file() {
            return Err(FileError::BadName);
        }
        let _g = self.guard();
        let mut m = self.load()?;
        if m.files.iter().any(|f| f.name == name) {
            return Ok(());
        }
        m.files.push(FileEntry {
            name: name.to_string(),
            kind,
            size: meta.len(),
            uploaded: crate::curate::now_rfc3339(),
            state: if indexed {
                FileState::Indexed
            } else {
                FileState::New
            },
            job: None,
            error: None,
            resume: None,
            resume_uuid: None,
            resume_failed: None,
            interrupted: false,
            force_index: false,
        });
        self.save(&m)
    }

    fn update(&self, name: &str, change: impl FnOnce(&mut FileEntry)) -> Result<(), FileError> {
        let entry = self.get(name).ok_or(FileError::NotFound)?;
        let _g = self.guard();
        let mut m = self.load()?;
        match m.files.iter_mut().find(|f| f.name == name) {
            Some(f) => change(f),
            None => {
                let mut f = entry;
                change(&mut f);
                m.files.push(f);
            }
        }
        self.save(&m)
    }

    /// Старт службы: загрузки прошлого запуска оборваны — удалить `.upload-*`.
    pub fn sweep_partial_uploads(&self) -> Result<usize, FileError> {
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(FileError::Io(e.to_string())),
        };
        let mut n = 0;
        for e in rd.filter_map(|e| e.ok()) {
            let is_partial = e.file_name().to_string_lossy().starts_with(".upload-")
                && e.file_type().is_ok_and(|t| t.is_file());
            if is_partial && std::fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Старт службы: задачи прошлого запуска потеряны — `indexing` → `new` с пометкой.
    /// Офсет продолжения остаётся: очередь продолжит файл с него.
    /// Незаконченное удаление → `failed` с подсказкой повторить.
    pub fn reset_indexing(&self) -> Result<usize, FileError> {
        let _g = self.guard();
        let mut m = self.load()?;
        let mut n = 0;
        for f in m
            .files
            .iter_mut()
            .filter(|f| f.state == FileState::Deleting)
        {
            f.state = FileState::Failed;
            f.error = Some("@@srv.t012@@".into());
            n += 1;
        }
        for f in m
            .files
            .iter_mut()
            .filter(|f| f.state == FileState::Indexing)
        {
            f.state = FileState::New;
            f.job = None;
            f.interrupted = true;
            f.error = Some(match f.resume {
                Some(at) => format!("@@srv.t013@@ {at}"),
                None => "@@srv.t014@@".to_string(),
            });
            n += 1;
        }
        if n > 0 {
            self.save(&m)?;
        }
        Ok(n)
    }

    /// Удаляет файл библиотеки, его расшифровку и запись манифеста.
    /// Имя берётся только из списка: путь за пределы каталога невозможен.
    pub fn remove(&self, name: &str) -> Result<(), FileError> {
        let entry = self.get(name).ok_or(FileError::NotFound)?;
        let gone_ok = |r: std::io::Result<()>| match r {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(FileError::Io(e.to_string())),
            _ => Ok(()),
        };
        gone_ok(std::fs::remove_file(self.dir.join(&entry.name)))?;
        gone_ok(std::fs::remove_file(self.transcript_path(&entry.name)))?;
        let _g = self.guard();
        let mut m = self.load()?;
        m.files.retain(|f| f.name != entry.name);
        self.save(&m)
    }

    /// Сохраняет готовое содержимое как новый файл (импорт из сети).
    pub async fn save_bytes(&self, name: &str, bytes: Vec<u8>) -> Result<FileEntry, FileError> {
        self.receive(name, axum::body::Body::from(bytes)).await
    }

    /// Принимает файл потоком. Ошибка в любом месте удаляет временный файл.
    pub async fn receive(
        &self,
        name: &str,
        body: axum::body::Body,
    ) -> Result<FileEntry, FileError> {
        if !is_upload_name(name) || name == ".." {
            return Err(FileError::BadName);
        }
        let kind = FileKind::from_name(name).ok_or(FileError::BadType)?;
        let target = self.dir.join(name);
        if target.exists() {
            return Err(FileError::Exists);
        }
        let tmp = self
            .dir
            .join(format!(".upload-{}", uuid::Uuid::new_v4().simple()));
        let result = self.write_stream(&tmp, body).await;
        let size = match result {
            Ok(n) => n,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(e);
            }
        };
        let _g = self.guard();
        if target.exists() {
            let _ = std::fs::remove_file(&tmp);
            return Err(FileError::Exists);
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(FileError::Io(e.to_string()));
        }
        let entry = FileEntry {
            name: name.to_string(),
            kind,
            size,
            uploaded: crate::curate::now_rfc3339(),
            state: FileState::New,
            job: None,
            error: None,
            resume: None,
            resume_uuid: None,
            resume_failed: None,
            interrupted: false,
            force_index: false,
        };
        let mut m = self.load()?;
        m.version = 1;
        m.files.retain(|f| f.name != name);
        m.files.push(entry.clone());
        self.save(&m)?;
        Ok(entry)
    }

    async fn write_stream(&self, tmp: &Path, body: axum::body::Body) -> Result<u64, FileError> {
        let io = |e: std::io::Error| FileError::Io(e.to_string());
        let mut file = tokio::fs::File::create(tmp).await.map_err(io)?;
        let mut stream = body.into_data_stream();
        let mut size: u64 = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| FileError::Aborted)?;
            size += chunk.len() as u64;
            if size > self.max_bytes {
                return Err(FileError::TooLarge);
            }
            file.write_all(&chunk).await.map_err(io)?;
        }
        file.flush().await.map_err(io)?;
        file.sync_all().await.map_err(io)?;
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_extension() {
        assert_eq!(FileKind::from_name("a.ZIM"), Some(FileKind::Zim));
        assert_eq!(FileKind::from_name("a.markdown"), Some(FileKind::Markdown));
        assert_eq!(FileKind::from_name("a.m4a"), Some(FileKind::Audio));
        assert_eq!(FileKind::from_name("a.webm"), Some(FileKind::Video));
        assert_eq!(FileKind::from_name("a.exe"), None);
        assert_eq!(FileKind::from_name("noext"), None);
    }

    #[test]
    fn upload_name_limits_bytes() {
        // 118 кириллических букв + «.md» = 239 байт: в пределе (с «.txt» расшифровки < 255).
        let ok = format!("{}.md", "я".repeat(118));
        assert!(is_upload_name(&ok));
        // 130 букв = 260 байт > NAME_MAX, хотя символов < 200.
        let long = format!("{}.md", "я".repeat(130));
        assert!(!is_upload_name(&long));
    }

    #[test]
    fn upload_name_rejects_bidi_and_invisible() {
        for c in [
            '\u{202E}', '\u{202A}', '\u{2066}', '\u{2069}', '\u{200F}', '\u{061C}', '\u{200B}',
            '\u{FEFF}',
        ] {
            let n = format!("doc{c}fdp.md");
            assert!(!is_upload_name(&n), "{:?}", c);
        }
        assert!(is_upload_name("Статья — обзор.pdf"));
    }
}
