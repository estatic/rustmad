//! v3 G.3: очередь автоиндексирования и запуск индексации файла.
//!
//! Флаг `ingest.auto_index` читается из `rustmad.toml` на каждом шаге: переключатель
//! в настройках действует сразу, без перезапуска службы.

use crate::files::FileState;
use crate::http::AppState;
use crate::jobs::StartError;
use crate::search::DEFAULT_COLLECTION;

/// Пауза между шагами очереди.
pub const TICK: std::time::Duration = std::time::Duration::from_secs(10);

/// Включено ли автоиндексирование: значение из файла конфигурации; нет файла — выключено.
pub fn enabled(state: &AppState) -> bool {
    crate::ops::get_settings(state)
        .ok()
        .and_then(|v| v["ingest.auto_index"].as_bool())
        .unwrap_or(false)
}

/// Запуск индексации файла по имени (кнопка «Индексировать» и очередь).
/// ZIM продолжается с сохранённого офсета.
pub fn index_file(state: &AppState, name: &str) -> Result<String, StartError> {
    start(state, name, false)
}

/// Запуск индексации; `from_start` — с нуля, офсет продолжения сброшен
/// (кнопка «С начала»: полный проход чистит источники старых версий).
pub fn start(state: &AppState, name: &str, from_start: bool) -> Result<String, StartError> {
    let ingest = state
        .ingest()
        .ok_or_else(|| StartError::Invalid("ingest is not configured".into()))?;
    let files = state
        .files()
        .cloned()
        .ok_or_else(|| StartError::Invalid("uploads are not configured".into()))?;
    if files.get(name).is_none() {
        return Err(StartError::Invalid(format!("file {name:?} not found")));
    }
    ingest.start_file_from(files, name, DEFAULT_COLLECTION, from_start)
}

/// Один шаг очереди: нет задачи — запустить самый старый файл `new`.
/// Автоиндекс выключен — только файлы, прерванные перезапуском службы, и файлы
/// импорта с мержем (`force_index`).
/// Временный сбой без автоиндекса ждёт ручного запуска: нет повтора каждые 10 с.
/// Файл, который нельзя индексировать, получает `failed` с причиной: очередь не стоит.
pub async fn tick(state: &AppState) -> Option<String> {
    // Идёт переезд индекса — очередь стоит, файлы не получают `failed`.
    if state.ingest()?.is_busy() || state.search().store().is_migrating() {
        return None;
    }
    let auto = enabled(state);
    let files = state.files()?.clone();
    let mut queue: Vec<_> = files
        .list()
        .ok()?
        .into_iter()
        .filter(|f| f.state == FileState::New && (auto || f.interrupted || f.force_index))
        .collect();
    queue.sort_by(|a, b| a.uploaded.cmp(&b.uploaded));
    for f in queue {
        match index_file(state, &f.name) {
            Ok(id) => return Some(id),
            Err(StartError::Busy) => return None,
            Err(e) => {
                eprintln!("rustmad-core: autoindex {:?}: {e}", f.name);
                let _ = files.set_state(&f.name, FileState::Failed, None, Some(e.to_string()));
            }
        }
    }
    None
}
