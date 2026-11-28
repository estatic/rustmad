//! v3 H.1: расшифровка аудио и видео в текст.
//!
//! `ffmpeg` переводит файл в WAV 16 кГц моно, `whisper-cli` (whisper.cpp) пишет текст.
//! Программы запускаются напрямую, без shell. Временные файлы удаляются всегда.

use crate::config::TranscribeCfg;
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum TranscribeError {
    #[error("программа не найдена: {0}")]
    Missing(String),
    #[error("{program} завершилась с ошибкой: {stderr}")]
    Failed { program: String, stderr: String },
    #[error("в записи не распознана речь")]
    NoSpeech,
    #[error("transcription io: {0}")]
    Io(String),
    #[error("расшифровка не уложилась в {0} с (transcribe.timeout_secs)")]
    Timeout(u64),
}

/// Удаляет временные файлы при выходе из `transcribe` (в том числе по ошибке).
struct TempFiles(Vec<PathBuf>);

impl Drop for TempFiles {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Группа процессов программы. Сброс до завершения (тайм-аут, отмена) — SIGKILL всей
/// группе: обёртки-скрипты запускают ffmpeg/whisper дочерними процессами.
struct GroupKill(Option<i32>);

impl Drop for GroupKill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.0 {
            // SAFETY: kill(2) без указателей; отрицательный pid — группа pgid.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        // Windows: no process groups here; `kill_on_drop` stops the direct child.
        #[cfg(not(unix))]
        let _ = self.0;
    }
}

async fn run(program: &Path, args: &[&std::ffi::OsStr]) -> Result<(), TranscribeError> {
    let name = program.display().to_string();
    let mut cmd = Command::new(program);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
                TranscribeError::Missing(name.clone())
            }
            _ => TranscribeError::Io(e.to_string()),
        })?;
    let mut group = GroupKill(child.id().and_then(|p| i32::try_from(p).ok()));
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| TranscribeError::Io(e.to_string()))?;
    // Программа завершилась сама: группу не трогать (её номер может занять другой процесс).
    group.0 = None;
    if out.status.success() {
        return Ok(());
    }
    // Хвост stderr: последние 300 символов.
    let err = String::from_utf8_lossy(&out.stderr);
    let tail: String = err
        .trim()
        .chars()
        .rev()
        .take(300)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Err(TranscribeError::Failed {
        program: name,
        stderr: tail,
    })
}

/// Временный файл расшифровки: `rustmad-tr-<32 hex>.wav|txt`.
fn is_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("rustmad-tr-") else {
        return false;
    };
    let Some((id, ext)) = rest.split_once('.') else {
        return false;
    };
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && matches!(ext, "wav" | "txt")
}

/// Удаляет временные файлы расшифровки, оставшиеся после сбоя службы (SIGKILL,
/// отключение питания): только обычные файлы по шаблону и не новее `min_age`
/// (файлы идущей сейчас расшифровки не трогать). Возвращает число удалённых.
pub fn sweep_temp(dir: &Path, min_age: std::time::Duration) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_temp_name(name) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age >= min_age);
        if meta.is_file() && old && std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Текст речи из аудио- или видеофайла. Не больше `cfg.timeout_secs` на всё;
/// `0` — без предела.
pub async fn transcribe(cfg: &TranscribeCfg, input: &Path) -> Result<String, TranscribeError> {
    if cfg.timeout_secs == 0 {
        return transcribe_inner(cfg, input).await;
    }
    let limit = std::time::Duration::from_secs(cfg.timeout_secs);
    tokio::time::timeout(limit, transcribe_inner(cfg, input))
        .await
        .unwrap_or(Err(TranscribeError::Timeout(cfg.timeout_secs)))
}

async fn transcribe_inner(cfg: &TranscribeCfg, input: &Path) -> Result<String, TranscribeError> {
    let base = std::env::temp_dir().join(format!("rustmad-tr-{}", uuid::Uuid::new_v4().simple()));
    let wav = base.with_extension("wav");
    let txt = base.with_extension("txt");
    let _cleanup = TempFiles(vec![wav.clone(), txt.clone()]);
    let os = |s: &'static str| std::ffi::OsStr::new(s);
    run(
        &cfg.ffmpeg,
        &[
            os("-nostdin"),
            os("-y"),
            os("-i"),
            input.as_os_str(),
            os("-ar"),
            os("16000"),
            os("-ac"),
            os("1"),
            os("-f"),
            os("wav"),
            wav.as_os_str(),
        ],
    )
    .await?;
    run(
        &cfg.whisper,
        &[
            os("-m"),
            cfg.model.as_os_str(),
            os("-l"),
            os("auto"),
            os("-nt"),
            os("-otxt"),
            os("-of"),
            base.as_os_str(),
            os("-f"),
            wav.as_os_str(),
        ],
    )
    .await?;
    let text = tokio::fs::read_to_string(&txt)
        .await
        .map_err(|e| TranscribeError::Io(e.to_string()))?;
    let text = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return Err(TranscribeError::NoSpeech);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sweep_removes_only_old_temp_files() {
        let dir = std::env::temp_dir().join(format!("rustmad-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let id = "0123456789abcdef0123456789abcdef";
        let wav = dir.join(format!("rustmad-tr-{id}.wav"));
        let txt = dir.join(format!("rustmad-tr-{id}.txt"));
        let other = dir.join("rustmad-tr-notes.txt");
        let sub = dir.join(format!("rustmad-tr-{id}.wav.d"));
        let test_dir = dir.join("rustmad-tr-hung-123");
        for p in [&wav, &txt, &other] {
            std::fs::write(p, b"x").unwrap();
        }
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&test_dir).unwrap();
        // Свежие файлы (идущая расшифровка) остаются.
        assert_eq!(sweep_temp(&dir, Duration::from_secs(3600)), 0);
        assert!(wav.exists());
        // Старые — удаляются; чужие имена и каталоги — нет.
        assert_eq!(sweep_temp(&dir, Duration::ZERO), 2);
        assert!(!wav.exists() && !txt.exists());
        assert!(other.exists() && sub.exists() && test_dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
