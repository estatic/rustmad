//! MQTT broker answers and the maps component in Docker and local modes.

use rustmad_install::answers::{parse_args, Answers, Mode, MqttAnswer};
use rustmad_install::components::{maps_token, render_maps_toml, render_registry};
use rustmad_install::compose::{build_services, render_compose};
use rustmad_install::config::{render_config, render_config_with};
use rustmad_install::local::{specs, Os};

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

fn sample(mode: Mode) -> Answers {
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
        components: vec!["maps".into()],
        index: rustmad_install::answers::IndexChoice::Disk,
        qdrant_url: None,
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn parse_mqtt_and_components_flags() {
    let f = parse_args(&args(&[
        "--mqtt-host=10.10.0.5",
        "--mqtt-port=1884",
        "--mqtt-user=bob",
        "--components=maps",
    ]))
    .unwrap();
    let a = Answers::from_defaults(&f);
    assert_eq!(
        a.mqtt,
        Some(MqttAnswer {
            host: "10.10.0.5".into(),
            port: 1884,
            user: "bob".into()
        })
    );
    assert_eq!(a.components, ["maps"]);
    let d = Answers::from_defaults(&parse_args(&args(&["--mqtt-host=h"])).unwrap());
    assert_eq!(d.mqtt.unwrap().user, "rustmad");
}

#[test]
fn mqtt_password_never_a_flag() {
    assert!(parse_args(&args(&["--mqtt-password=x"])).is_err());
}

#[test]
fn unknown_component_rejected() {
    assert!(parse_args(&args(&["--components=radar"])).is_err());
    assert!(parse_args(&args(&["--mqtt-port=x"])).is_err());
}

#[test]
fn maps_without_mqtt_refused() {
    let mut a = sample(Mode::Docker);
    a.mqtt = None;
    let e = a.check().unwrap_err();
    assert!(e.contains("--mqtt-host"), "{e}");
    assert!(sample(Mode::Docker).check().is_ok());
}

#[test]
fn registry_keeps_token_on_rerun() {
    let a = sample(Mode::Docker);
    let first = render_registry(&a, None);
    let doc: toml::Value = toml::from_str(&first).unwrap();
    let c = doc["component"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"].as_str() == Some("maps"))
        .unwrap();
    assert_eq!(c["base_url"].as_str(), Some("http://maps:8096"));
    let tok = maps_token(&first).unwrap();
    assert!(tok.len() >= 32);
    assert_eq!(maps_token(&render_registry(&a, Some(&first))).unwrap(), tok);
    let local = render_registry(&sample(Mode::Local), None);
    assert!(local.contains("http://127.0.0.1:8096"), "{local}");
}

#[test]
fn maps_toml_for_docker_and_local() {
    let d: toml::Value = toml::from_str(&render_maps_toml(
        &sample(Mode::Docker),
        "T".repeat(32).as_str(),
        "pw",
    ))
    .unwrap();
    assert_eq!(d["listen"].as_str(), Some("0.0.0.0:8096"));
    assert_eq!(d["base_url"].as_str(), Some("http://maps:8096"));
    assert_eq!(d["dir"].as_str(), Some("/var/db/rustmad-maps"));
    assert_eq!(d["versatiles"].as_str(), Some("/usr/local/bin/versatiles"));
    // A broker on the host is reached from containers through host.docker.internal.
    assert_eq!(d["mqtt"]["host"].as_str(), Some("host.docker.internal"));
    assert_eq!(d["mqtt"]["password"].as_str(), Some("pw"));
    let l: toml::Value = toml::from_str(&render_maps_toml(
        &sample(Mode::Local),
        "T".repeat(32).as_str(),
        "pw",
    ))
    .unwrap();
    assert_eq!(l["listen"].as_str(), Some("127.0.0.1:8096"));
    assert_eq!(l["dir"].as_str(), Some(home(&["data", "maps"]).as_str()));
    assert_eq!(
        l["versatiles"].as_str(),
        Some(home(&["bin", "versatiles"]).as_str())
    );
    assert_eq!(l["mqtt"]["host"].as_str(), Some("localhost"));
}

#[test]
fn core_config_has_mqtt_and_keeps_password() {
    let a = sample(Mode::Local);
    let first = render_config_with(&a, None, Some("secret"));
    let doc: toml::Value = toml::from_str(&first).unwrap();
    assert_eq!(doc["mqtt"]["password"].as_str(), Some("secret"));
    assert_eq!(doc["mqtt"]["host"].as_str(), Some("localhost"));
    assert_eq!(
        doc["components_file"].as_str(),
        Some(home(&["components.toml"]).as_str())
    );
    let again: toml::Value = toml::from_str(&render_config_with(&a, Some(&first), None)).unwrap();
    assert_eq!(again["mqtt"]["password"].as_str(), Some("secret"));
    let docker: toml::Value =
        toml::from_str(&render_config_with(&sample(Mode::Docker), None, Some("s"))).unwrap();
    assert_eq!(
        docker["mqtt"]["host"].as_str(),
        Some("host.docker.internal")
    );
    assert!(
        docker.get("components_file").is_none(),
        "docker uses the default path"
    );
    let mut plain = sample(Mode::Local);
    plain.mqtt = None;
    plain.components.clear();
    assert!(!render_config(&plain, None).contains("[mqtt]"));
}

#[test]
fn compose_has_maps_bind_mount_and_no_port() {
    let a = sample(Mode::Docker);
    let (compose, env) = render_compose(&a, &render_config_with(&a, None, Some("pw")));
    let at = compose.find("  maps:").expect("maps service");
    let maps = &compose[at..];
    // The block ends at the next top-level key or service (two spaces, then a letter).
    let end = maps
        .match_indices('\n')
        .map(|(i, _)| i)
        .find(|&i| {
            let rest = &maps[i + 1..];
            rest.starts_with("volumes:")
                || (rest.starts_with("  ")
                    && rest[2..].starts_with(|c: char| c.is_ascii_lowercase()))
        })
        .unwrap_or(maps.len());
    let maps = &maps[..end];
    assert!(
        maps.contains("dockerfile: deploy/docker/maps.Dockerfile"),
        "{maps}"
    );
    assert!(maps.contains("./data/maps:/var/db/rustmad-maps"), "{maps}");
    assert!(
        maps.contains("./maps.toml:/usr/local/etc/rustmad/maps.toml:ro"),
        "{maps}"
    );
    assert!(!maps.contains("ports:"), "{maps}");
    assert!(compose.contains("./components.toml:/usr/local/etc/rustmad/components.toml:ro"));
    assert!(
        !compose.contains("pw") && !env.contains("pw"),
        "password leaked"
    );
    assert_eq!(build_services(&a), ["core", "fetch", "maps"]);
}

#[test]
fn local_specs_include_maps() {
    let s = specs(&sample(Mode::Local), Os::Linux);
    let m = s.iter().find(|s| s.name == "maps").expect("maps spec");
    assert_eq!(m.program, "/src/rustmad/target/release/rustmad-maps");
    assert_eq!(m.args, ["/home/u/rustmad/maps.toml"]);
}

#[test]
fn maps_dockerfile_installs_versatiles() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../deploy/docker/maps.Dockerfile");
    let d = std::fs::read_to_string(p).unwrap();
    assert!(
        d.contains("cargo install --locked versatiles@5.16.0"),
        "{d}"
    );
    assert!(d.contains("-p rustmad-maps"), "{d}");
    assert!(d.contains("fetch-assets"), "{d}");
}

#[test]
fn core_client_id_is_unique_and_kept() {
    // The broker is shared with other rustmad installs: the same client id would make
    // the broker drop one core every time the other connects.
    let a = sample(Mode::Docker);
    let first = render_config_with(&a, None, Some("pw"));
    let doc: toml::Value = toml::from_str(&first).unwrap();
    let id = doc["mqtt"]["client_id"].as_str().unwrap().to_string();
    assert!(
        id.starts_with("rustmad-core-") && id.len() > "rustmad-core-".len() + 6,
        "{id}"
    );
    let other: toml::Value = toml::from_str(&render_config_with(&a, None, Some("pw"))).unwrap();
    assert_ne!(other["mqtt"]["client_id"].as_str().unwrap(), id);
    let again: toml::Value = toml::from_str(&render_config_with(&a, Some(&first), None)).unwrap();
    assert_eq!(again["mqtt"]["client_id"].as_str().unwrap(), id);
}
