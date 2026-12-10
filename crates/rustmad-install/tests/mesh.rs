//! The mesh BBS component in the installer: registry, mesh.toml, core [mesh], compose, local.

use rustmad_install::answers::{Answers, Mode, MqttAnswer, COMPONENTS};
use rustmad_install::components::{
    mesh_core_token, mesh_token, needs_fetch, render_mesh_toml, render_registry,
};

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
        assistant: true,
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
fn mesh_is_a_known_component_without_fetch() {
    assert!(COMPONENTS.contains(&"mesh"));
    assert!(!needs_fetch(&sample(Mode::Docker, &["mesh"])));
    assert!(needs_fetch(&sample(Mode::Docker, &["mesh", "maps"])));
}

#[test]
fn registry_has_mesh_and_keeps_its_token() {
    let a = sample(Mode::Docker, &["mesh"]);
    let first = render_registry(&a, None);
    let r: toml::Value = toml::from_str(&first).unwrap();
    let m = r["component"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"].as_str() == Some("mesh"))
        .unwrap();
    assert_eq!(m["base_url"].as_str(), Some("http://mesh:8098"));
    let t = mesh_token(&first).unwrap();
    assert_eq!(mesh_token(&render_registry(&a, Some(&first))), Some(t));
    let l = render_registry(&sample(Mode::Local, &["mesh"]), None);
    assert!(l.contains("http://127.0.0.1:8098"));
}

#[test]
fn mesh_core_token_is_kept() {
    let fresh = mesh_core_token(None);
    assert!(fresh.len() >= 32);
    assert_eq!(mesh_core_token(Some(&format!("{fresh}\n"))), fresh);
    assert_ne!(mesh_core_token(Some("short")), "short");
}

#[test]
fn mesh_toml_for_docker_and_local() {
    let tok = "T".repeat(32);
    let d: toml::Value = toml::from_str(&render_mesh_toml(
        &sample(Mode::Docker, &["mesh"]),
        &tok,
        "pw",
    ))
    .unwrap();
    assert_eq!(d["listen"].as_str(), Some("0.0.0.0:8098"));
    assert_eq!(d["base_url"].as_str(), Some("http://mesh:8098"));
    assert_eq!(d["token"].as_str(), Some(tok.as_str()));
    assert_eq!(d["state_dir"].as_str(), Some("/var/db/rustmad-mesh"));
    assert_eq!(d["core"]["url"].as_str(), Some("http://core:8090"));
    assert_eq!(
        d["core"]["token_file"].as_str(),
        Some("/usr/local/etc/rustmad/mesh-core.token")
    );
    assert_eq!(d["node"]["transport"].as_str(), Some("http"));
    assert_eq!(
        d["node"]["http_url"].as_str(),
        Some("http://meshtastic.local")
    );
    assert_eq!(d["mqtt"]["host"].as_str(), Some("host.docker.internal"));
    assert_eq!(d["mqtt"]["password"].as_str(), Some("pw"));

    let l: toml::Value = toml::from_str(&render_mesh_toml(
        &sample(Mode::Local, &["mesh"]),
        &tok,
        "pw",
    ))
    .unwrap();
    assert_eq!(l["listen"].as_str(), Some("127.0.0.1:8098"));
    assert_eq!(
        l["state_dir"].as_str(),
        Some(home(&["data", "mesh"]).as_str())
    );
    assert_eq!(l["core"]["url"].as_str(), Some("http://127.0.0.1:8090"));
    assert_eq!(
        l["core"]["token_file"].as_str(),
        Some(home(&["mesh-core.token"]).as_str())
    );
    for k in l.as_table().unwrap().keys() {
        assert!(
            [
                "listen",
                "base_url",
                "token",
                "state_dir",
                "core",
                "node",
                "mqtt"
            ]
            .contains(&k.as_str()),
            "{k}"
        );
    }
}

#[test]
fn core_config_points_at_the_mesh_token() {
    let d = rustmad_install::config::render_config(&sample(Mode::Docker, &["mesh"]), None);
    let v: toml::Value = toml::from_str(&d).unwrap();
    assert_eq!(
        v["mesh"]["token_file"].as_str(),
        Some("/usr/local/etc/rustmad/mesh-core.token")
    );
    let l = rustmad_install::config::render_config(&sample(Mode::Local, &["mesh"]), None);
    let v: toml::Value = toml::from_str(&l).unwrap();
    assert_eq!(
        v["mesh"]["token_file"].as_str(),
        Some(home(&["mesh-core.token"]).as_str())
    );
    let none = rustmad_install::config::render_config(&sample(Mode::Docker, &[]), None);
    assert!(!none.contains("[mesh]"));
}

#[test]
fn compose_has_the_mesh_service() {
    let a = sample(Mode::Docker, &["mesh"]);
    let cfg = rustmad_install::config::render_config(&a, None);
    let (c, _) = rustmad_install::compose::render_compose(&a, &cfg);
    assert!(c.contains("\n  mesh:\n"), "{c}");
    assert!(c.contains("dockerfile: deploy/docker/mesh.Dockerfile"));
    assert!(c.contains("./mesh.toml:/usr/local/etc/rustmad/mesh.toml:ro"));
    assert!(c.contains("./mesh-core.token:/usr/local/etc/rustmad/mesh-core.token:ro"));
    assert!(c.contains("./data/mesh:/var/db/rustmad-mesh"));
    assert!(!c.contains("\n  fetch:\n"));
    let df = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../deploy/docker/mesh.Dockerfile"
    ))
    .unwrap();
    assert!(df.contains("cargo build --release -p rustmad-mesh"));
}

#[test]
fn local_specs_include_mesh() {
    let a = sample(Mode::Local, &["mesh"]);
    let specs = rustmad_install::local::specs(&a, rustmad_install::local::Os::Linux);
    let m = specs.iter().find(|s| s.name == "mesh").expect("mesh spec");
    assert!(m.program.ends_with("rustmad-mesh"));
    // Os::Linux paths use "/" on every build host (the Windows CI runs this too).
    assert_eq!(m.args, vec!["/home/u/rustmad/mesh.toml".to_string()]);
}
