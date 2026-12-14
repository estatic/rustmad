use rustmad_sync::config::Config;

#[test]
fn tokens_come_from_files() {
    let d = tempfile::tempdir().unwrap();
    let w = |n: &str, v: &str| {
        let p = d.path().join(n);
        std::fs::write(&p, format!("{v}\n")).unwrap();
        p
    };
    let t = w("sync.token", &"a".repeat(64));
    let c = w("core.token", &"b".repeat(64));
    let m = w("maps.token", &"c".repeat(64));
    let cfg = d.path().join("sync.toml");
    std::fs::write(
        &cfg,
        format!(
            "node_name = \"n\"\ntoken_file = \"{}\"\ncore_token_file = \"{}\"\nmaps_token_file = \"{}\"\n",
            t.display(),
            c.display(),
            m.display()
        ),
    )
    .unwrap();
    let Ok(c) = Config::load(&cfg) else {
        panic!("load")
    };
    assert_eq!(c.token, "a".repeat(64));
    assert_eq!(c.core_token, "b".repeat(64));
    assert_eq!(c.maps_token, "c".repeat(64));
}

#[test]
fn missing_token_file_is_an_error() {
    let d = tempfile::tempdir().unwrap();
    let cfg = d.path().join("sync.toml");
    std::fs::write(&cfg, "node_name = \"n\"\ntoken_file = \"/nonexistent/x\"\n").unwrap();
    let Err(e) = Config::load(&cfg) else {
        panic!("loaded")
    };
    assert!(e.contains("token_file"), "{e}");
}
