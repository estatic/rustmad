//! Тесты окна импорта из сети (`static/web-import.js`) через `node --test`.
//! Скрипт идёт в node с русскими текстами вместо меток `@@key@@` — как его
//! отдаёт ядро с `lang = "ru"`. Без node тест пропускается с сообщением.

use rustmad_core::i18n::{localize, Esc, Lang};

#[test]
fn web_import_js_node_tests_pass() {
    let root = env!("CARGO_MANIFEST_DIR");
    let dir = std::env::temp_dir().join(format!("rustmad-wi-js-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    let js = std::fs::read_to_string(format!("{root}/static/web-import.js")).unwrap();
    std::fs::write(dir.join("web-import.js"), localize(Lang::Ru, &js, Esc::Js)).unwrap();
    std::fs::copy(
        format!("{root}/static/tests/web-import.test.js"),
        dir.join("tests/web-import.test.js"),
    )
    .unwrap();
    let out = match std::process::Command::new("node")
        .arg("--test")
        .arg(dir.join("tests/web-import.test.js"))
        .output()
    {
        Ok(o) => o,
        Err(_) => {
            eprintln!("node not found: web-import.js tests skipped");
            return;
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
