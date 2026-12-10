use rustmad_fetch::config::Config;

#[test]
fn defaults() {
    let c = Config::parse("").unwrap();
    assert_eq!(c.listen, "0.0.0.0:8097");
    assert_eq!(c.base_url, "http://0.0.0.0:8097");
    assert_eq!(c.curl.to_str(), Some("curl"));
    assert!(c.credentials.is_empty() && c.mqtt.is_none() && c.limit_rate.is_none());
}

#[test]
fn credential_needs_exactly_one_secret() {
    let both =
        "[[credentials]]\nhost = \"h\"\nuser = \"u\"\npassword_file = \"/p\"\nkey_file = \"/k\"\n";
    assert!(Config::parse(both).is_err());
    let none = "[[credentials]]\nhost = \"h\"\nuser = \"u\"\n";
    assert!(Config::parse(none).is_err());
    let one = "[[credentials]]\nhost = \"h\"\nuser = \"u\"\nkey_file = \"/k\"\n";
    assert_eq!(Config::parse(one).unwrap().credentials.len(), 1);
}

#[test]
fn short_token_refused_and_debug_hides_it() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("fetch.toml");
    std::fs::write(&f, "token = \"short\"\n").unwrap();
    assert!(Config::load(&f).is_err());
    let tok = "t".repeat(40);
    std::fs::write(&f, format!("token = \"{tok}\"\n")).unwrap();
    let c = Config::load(&f).unwrap();
    assert!(!format!("{c:?}").contains(&tok));
}

#[test]
fn unknown_key_refused() {
    assert!(Config::parse("nope = 1\n").is_err());
}

#[test]
fn requesters_default_to_none() {
    assert!(Config::parse("").unwrap().requesters.is_empty());
    let c = Config::parse("requesters = [\"maps\"]\n").unwrap();
    assert_eq!(c.requesters, vec!["maps".to_string()]);
}

#[test]
fn sections_override_the_requester_folder() {
    let c = rustmad_fetch::config::Config::parse(
        "token = \"0123456789abcdef0123456789abcdef\"\nroot = \"/r\"\nrequesters = [\"maps\", \"core\"]\n[sections]\ncore = \"/data\"\n",
    )
    .unwrap();
    assert_eq!(c.section("core"), std::path::PathBuf::from("/data"));
    assert_eq!(c.section("maps"), std::path::PathBuf::from("/r/maps"));
}
