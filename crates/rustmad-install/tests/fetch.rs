//! The fetch service (download queue) comes with any component.

use rustmad_install::answers::{Answers, Mode, MqttAnswer};
use rustmad_install::components::{fetch_token, needs_fetch, render_fetch_toml, render_registry};

fn sample(mode: Mode, components: &[&str]) -> Answers {
    Answers {
        lang: "en".into(),
        mode,
        dir: "/home/u/rustmad".into(),
        provider_url: "http://localhost:11434".into(),
        chat_model: "qwen3:8b".into(),
        embed_model: "nomic-embed-text".into(),
        assistant: false,
        wiki: false,
        repo: "/src/rustmad".into(),
        mqtt: Some(MqttAnswer {
            host: "localhost".into(),
            port: 1883,
            user: "rustmad".into(),
        }),
        components: components.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn registry_has_fetch_with_any_component() {
    let a = sample(Mode::Docker, &["maps"]);
    assert!(needs_fetch(&a));
    let r: toml::Value = toml::from_str(&render_registry(&a, None)).unwrap();
    let ids: Vec<&str> = r["component"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"maps") && ids.contains(&"fetch"), "{ids:?}");
    let f = r["component"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"].as_str() == Some("fetch"))
        .unwrap();
    assert_eq!(f["base_url"].as_str(), Some("http://fetch:8097"));
    let none = sample(Mode::Docker, &[]);
    assert!(!needs_fetch(&none));
    assert!(!render_registry(&none, None).contains("fetch"));
}

#[test]
fn fetch_token_kept_on_rerun() {
    let a = sample(Mode::Local, &["maps"]);
    let first = render_registry(&a, None);
    let t = fetch_token(&first).unwrap();
    assert!(t.len() >= 32);
    assert_eq!(fetch_token(&render_registry(&a, Some(&first))), Some(t));
}

#[test]
fn fetch_toml_for_docker_and_local() {
    let tok = "T".repeat(32);
    let d: toml::Value = toml::from_str(&render_fetch_toml(
        &sample(Mode::Docker, &["maps"]),
        &tok,
        "pw",
    ))
    .unwrap();
    assert_eq!(d["listen"].as_str(), Some("0.0.0.0:8097"));
    assert_eq!(d["base_url"].as_str(), Some("http://fetch:8097"));
    assert_eq!(d["token"].as_str(), Some(tok.as_str()));
    assert_eq!(d["root"].as_str(), Some("/var/db/rustmad-fetch/data"));
    assert_eq!(d["state_dir"].as_str(), Some("/var/db/rustmad-fetch"));
    assert_eq!(d["mqtt"]["host"].as_str(), Some("host.docker.internal"));
    assert_eq!(d["mqtt"]["password"].as_str(), Some("pw"));
    let l: toml::Value = toml::from_str(&render_fetch_toml(
        &sample(Mode::Local, &["maps"]),
        &tok,
        "pw",
    ))
    .unwrap();
    assert_eq!(l["listen"].as_str(), Some("127.0.0.1:8097"));
    assert_eq!(l["base_url"].as_str(), Some("http://127.0.0.1:8097"));
    assert_eq!(l["root"].as_str(), Some("/home/u/rustmad/data"));
    assert_eq!(l["state_dir"].as_str(), Some("/home/u/rustmad/data/.fetch"));
    assert_eq!(l["curl"].as_str(), Some("curl"));
    assert_eq!(l["mqtt"]["host"].as_str(), Some("localhost"));
    // The fetch config parses in the fetch crate's terms (no unknown keys).
    for k in l.as_table().unwrap().keys() {
        assert!(
            [
                "listen",
                "base_url",
                "token",
                "root",
                "state_dir",
                "curl",
                "mqtt"
            ]
            .contains(&k.as_str()),
            "{k}"
        );
    }
}
