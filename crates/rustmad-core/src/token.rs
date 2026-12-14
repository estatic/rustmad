//! API-токен. Если не задан в конфиге — генерируется и сохраняется в файл,
//! чтобы другие службы (ZeroClaw и т.п.) могли его переиспользовать.

use std::fs;
use std::io;
use std::path::Path;

/// Возвращает рабочий токен:
/// - задан непустым в конфиге → он (файл не трогаем);
/// - иначе непустой из файла → он (переиспользование);
/// - иначе генерируем, пишем в файл (права 0600) и возвращаем.
pub fn ensure_api_token(configured: Option<&str>, file: &Path) -> io::Result<String> {
    if let Some(t) = configured {
        if !t.trim().is_empty() {
            return Ok(t.trim().to_string());
        }
    }
    if let Ok(existing) = fs::read_to_string(file) {
        if !existing.trim().is_empty() {
            return Ok(existing.trim().to_string());
        }
    }
    let token = uuid::Uuid::new_v4().simple().to_string();
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    write_private(file, &token)?;
    Ok(token)
}

#[cfg(unix)]
fn write_private(file: &Path, token: &str) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    f.write_all(token.as_bytes())?;
    f.write_all(b"\n")
}

#[cfg(not(unix))]
fn write_private(file: &Path, token: &str) -> io::Result<()> {
    fs::write(file, format!("{token}\n"))
}

/// A token that may be off: the configured value (when not empty), else the file's first
/// line, else None (no file or an empty one).
pub fn optional_token(configured: Option<&str>, file: &Path) -> io::Result<Option<String>> {
    if let Some(t) = configured.filter(|t| !t.is_empty()) {
        return Ok(Some(t.to_string()));
    }
    match std::fs::read_to_string(file) {
        Ok(t) => Ok(Some(t.trim().to_string()).filter(|t| !t.is_empty())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rustmad-tok-{name}-{}", std::process::id()))
    }

    #[test]
    fn configured_token_wins_and_writes_no_file() {
        let f = tmp("cfg");
        let _ = fs::remove_file(&f);
        assert_eq!(ensure_api_token(Some("explicit"), &f).unwrap(), "explicit");
        assert!(!f.exists(), "заданный токен не должен писать файл");
    }

    #[test]
    fn generates_persists_and_reuses() {
        let f = tmp("gen");
        let _ = fs::remove_file(&f);
        let a = ensure_api_token(None, &f).unwrap();
        assert!(a.len() >= 16, "слишком короткий токен: {a}");
        assert!(f.exists(), "файл токена должен быть создан");
        assert_eq!(
            ensure_api_token(None, &f).unwrap(),
            a,
            "повторно — тот же токен"
        );
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn empty_configured_falls_through_to_generation() {
        let f = tmp("empty");
        let _ = fs::remove_file(&f);
        let t = ensure_api_token(Some("   "), &f).unwrap();
        assert!(!t.trim().is_empty());
        assert!(f.exists());
        let _ = fs::remove_file(&f);
    }
}
