//! The fetch service (download queue) comes with any component.

use rustmad_install::answers::{Answers, Mode, MqttAnswer};
use rustmad_install::components::{fetch_token, needs_fetch, render_fetch_toml, render_registry};

/// A path under the sample install dir, with the host separator (as the installer writes it).
fn home(parts: &[&str]) -> String {
    parts
        .iter()
        .fold(std::path::PathBuf::from("/home/u/rustmad"), |p, s| {
            p.join(s)
        })
        .display()
        .to_string()
}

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
        index: rustmad_install::answers::IndexChoice::Disk,
        qdrant_url: None,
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
    // ZIM downloads of the core land in its data volume (mounted in fetch).
    assert_eq!(
        d["sections"]["core"].as_str(),
        Some("/var/db/rustmad-fetch/core")
    );
    let l: toml::Value = toml::from_str(&render_fetch_toml(
        &sample(Mode::Local, &["maps"]),
        &tok,
        "pw",
    ))
    .unwrap();
    assert_eq!(l["listen"].as_str(), Some("127.0.0.1:8097"));
    assert_eq!(l["base_url"].as_str(), Some("http://127.0.0.1:8097"));
    assert_eq!(l["root"].as_str(), Some(home(&["data"]).as_str()));
    assert_eq!(
        l["state_dir"].as_str(),
        Some(home(&["data", ".fetch"]).as_str())
    );
    assert_eq!(l["curl"].as_str(), Some("curl"));
    assert_eq!(
        l["requesters"].as_array().unwrap(),
        &vec![
            toml::Value::String("maps".into()),
            toml::Value::String("core".into())
        ]
    );
    // The core library is <data>/library: the core section is <data>.
    assert_eq!(
        l["sections"]["core"].as_str(),
        Some(home(&["data"]).as_str())
    );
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
                "requesters",
                "sections",
                "mqtt"
            ]
            .contains(&k.as_str()),
            "{k}"
        );
    }
}

#[test]
fn compose_has_fetch_with_maps() {
    use rustmad_install::compose::{build_services, render_compose};
    let a = sample(Mode::Docker, &["maps"]);
    let (c, _env) = render_compose(&a, "");
    let block = c
        .split("\n  fetch:\n")
        .nth(1)
        .expect("fetch service")
        .split("\n  maps:")
        .next()
        .unwrap();
    assert!(
        block.contains("dockerfile: deploy/docker/fetch.Dockerfile"),
        "{block}"
    );
    assert!(
        block.contains("./fetch.toml:/usr/local/etc/rustmad/fetch.toml:ro"),
        "{block}"
    );
    assert!(
        block.contains("./data:/var/db/rustmad-fetch/data"),
        "{block}"
    );
    assert!(
        block.contains("fetch-state:/var/db/rustmad-fetch"),
        "{block}"
    );
    assert!(
        block.contains("core-data:/var/db/rustmad-fetch/core"),
        "{block}"
    );
    assert!(!block.contains("ports:"), "{block}");
    assert!(c.contains("\n  fetch-state:\n"), "{c}");
    let b = build_services(&a);
    let f = b.iter().position(|s| *s == "fetch").unwrap();
    assert!(f < b.iter().position(|s| *s == "maps").unwrap());
    assert_eq!(b[0], "core");
}

#[test]
fn compose_without_components_has_no_fetch() {
    use rustmad_install::compose::{build_services, render_compose};
    let a = sample(Mode::Docker, &[]);
    let (c, _) = render_compose(&a, "");
    assert!(!c.contains("fetch"), "{c}");
    assert!(!build_services(&a).contains(&"fetch"));
}

#[test]
fn fetch_dockerfile_has_curl_and_binary() {
    let f = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../deploy/docker/fetch.Dockerfile"
    ))
    .unwrap();
    assert!(f.contains("curl"), "{f}");
    assert!(f.contains("openssh-client"), "{f}");
    assert!(f.contains("-p rustmad-fetch"), "{f}");
    assert!(
        f.contains(r#"CMD ["rustmad-fetch", "/usr/local/etc/rustmad/fetch.toml"]"#),
        "{f}"
    );
}

#[test]
fn local_specs_include_fetch_before_maps() {
    use rustmad_install::local::{specs, Os};
    let a = sample(Mode::Local, &["maps"]);
    let s = specs(&a, Os::Linux);
    let f = s
        .iter()
        .position(|x| x.name == "fetch")
        .expect("fetch spec");
    let m = s.iter().position(|x| x.name == "maps").unwrap();
    assert!(f < m);
    assert!(
        s[f].program.ends_with("target/release/rustmad-fetch"),
        "{}",
        s[f].program
    );
    assert_eq!(s[f].args, vec!["/home/u/rustmad/fetch.toml".to_string()]);
    assert!(!specs(&sample(Mode::Local, &[]), Os::Linux)
        .iter()
        .any(|x| x.name == "fetch"));
}

#[test]
fn curl_ssh_check() {
    use rustmad_install::local::curl_has_ssh;
    assert!(curl_has_ssh(
        "curl 8\nProtocols: dict ftp http https scp sftp\nFeatures: x"
    ));
    assert!(!curl_has_ssh("Protocols: http https sftp\n"));
    assert!(!curl_has_ssh(""));
}
