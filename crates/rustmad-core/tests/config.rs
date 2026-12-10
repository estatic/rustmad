use rustmad_core::config::{Config, ConfigError};
use std::path::{Path, PathBuf};

fn example_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rustmad.example.toml")
}

fn no_env(_: &str) -> Option<String> {
    None
}

#[test]
fn loads_config_from_toml() {
    let cfg = Config::load_with_env(&example_path(), no_env).unwrap();

    assert_eq!(cfg.qdrant_url, "http://localhost:6333");
    assert_eq!(cfg.kiwix_url, "http://localhost:8080");
    assert_eq!(cfg.wiki_url, "http://localhost:8081");
    assert_eq!(cfg.embed_model, "nomic-embed-text");
    assert_eq!(cfg.provider.base_url, "http://localhost:11434");
    assert_eq!(cfg.provider.model, "qwen3:8b");
    assert_eq!(cfg.provider.api_key, None);
}

#[test]
fn env_overrides_toml_values() {
    let env = |key: &str| match key {
        "RUSTMAD_QDRANT_URL" => Some("http://127.0.0.1:6333".to_string()),
        "RUSTMAD_PROVIDER_API_KEY" => Some("secret".to_string()),
        _ => None,
    };

    let cfg = Config::load_with_env(&example_path(), env).unwrap();

    assert_eq!(cfg.qdrant_url, "http://127.0.0.1:6333");
    assert_eq!(cfg.provider.api_key.as_deref(), Some("secret"));
    assert_eq!(cfg.kiwix_url, "http://localhost:8080");
}

#[test]
fn missing_file_is_a_read_error_naming_the_path() {
    let err = Config::load_with_env(Path::new("/nonexistent/rustmad.toml"), no_env).unwrap_err();

    assert!(matches!(err, ConfigError::Read { .. }));
    assert!(err.to_string().contains("/nonexistent/rustmad.toml"));
}

#[test]
fn malformed_toml_is_a_parse_error() {
    let err = Config::from_toml_str("qdrant_url = ", no_env).unwrap_err();

    assert!(matches!(err, ConfigError::Parse(_)));
}

#[test]
fn missing_required_field_is_a_parse_error_naming_the_field() {
    let err = Config::from_toml_str("kiwix_url = \"http://k\"", no_env).unwrap_err();

    assert!(err.to_string().contains("qdrant_url"), "got: {err}");
}

#[test]
fn listen_defaults_and_can_be_overridden() {
    let cfg = Config::load_with_env(&example_path(), no_env).unwrap();
    assert_eq!(
        cfg.listen, "127.0.0.1:8090",
        "must not bind publicly by default"
    );

    let env = |k: &str| (k == "RUSTMAD_LISTEN").then(|| "127.0.0.1:9999".to_string());
    let cfg = Config::load_with_env(&example_path(), env).unwrap();
    assert_eq!(cfg.listen, "127.0.0.1:9999");
}

const CHAT_TOML: &str = r#"
qdrant_url = "http://q:6333"
embed_model = "nomic-embed-text"
[provider]
base_url = "http://ollama:11434"
model = "qwen4"
api_key = "embed-secret"
chat_base_url = "http://llamacpp:8080"
"#;

#[test]
fn chat_provider_defaults_to_the_main_provider() {
    let cfg = Config::load_with_env(&example_path(), no_env).unwrap();
    assert_eq!(cfg.provider.chat_base_url, None);
    assert_eq!(cfg.provider.chat(), cfg.provider);
}

#[test]
fn chat_provider_has_its_own_url_and_never_the_main_api_key() {
    let cfg = Config::from_toml_str(CHAT_TOML, no_env).unwrap();
    let chat = cfg.provider.chat();
    assert_eq!(chat.base_url, "http://llamacpp:8080");
    assert_eq!(chat.model, "qwen4");
    assert_eq!(
        chat.api_key, None,
        "the main key must not go to another host"
    );
    assert_eq!(
        cfg.provider.base_url, "http://ollama:11434",
        "embeddings stay"
    );

    let env = |k: &str| match k {
        "RUSTMAD_PROVIDER_CHAT_API_KEY" => Some("chat-secret".to_string()),
        "RUSTMAD_PROVIDER_CHAT_BASE_URL" => Some("http://other:8080".to_string()),
        _ => None,
    };
    let chat = Config::from_toml_str(CHAT_TOML, env)
        .unwrap()
        .provider
        .chat();
    assert_eq!(chat.base_url, "http://other:8080");
    assert_eq!(chat.api_key.as_deref(), Some("chat-secret"));
}

#[test]
fn services_show_the_chat_provider_separately() {
    let cfg = Config::from_toml_str(CHAT_TOML, no_env).unwrap();
    let t = rustmad_core::services::targets_from_config(&cfg);
    let names: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
    assert!(
        names.contains(&"provider") && names.contains(&"llm"),
        "{names:?}"
    );

    let plain = Config::load_with_env(&example_path(), no_env).unwrap();
    let t = rustmad_core::services::targets_from_config(&plain);
    assert!(!t.iter().any(|t| t.name == "llm"));
}

#[test]
fn optional_fields_have_safe_defaults() {
    let cfg = Config::from_toml_str(
        r#"
        qdrant_url = "http://q:6333"
        embed_model = "nomic-embed-text"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#,
        no_env,
    )
    .unwrap();

    assert_eq!(cfg.kiwix_url, "", "kiwix not configured");
    assert_eq!(cfg.wiki_url, "", "wiki not configured");
    assert_eq!(cfg.api_token, None);
    assert_eq!(cfg.library_dir, std::path::PathBuf::from("library"));
}

#[test]
fn api_token_and_library_dir_come_from_env() {
    let env = |k: &str| match k {
        "RUSTMAD_API_TOKEN" => Some("t0ken".to_string()),
        "RUSTMAD_LIBRARY_DIR" => Some("/srv/zim".to_string()),
        _ => None,
    };

    let cfg = Config::load_with_env(&example_path(), env).unwrap();

    assert_eq!(cfg.api_token.as_deref(), Some("t0ken"));
    assert_eq!(cfg.library_dir, std::path::PathBuf::from("/srv/zim"));
}

/// C.1: токен операций — отдельный ключ и переменная окружения.
#[test]
fn ops_token_comes_from_toml_or_env() {
    let cfg = Config::load_with_env(&example_path(), |_| None).unwrap();
    assert_eq!(cfg.ops_token, None);
    let cfg = Config::load_with_env(&example_path(), |k| {
        (k == "RUSTMAD_OPS_TOKEN").then(|| "op5".to_string())
    })
    .unwrap();
    assert_eq!(cfg.ops_token.as_deref(), Some("op5"));
}

#[test]
fn allowed_hosts_default_empty_and_come_from_toml_or_env() {
    let toml = r#"
        qdrant_url = "http://q:6333"
        embed_model = "e"
        allowed_hosts = ["rustmad.home"]
        [provider]
        base_url = "http://p:11434"
        model = "m"
    "#;
    let cfg = Config::from_toml_str(toml, no_env).unwrap();
    assert_eq!(cfg.allowed_hosts, vec!["rustmad.home".to_string()]);

    let env = |k: &str| (k == "RUSTMAD_ALLOWED_HOSTS").then(|| " a.home, b.home ,,".to_string());
    let cfg = Config::from_toml_str(toml, env).unwrap();
    assert_eq!(
        cfg.allowed_hosts,
        vec!["a.home".to_string(), "b.home".to_string()]
    );

    let cfg = Config::load_with_env(&example_path(), no_env).unwrap();
    assert!(cfg.allowed_hosts.is_empty());
}

#[test]
fn embed_dim_defaults_to_768_and_comes_from_toml_or_env() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "bge-m3"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    let cfg = Config::from_toml_str(base, no_env).unwrap();
    assert_eq!(cfg.embed_dim, 768);

    let cfg = Config::from_toml_str(&format!("embed_dim = 1024\n{base}"), no_env).unwrap();
    assert_eq!(cfg.embed_dim, 1024);

    let env = |k: &str| (k == "RUSTMAD_EMBED_DIM").then(|| "1024".to_string());
    let cfg = Config::from_toml_str(base, env).unwrap();
    assert_eq!(cfg.embed_dim, 1024);

    let bad = |k: &str| (k == "RUSTMAD_EMBED_DIM").then(|| "abc".to_string());
    assert!(
        Config::from_toml_str(base, bad).is_err(),
        "bad dim must fail"
    );
}

#[test]
fn zeroclaw_keys_default_empty_and_come_from_toml_or_env() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "m"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    let cfg = Config::from_toml_str(base, no_env).unwrap();
    assert_eq!(cfg.zeroclaw_url, "");
    assert_eq!(cfg.zeroclaw_token, None);
    assert_eq!(cfg.zeroclaw_agent, "assistant");

    let toml = format!(
        "zeroclaw_url = \"http://z:42617\"\nzeroclaw_token = \"t\"\nzeroclaw_agent = \"a2\"\n{base}"
    );
    let cfg = Config::from_toml_str(&toml, no_env).unwrap();
    assert_eq!(cfg.zeroclaw_url, "http://z:42617");
    assert_eq!(cfg.zeroclaw_token.as_deref(), Some("t"));
    assert_eq!(cfg.zeroclaw_agent, "a2");

    let env = |k: &str| match k {
        "RUSTMAD_ZEROCLAW_URL" => Some("http://e:1".to_string()),
        "RUSTMAD_ZEROCLAW_TOKEN" => Some("et".to_string()),
        "RUSTMAD_ZEROCLAW_AGENT" => Some("operator".to_string()),
        _ => None,
    };
    let cfg = Config::from_toml_str(base, env).unwrap();
    assert_eq!(cfg.zeroclaw_url, "http://e:1");
    assert_eq!(cfg.zeroclaw_token.as_deref(), Some("et"));
    assert_eq!(cfg.zeroclaw_agent, "operator");
}

#[test]
fn zeroclaw_ops_agent_defaults_to_operator() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "m"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    let cfg = Config::from_toml_str(base, no_env).unwrap();
    assert_eq!(cfg.zeroclaw_ops_agent, "operator");
    let toml = format!("zeroclaw_ops_agent = \"ops2\"\n{base}");
    let cfg = Config::from_toml_str(&toml, no_env).unwrap();
    assert_eq!(cfg.zeroclaw_ops_agent, "ops2");
}

#[test]
fn zeroclaw_nav_agent_defaults_to_navigator() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "m"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    let cfg = Config::from_toml_str(base, no_env).unwrap();
    assert_eq!(cfg.zeroclaw_nav_agent, "navigator");
    let toml = format!("zeroclaw_nav_agent = \"nav2\"\n{base}");
    let cfg = Config::from_toml_str(&toml, no_env).unwrap();
    assert_eq!(cfg.zeroclaw_nav_agent, "nav2");
    let env = |k: &str| (k == "RUSTMAD_ZEROCLAW_NAV_AGENT").then(|| "nav3".to_string());
    let cfg = Config::from_toml_str(base, env).unwrap();
    assert_eq!(cfg.zeroclaw_nav_agent, "nav3");
}

#[test]
fn curate_manifest_defaults_to_var_db() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "m"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    let cfg = Config::from_toml_str(base, no_env).unwrap();
    assert_eq!(
        cfg.curate_manifest,
        std::path::PathBuf::from("/var/db/rustmad/curated.json")
    );
    assert_eq!(
        cfg.translations_dir,
        std::path::PathBuf::from("/var/db/rustmad/translations")
    );
    let toml = format!("curate_manifest = \"/tmp/c.json\"\n{base}");
    let cfg = Config::from_toml_str(&toml, no_env).unwrap();
    assert_eq!(cfg.curate_manifest, std::path::PathBuf::from("/tmp/c.json"));
}

#[test]
fn auto_index_defaults_off() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "m"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    let cfg = Config::from_toml_str(base, no_env).unwrap();
    assert!(!cfg.ingest.auto_index);
    let on = format!("{base}\n[ingest]\nauto_index = true\n");
    assert!(
        Config::from_toml_str(&on, no_env)
            .unwrap()
            .ingest
            .auto_index
    );
}

/// Требование пользователя: в UI без токенов — `ui.open_ops` включён по умолчанию.
#[test]
fn open_ops_defaults_on() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "m"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    assert!(Config::from_toml_str(base, no_env).unwrap().ui.open_ops);
    let off = format!("{base}\n[ui]\nopen_ops = false\n");
    assert!(!Config::from_toml_str(&off, no_env).unwrap().ui.open_ops);
}

/// PLAN-v4 задача 5: файл, который пишет установщик (installer/lib/config.sh),
/// ядро загружает. Секция [deploy] ядру не мешает.
#[test]
fn installer_written_config_loads() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("rustmad-cfg-installer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rustmad.toml");
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(r#". "$R/installer/lib/common.sh"; . "$R/installer/lib/config.sh"; config_write "$F""#)
        .env("R", &repo)
        .env("F", &file)
        .env("QDRANT_URL", "http://10.0.0.1:6333")
        .env("KIWIX_URL", "http://10.0.0.2:8080")
        .env("PROVIDER_URL", "http://10.0.0.9:11434")
        .env("PROVIDER_MODEL", "qwen3:8b")
        .env("BACKEND", "sylve")
        .status()
        .unwrap();
    assert!(status.success());
    let cfg = rustmad_core::config::Config::load(&file).unwrap();
    assert_eq!(cfg.qdrant_url, "http://10.0.0.1:6333");
    assert_eq!(cfg.kiwix_url, "http://10.0.0.2:8080");
    assert_eq!(cfg.listen, "127.0.0.1:8090");
    assert_eq!(cfg.allowed_hosts, vec!["rustmad.home".to_string()]);
    assert_eq!(cfg.provider.model, "qwen3:8b");
    assert_eq!(cfg.api_token.as_deref().map(str::len), Some(64));
    assert!(cfg.ops_token.is_some() && cfg.agent_ops_token.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

fn with_example(extra: &str) -> Config {
    let base = std::fs::read_to_string(example_path()).unwrap();
    Config::from_toml_str(&format!("{base}\n{extra}"), no_env).unwrap()
}

#[test]
fn web_section_defaults() {
    let cfg = with_example("");
    assert_eq!(cfg.web.searxng_url, "");
    assert_eq!(cfg.web.search_timeout_ms, 4000);
    assert_eq!(cfg.web.results, 8);
    assert_eq!(cfg.web.fetch_max_bytes, 5 * 1024 * 1024);
    assert_eq!(cfg.web.fetch_timeout_ms, 15000);
    assert_eq!(cfg.web.set_ttl_secs, 1800);
    assert!((cfg.web.merge_threshold - 0.95).abs() < 1e-6);
    assert_eq!(cfg.web.language, "");
    assert!(!rustmad_core::web::enabled(&cfg.web));
}

#[test]
fn web_section_parsed() {
    let cfg = with_example("[web]\nsearxng_url = \"http://searx.home:8888\"\nresults = 5\n");
    assert_eq!(cfg.web.results, 5);
    assert_eq!(cfg.web.search_timeout_ms, 4000);
    assert!(rustmad_core::web::enabled(&cfg.web));
}

const MIN: &str = "qdrant_url = \"http://q\"\nkiwix_url = \"http://k\"\nwiki_url = \"http://w\"\nembed_model = \"e\"\n[provider]\nbase_url = \"http://p\"\nmodel = \"m\"\n";

#[test]
fn index_defaults_to_qdrant() {
    use rustmad_core::config::Backend;
    let cfg = Config::from_toml_str(MIN, no_env).unwrap();
    assert_eq!(cfg.index.backend, Backend::Qdrant);
    assert_eq!(cfg.index.dir, PathBuf::from("/var/db/rustmad/index"));
    assert_eq!(cfg.index.nprobe, None);
}

#[test]
fn index_disk_from_toml() {
    use rustmad_core::config::Backend;
    let toml = format!("{MIN}[index]\nbackend = \"disk\"\ndir = \"/tmp/x\"\n");
    let cfg = Config::from_toml_str(&toml, no_env).unwrap();
    assert_eq!(cfg.index.backend, Backend::Disk);
    assert_eq!(cfg.index.dir, PathBuf::from("/tmp/x"));
    assert_eq!(cfg.index.nprobe, None);
}

#[test]
fn index_backend_bad_value_is_error() {
    let toml = format!("{MIN}[index]\nbackend = \"lance\"\n");
    assert!(Config::from_toml_str(&toml, no_env).is_err());
}

#[test]
fn index_env_overrides() {
    use rustmad_core::config::Backend;
    let env = |k: &str| match k {
        "RUSTMAD_INDEX_BACKEND" => Some("disk".to_string()),
        "RUSTMAD_INDEX_DIR" => Some("/tmp/y".to_string()),
        _ => None,
    };
    let cfg = Config::from_toml_str(MIN, env).unwrap();
    assert_eq!(cfg.index.backend, Backend::Disk);
    assert_eq!(cfg.index.dir, PathBuf::from("/tmp/y"));
    let bad = |k: &str| (k == "RUSTMAD_INDEX_BACKEND").then(|| "lance".to_string());
    assert!(Config::from_toml_str(MIN, bad).is_err());
}

#[test]
fn index_nprobe_defaults_to_auto() {
    let base = r#"
        qdrant_url = "http://q:6333"
        embed_model = "m"
        [provider]
        base_url = "http://p:11434"
        model = "m"
        "#;
    assert_eq!(
        Config::from_toml_str(base, no_env).unwrap().index.nprobe,
        None
    );
    let set = format!("{base}\n[index]\nnprobe = 64\n");
    assert_eq!(
        Config::from_toml_str(&set, no_env).unwrap().index.nprobe,
        Some(64)
    );
}

#[test]
fn set_backend_appends_index_section() {
    use rustmad_core::config::{set_index_backend, Backend};
    let d = std::env::temp_dir().join(format!("rustmad-setb-a-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("rustmad.toml");
    let orig = format!("# my comment\n{MIN}");
    std::fs::write(&p, &orig).unwrap();
    set_index_backend(&p, Backend::Disk).unwrap();
    let got = std::fs::read_to_string(&p).unwrap();
    assert_eq!(got, format!("{orig}\n[index]\nbackend = \"disk\"\n"));
    assert_eq!(Config::load(&p).unwrap().index.backend, Backend::Disk);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn set_backend_replaces_only_backend_line() {
    use rustmad_core::config::{set_index_backend, Backend};
    let d = std::env::temp_dir().join(format!("rustmad-setb-r-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("rustmad.toml");
    let head = MIN.replace(
        "[provider]",
        "# keep\n[index]\nbackend = \"qdrant\"   # old\ndir = \"/x\"\nnprobe = 64\n\n[provider]",
    );
    std::fs::write(&p, &head).unwrap();
    set_index_backend(&p, Backend::Disk).unwrap();
    let got = std::fs::read_to_string(&p).unwrap();
    assert_eq!(
        got,
        head.replace("backend = \"qdrant\"   # old", "backend = \"disk\"")
    );
    // [index] without backend: the key is added inside the section.
    let no_key = MIN.replace("[provider]", "[index]\ndir = \"/x\"\n[provider]");
    std::fs::write(&p, &no_key).unwrap();
    set_index_backend(&p, Backend::Qdrant).unwrap();
    let got = std::fs::read_to_string(&p).unwrap();
    assert_eq!(
        got,
        MIN.replace(
            "[provider]",
            "[index]\ndir = \"/x\"\nbackend = \"qdrant\"\n[provider]"
        )
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
#[test]
fn set_backend_keeps_mode() {
    use rustmad_core::config::{set_index_backend, Backend};
    use std::os::unix::fs::PermissionsExt;
    let d = std::env::temp_dir().join(format!("rustmad-setb-m-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("rustmad.toml");
    std::fs::write(&p, MIN).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o660)).unwrap();
    set_index_backend(&p, Backend::Disk).unwrap();
    let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o660);
    let _ = std::fs::remove_dir_all(&d);
}

const LLM_TOML: &str = r#"
qdrant_url = "http://q:6333"
embed_model = "nomic-embed-text"
[provider]
base_url = "http://ollama:11434"
model = "qwen3:8b"
api_key = "embed-secret"
[llm]
active = "llamacpp"
[llm.providers.ollama]
base_url = "http://ollama:11434"
model = "qwen4:35b"
zeroclaw_provider = "ollama.home"
[llm.providers.llamacpp]
base_url = "http://llamacpp:8080"
model = "Qwen4-35B"
api_key = "llama-secret"
zeroclaw_provider = "llamacpp.pc"
"#;

#[test]
fn llm_table_selects_active_provider_for_chat() {
    let cfg = Config::from_toml_str(LLM_TOML, no_env).unwrap();
    let chat = cfg.chat_provider();
    assert_eq!(chat.base_url, "http://llamacpp:8080");
    assert_eq!(chat.model, "Qwen4-35B");
    assert_eq!(chat.api_key.as_deref(), Some("llama-secret"));
    assert_eq!(
        cfg.provider.base_url, "http://ollama:11434",
        "embeddings stay"
    );
    let llm = cfg.llm.as_ref().unwrap();
    assert_eq!(llm.active, "llamacpp");
    assert_eq!(
        llm.providers["ollama"].zeroclaw_provider.as_deref(),
        Some("ollama.home")
    );
    // An entry without its own key never gets the embeddings key.
    let o = LLM_TOML.replace("active = \"llamacpp\"", "active = \"ollama\"");
    let chat = Config::from_toml_str(&o, no_env).unwrap().chat_provider();
    assert_eq!(chat.api_key, None);
}

#[test]
fn llm_active_must_exist() {
    let bad = LLM_TOML.replace("active = \"llamacpp\"", "active = \"lmstudio\"");
    let err = Config::from_toml_str(&bad, no_env).unwrap_err();
    assert!(err.to_string().contains("lmstudio"), "{err}");
}

#[test]
fn without_llm_table_chat_provider_is_provider_chat() {
    let cfg = Config::from_toml_str(CHAT_TOML, no_env).unwrap();
    assert_eq!(cfg.chat_provider(), cfg.provider.chat());
}

#[test]
fn zim_section_defaults_and_overrides() {
    let cfg = Config::load_with_env(&example_path(), no_env).unwrap();
    assert_eq!(
        cfg.zim.kiwix_catalog_url,
        "https://opds.library.kiwix.org/catalog/v2/entries?count=-1"
    );
    assert_eq!(
        cfg.zim_state_dir(),
        cfg.files_manifest.parent().unwrap().to_path_buf()
    );
    let text = std::fs::read_to_string(example_path()).unwrap()
        + "\n[zim]\nkiwix_catalog_url = \"http://mirror.lan/catalog\"\nstate_dir = \"/tmp/zs\"\n";
    let cfg = Config::from_toml_str(&text, no_env).unwrap();
    assert_eq!(cfg.zim.kiwix_catalog_url, "http://mirror.lan/catalog");
    assert_eq!(cfg.zim_state_dir(), PathBuf::from("/tmp/zs"));
}
