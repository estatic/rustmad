//! Тесты разбора Markdown в чате (`static/md.js`) через `node --test`.
//! Без node тест пропускается с сообщением.

#[test]
fn md_js_node_tests_pass() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/static/tests/md.test.js");
    let out = match std::process::Command::new("node")
        .arg("--test")
        .arg(dir)
        .output()
    {
        Ok(o) => o,
        Err(_) => {
            eprintln!("node not found: md.js tests skipped");
            return;
        }
    };
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
