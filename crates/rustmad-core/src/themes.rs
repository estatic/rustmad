//! Темы UI. Тема — каталог `themes/<имя>/theme.css`. Имя темы проверяется (без обхода пути).

use std::fs;
use std::path::Path;

/// Имя темы: латиница/цифры/`-`/`_`, не пусто, не `.`/`..`.
pub fn is_valid_theme_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Имена тем: подкаталоги `dir` с файлом `theme.css`. Отсортированы.
pub fn discover(dir: &Path) -> Vec<String> {
    let mut themes = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return themes;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if is_valid_theme_name(&name) && dir.join(&name).join("theme.css").is_file() {
            themes.push(name);
        }
    }
    themes.sort();
    themes
}

/// CSS выбранной темы. Неизвестная или небезопасная тема → тема `default`.
/// Возвращает (css, имя_применённой_темы). Если и default недоступна — пусто.
pub fn css(dir: &Path, requested: &str, default: &str) -> (String, String) {
    for name in [requested, default] {
        if is_valid_theme_name(name) {
            if let Ok(css) = fs::read_to_string(dir.join(name).join("theme.css")) {
                return (css, name.to_string());
            }
        }
    }
    (String::new(), String::new())
}
