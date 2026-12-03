use rustmad_install::answers::{Answers, Mode};
use rustmad_install::local::{render_local, render_zeroclaw_config, specs, Os};

fn sample() -> Answers {
    Answers {
        lang: "en".into(),
        mode: Mode::Local,
        dir: "/home/u/rustmad".into(),
        provider_url: "http://localhost:11434".into(),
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
fn specs_cover_selected_services() {
    let names: Vec<String> = specs(&sample(), Os::Linux)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, vec!["core", "kiwix", "wiki", "assistant"]);
    let mut a = sample();
    a.wiki = false;
    a.assistant = false;
    let names: Vec<String> = specs(&a, Os::Linux).into_iter().map(|s| s.name).collect();
    assert_eq!(names, vec!["core", "kiwix"]);
}

#[test]
fn systemd_user_units() {
    let files = render_local(&sample(), Os::Linux);
    let core = files
        .iter()
        .find(|f| {
            f.path
                .ends_with(".config/systemd/user/rustmad-core.service")
        })
        .unwrap();
    assert!(
        core.content.contains(
            "ExecStart=/src/rustmad/target/release/rustmad-core /home/u/rustmad/rustmad.toml"
        ),
        "{}",
        core.content
    );
    assert!(core.content.contains("Restart=on-failure"));
    assert!(core.content.contains("WantedBy=default.target"));
    let wiki = files
        .iter()
        .find(|f| f.path.ends_with("rustmad-wiki.service"))
        .unwrap();
    assert!(wiki
        .content
        .contains("--address 127.0.0.1 --port 8081 /home/u/rustmad/data/wiki.db"));
    let zc = files
        .iter()
        .find(|f| f.path.ends_with("rustmad-assistant.service"))
        .unwrap();
    assert!(zc.content.contains("daemon --host 127.0.0.1"));
    assert!(zc
        .content
        .contains("Environment=HOME=/home/u/rustmad/assistant"));
}

#[test]
fn launchd_agents_are_well_formed() {
    let files = render_local(&sample(), Os::MacOs);
    let core = files
        .iter()
        .find(|f| {
            f.path
                .ends_with("Library/LaunchAgents/org.rustmad.core.plist")
        })
        .unwrap();
    let c = &core.content;
    assert!(c.starts_with("<?xml"));
    assert!(c.contains("<string>/src/rustmad/target/release/rustmad-core</string>"));
    assert!(c.contains("<key>KeepAlive</key>"));
    assert_eq!(c.matches("<dict>").count(), c.matches("</dict>").count());
    assert_eq!(c.matches("<array>").count(), c.matches("</array>").count());
}

#[test]
fn windows_scripts_start_and_stop_each_service() {
    let mut a = sample();
    a.dir = r"C:\Users\u\rustmad".into();
    a.repo = r"C:\src\rustmad".into();
    let files = render_local(&a, Os::Windows);
    let start = files
        .iter()
        .find(|f| f.path.to_string_lossy().ends_with("start-rustmad.ps1"))
        .unwrap();
    for exe in [
        "rustmad-core.exe",
        "kiwix-serve.exe",
        "sausagewiki.exe",
        "zeroclaw.exe",
    ] {
        assert!(start.content.contains(exe), "{exe}\n{}", start.content);
    }
    let stop = files
        .iter()
        .find(|f| f.path.to_string_lossy().ends_with("stop-rustmad.ps1"))
        .unwrap();
    assert!(stop.content.contains("Stop-Process"));
}

#[test]
fn zeroclaw_config_from_template() {
    let tpl = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../agent/zeroclaw.toml"
    ))
    .unwrap();
    let text = render_zeroclaw_config(
        &tpl,
        "http://localhost:11434",
        "qwen3:8b",
        "http://localhost:8090",
        "a1",
        "b2",
        "127.0.0.1",
    );
    let doc: toml::Value = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let servers = doc["mcp"]["servers"].as_array().unwrap();
    assert_eq!(
        servers[0]["url"].as_str(),
        Some("http://localhost:8090/mcp")
    );
    assert_eq!(
        servers[0]["headers"]["Authorization"].as_str(),
        Some("Bearer a1")
    );
    assert_eq!(
        servers[1]["headers"]["Authorization"].as_str(),
        Some("Bearer b2")
    );
    assert_eq!(doc["gateway"]["host"].as_str(), Some("127.0.0.1"));
    assert_eq!(doc["gateway"]["require_pairing"].as_bool(), Some(false));
}
