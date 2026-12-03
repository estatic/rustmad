use rustmad_install::answers::{parse_args, Answers, Mode};
use rustmad_install::config::render_config;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn get<'a>(doc: &'a toml::Value, path: &str) -> &'a toml::Value {
    path.split('.').fold(doc, |v, k| &v[k])
}

#[test]
fn args_parse_all_flags() {
    let a = parse_args(&args(&[
        "--lang=en",
        "--mode=docker",
        "--dir=/opt/rm",
        "--provider-url=http://o:11434",
        "--chat-model=qwen3:8b",
        "--embed-model=nomic-embed-text",
        "--no-wiki",
        "--yes",
    ]))
    .unwrap();
    assert_eq!(a.lang.as_deref(), Some("en"));
    assert_eq!(a.mode, Some(Mode::Docker));
    assert_eq!(a.dir.as_deref(), Some(std::path::Path::new("/opt/rm")));
    assert_eq!(a.wiki, Some(false));
    assert_eq!(a.assistant, None);
    assert!(a.yes);
    assert!(parse_args(&args(&["--lang=xx"])).is_err());
    assert!(parse_args(&args(&["--mode=k8s"])).is_err());
    assert!(parse_args(&args(&["--bogus"])).is_err());
}

#[test]
fn answers_defaults_with_yes() {
    let a = parse_args(&args(&["--yes", "--mode=local"])).unwrap();
    let ans = Answers::from_defaults(&a);
    assert_eq!(ans.lang, "en");
    assert_eq!(ans.mode, Mode::Local);
    assert_eq!(ans.provider_url, "http://localhost:11434");
    assert!(ans.assistant && ans.wiki);
}

fn sample(mode: Mode) -> Answers {
    Answers {
        lang: "en".into(),
        mode,
        dir: "/tmp/x".into(),
        provider_url: "http://o:11434".into(),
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
fn config_local_uses_localhost_and_disk_index() {
    let doc: toml::Value = toml::from_str(&render_config(&sample(Mode::Local), None)).unwrap();
    assert_eq!(get(&doc, "ui.lang").as_str(), Some("en"));
    assert_eq!(get(&doc, "index.backend").as_str(), Some("disk"));
    assert_eq!(
        get(&doc, "kiwix_url").as_str(),
        Some("http://localhost:8080")
    );
    assert_eq!(
        get(&doc, "wiki_url").as_str(),
        Some("http://localhost:8081")
    );
    assert_eq!(
        get(&doc, "zeroclaw_url").as_str(),
        Some("http://localhost:42617")
    );
    assert_eq!(get(&doc, "listen").as_str(), Some("127.0.0.1:8090"));
    assert_eq!(
        get(&doc, "provider.base_url").as_str(),
        Some("http://o:11434")
    );
    assert_eq!(get(&doc, "provider.model").as_str(), Some("qwen3:8b"));
    let hosts: Vec<&str> = doc["allowed_hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(hosts, vec!["localhost", "127.0.0.1"]);
}

#[test]
fn config_docker_uses_service_names() {
    let doc: toml::Value = toml::from_str(&render_config(&sample(Mode::Docker), None)).unwrap();
    assert_eq!(get(&doc, "kiwix_url").as_str(), Some("http://kiwix:8080"));
    assert_eq!(get(&doc, "wiki_url").as_str(), Some("http://wiki:8081"));
    assert_eq!(
        get(&doc, "zeroclaw_url").as_str(),
        Some("http://assistant:42617")
    );
    assert_eq!(get(&doc, "listen").as_str(), Some("0.0.0.0:8090"));
    assert_eq!(
        get(&doc, "index.dir").as_str(),
        Some("/var/db/rustmad/index")
    );
}

#[test]
fn config_tokens_generated_once_and_kept() {
    let first = render_config(&sample(Mode::Local), None);
    let doc: toml::Value = toml::from_str(&first).unwrap();
    let toks: Vec<String> = ["api_token", "ops_token", "agent_ops_token"]
        .iter()
        .map(|k| doc[k].as_str().unwrap().to_string())
        .collect();
    for t in &toks {
        assert_eq!(t.len(), 64);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
    }
    assert!(toks[0] != toks[1] && toks[1] != toks[2]);
    let again: toml::Value =
        toml::from_str(&render_config(&sample(Mode::Local), Some(&first))).unwrap();
    for (k, t) in ["api_token", "ops_token", "agent_ops_token"]
        .iter()
        .zip(&toks)
    {
        assert_eq!(again[k].as_str(), Some(t.as_str()));
    }
}

#[test]
fn config_without_wiki_and_assistant() {
    let mut a = sample(Mode::Local);
    a.wiki = false;
    a.assistant = false;
    let doc: toml::Value = toml::from_str(&render_config(&a, None)).unwrap();
    assert!(doc.get("wiki_url").is_none());
    assert!(doc.get("zeroclaw_url").is_none());
}

#[test]
fn rendered_config_loads_in_core() {
    for mode in [Mode::Local, Mode::Docker] {
        let text = render_config(&sample(mode), None);
        let cfg = rustmad_core::config::Config::from_toml_str(&text, |_| None).unwrap();
        assert_eq!(cfg.ui.lang, rustmad_core::i18n::Lang::En);
        assert_eq!(cfg.index.backend, rustmad_core::config::Backend::Disk);
    }
}
