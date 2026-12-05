use rustmad_install::answers::{Answers, Mode};
use rustmad_install::compose::render_compose;
use rustmad_install::config::render_config;

fn sample() -> Answers {
    Answers {
        lang: "en".into(),
        mode: Mode::Docker,
        dir: "/tmp/x".into(),
        provider_url: "http://host.docker.internal:11434".into(),
        chat_model: "qwen3:8b".into(),
        embed_model: "nomic-embed-text".into(),
        assistant: true,
        wiki: true,
        repo: "/src/rustmad".into(),
        mqtt: None,
        components: vec![],
        index: rustmad_install::answers::IndexChoice::Disk,
        qdrant_url: None,
    }
}

#[test]
fn compose_has_services_ports_on_localhost_and_no_secrets() {
    let a = sample();
    let cfg = render_config(&a, None);
    let (compose, env) = render_compose(&a, &cfg);
    for svc in ["  core:", "  kiwix:", "  wiki:", "  assistant:"] {
        assert!(compose.contains(svc), "{svc}\n{compose}");
    }
    for p in [
        "127.0.0.1:8090:8090",
        "127.0.0.1:8080:8080",
        "127.0.0.1:8081:8081",
    ] {
        assert!(compose.contains(p), "{p}");
    }
    assert!(
        !compose.contains("42617:"),
        "assistant gateway is not published"
    );
    assert!(compose.contains("context: /src/rustmad"));
    assert!(compose.contains("host.docker.internal:host-gateway"));
    let doc: toml::Value = toml::from_str(&cfg).unwrap();
    for k in ["api_token", "agent_ops_token"] {
        let t = doc[k].as_str().unwrap();
        assert!(!compose.contains(t), "{k} leaked into compose.yaml");
        assert!(env.contains(t), "{k} missing in .env");
    }
    assert!(env.contains("CHAT_MODEL=qwen3:8b"));
    assert!(env.contains("PROVIDER_URL=http://host.docker.internal:11434"));
}

#[test]
fn compose_without_optional_services() {
    let mut a = sample();
    a.wiki = false;
    a.assistant = false;
    let (compose, env) = render_compose(&a, &render_config(&a, None));
    assert!(!compose.contains("  wiki:"));
    assert!(!compose.contains("  assistant:"));
    assert!(!env.contains("ZC_API_TOKEN"));
}

#[test]
fn desktop_engine_keeps_its_own_host_name() {
    // Rancher Desktop and Docker Desktop map host.docker.internal to the host themselves;
    // `host-gateway` would point to their VM instead.
    let a = sample();
    let cfg = render_config(&a, None);
    let (compose, _) = rustmad_install::compose::render_compose_for(&a, &cfg, false);
    assert!(!compose.contains("extra_hosts"), "{compose}");
    let (compose, _) = rustmad_install::compose::render_compose_for(&a, &cfg, true);
    assert_eq!(
        compose.matches("host.docker.internal:host-gateway").count(),
        2
    );
}

#[test]
fn detects_desktop_engines_from_docker_info() {
    use rustmad_install::compose::needs_host_gateway;
    assert!(!needs_host_gateway(
        "lima-rancher-desktop|Alpine Linux v3.23"
    ));
    assert!(!needs_host_gateway("docker-desktop|Docker Desktop"));
    assert!(needs_host_gateway("myhost|Arch Linux"));
    assert!(needs_host_gateway(""));
}

#[test]
fn images_are_built_one_by_one() {
    let mut a = sample();
    assert_eq!(
        rustmad_install::compose::build_services(&a),
        vec!["core", "wiki", "assistant"]
    );
    a.wiki = false;
    a.assistant = false;
    assert_eq!(rustmad_install::compose::build_services(&a), vec!["core"]);
}
