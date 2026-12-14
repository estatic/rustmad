use rustmad_core::token::optional_token;

#[test]
fn optional_token_from_config_file_or_none() {
    let d = std::env::temp_dir().join(format!("rustmad-token-opt-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("sync-ops.token");
    let _ = std::fs::remove_file(&f);
    assert_eq!(optional_token(None, &f).unwrap(), None);
    std::fs::write(&f, format!("{}\n", "s".repeat(64))).unwrap();
    assert_eq!(optional_token(None, &f).unwrap(), Some("s".repeat(64)));
    assert_eq!(optional_token(Some(""), &f).unwrap(), Some("s".repeat(64)));
    assert_eq!(
        optional_token(Some("inline"), &f).unwrap(),
        Some("inline".into())
    );
    std::fs::write(&f, "\n").unwrap();
    assert_eq!(optional_token(None, &f).unwrap(), None);
    let _ = std::fs::remove_dir_all(&d);
}
