use rustmad_core::i18n::{self, Lang};
use std::collections::BTreeSet;

fn keys(l: Lang) -> BTreeSet<String> {
    i18n::keys(l).into_iter().collect()
}

#[test]
fn catalogs_ru_en_have_same_keys() {
    let (ru, en) = (keys(Lang::Ru), keys(Lang::En));
    assert!(!ru.is_empty());
    assert_eq!(
        ru.difference(&en).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "missing in en"
    );
    assert_eq!(
        en.difference(&ru).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "missing in ru"
    );
}

#[test]
fn en_catalog_has_no_cyrillic() {
    for k in keys(Lang::En) {
        let v = i18n::lookup(Lang::En, &k).unwrap();
        assert!(
            !v.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
            "{k} = {v}"
        );
    }
}

#[test]
fn fallback_order_and_unknown_key() {
    assert_eq!(i18n::t(Lang::Ru, "menu.ops"), "Управление");
    assert_eq!(i18n::t(Lang::En, "menu.ops"), "Operations");
    // pl/de пусты: английский.
    assert_eq!(i18n::t(Lang::Pl, "menu.ops"), "Operations");
    assert_eq!(i18n::t(Lang::De, "no.such.key"), "no.such.key");
}

#[test]
fn placeholders() {
    assert_eq!(
        i18n::tf(Lang::En, "test.hello", &[("name", "Ann")]),
        "Hello, Ann!"
    );
}

#[test]
fn lang_parse_and_names() {
    assert_eq!("en".parse::<Lang>(), Ok(Lang::En));
    assert!("xx".parse::<Lang>().is_err());
    assert_eq!(Lang::De.code(), "de");
    assert_eq!(Lang::En.english_name(), "English");
}

#[test]
fn ui_lang_config_default_en_and_env() {
    let min = "qdrant_url = \"http://q\"\nembed_model = \"e\"\n[provider]\nbase_url = \"http://p\"\nmodel = \"m\"\n";
    let cfg = rustmad_core::config::Config::from_toml_str(min, |_| None).unwrap();
    assert_eq!(cfg.ui.lang, Lang::En);
    let cfg =
        rustmad_core::config::Config::from_toml_str(&format!("{min}[ui]\nlang = \"en\"\n"), |_| {
            None
        })
        .unwrap();
    assert_eq!(cfg.ui.lang, Lang::En);
    let env = |k: &str| (k == "RUSTMAD_UI_LANG").then(|| "de".to_string());
    assert_eq!(
        rustmad_core::config::Config::from_toml_str(min, env)
            .unwrap()
            .ui
            .lang,
        Lang::De
    );
    assert!(rustmad_core::config::Config::from_toml_str(
        &format!("{min}[ui]\nlang = \"xx\"\n"),
        |_| None
    )
    .is_err());
}

fn state_with_config(name: &str, toml: &str) -> (rustmad_core::http::AppState, std::path::PathBuf) {
    use rustmad_core::config::ProviderCfg;
    use rustmad_core::embed::Embedder;
    use rustmad_core::qdrant::QdrantClient;
    use rustmad_core::search::SearchService;
    let dir = std::env::temp_dir().join(format!("rustmad-i18n-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("rustmad.toml"), toml).unwrap();
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let state = rustmad_core::http::AppState::new(std::sync::Arc::new(search))
        .with_lang(Lang::Ru)
        .with_config_path(dir.join("rustmad.toml"));
    (state, dir)
}

#[test]
fn lang_setting_changes_live_language() {
    let (state, dir) = state_with_config(
        "live",
        "qdrant_url = \"http://q\"\n[ui]\ntheme = \"terminal\"\n",
    );
    assert_eq!(state.lang(), Lang::Ru);
    rustmad_core::ops::set_setting(&state, "ui.lang", "en").unwrap();
    assert_eq!(state.lang(), Lang::En);
    assert!(rustmad_core::ops::set_setting(&state, "ui.lang", "xx").is_err());
    assert!(rustmad_core::ops::setting_keys().contains(&"ui.lang"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn localize_replaces_known_markers_with_escaping() {
    use i18n::Esc;
    assert_eq!(
        i18n::localize(Lang::En, "<b>@@menu.ops@@</b> @@lang@@", Esc::Html),
        "<b>Operations</b> en"
    );
    // Unknown marker stays as is.
    assert_eq!(
        i18n::localize(Lang::En, "@@no.such@@", Esc::Html),
        "@@no.such@@"
    );
    assert_eq!(
        i18n::localize(Lang::En, "x@@test.quote@@y", Esc::Html),
        "xa &lt;b&gt; &quot;q&quot; &amp;y"
    );
    assert_eq!(
        i18n::localize(Lang::En, "'@@test.quote@@'", Esc::Js),
        r#"'a <b> \"q\" &'"#
    );
    assert_eq!(
        i18n::localize(Lang::En, "'@@test.apos@@'", Esc::Js),
        r"'don\'t'"
    );
}

async fn page_text(app: &str, path: &str) -> String {
    reqwest::get(format!("{app}{path}"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

#[tokio::test]
async fn pages_and_scripts_in_english_have_no_russian() {
    let (state, dir) =
        state_with_config("pages", "qdrant_url = \"http://q\"\n[ui]\nlang = \"en\"\n");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, rustmad_core::http::router(state))
            .await
            .unwrap()
    });
    for path in [
        "/",
        "/ui/ops",
        "/ui/files",
        "/ui/settings",
        "/ui/library",
        "/ui/status",
        "/ui/catalog",
        "/static/chat.js",
        "/static/ops.js",
        "/static/reader.js",
        "/static/web-import.js",
    ] {
        let body = page_text(&app, path).await;
        let ru: String = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//") && !l.contains("/*"))
            .filter(|l| l.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(ru.is_empty(), "{path}:\n{ru}");
        assert!(!body.contains("@@"), "{path}: marker left");
    }
    assert!(page_text(&app, "/").await.contains("<html lang=\"en\""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pages_in_russian_have_no_markers() {
    let (state, dir) = state_with_config("pages-ru", "qdrant_url = \"http://q\"\n");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, rustmad_core::http::router(state))
            .await
            .unwrap()
    });
    for path in ["/", "/ui/ops", "/static/ops.js"] {
        let body = page_text(&app, path).await;
        assert!(!body.contains("@@"), "{path}");
    }
    assert!(page_text(&app, "/ui/ops").await.contains("Управление"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn localize_json_escapes_quotes_only() {
    let s = i18n::localize(
        Lang::En,
        r#"{"m":"@@test.quote@@ @@test.apos@@"}"#,
        i18n::Esc::Json,
    );
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    assert_eq!(v["m"], "a <b> \"q\" & don't");
}

#[tokio::test]
async fn wiki_bar_script_builds_menu_in_app_language() {
    let (state, dir) = state_with_config(
        "wikibar",
        "qdrant_url = \"http://q\"\n[ui]\nlang = \"en\"\n",
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, rustmad_core::http::router(state))
            .await
            .unwrap()
    });
    let r = reqwest::get(format!("{app}/static/wiki-bar.js"))
        .await
        .unwrap();
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("application/javascript"));
    let js = r.text().await.unwrap();
    for want in [
        "Operations",
        "Files",
        "Library",
        "Wiki",
        "Settings",
        "Status",
        "/ui/ops",
        "/ui/catalog",
        "aria-current",
    ] {
        assert!(js.contains(want), "{want}: {js}");
    }
    assert!(!js.contains("@@"));
    // Синтаксис (если есть node).
    let f = dir.join("wiki-bar.js");
    std::fs::write(&f, &js).unwrap();
    if let Ok(out) = std::process::Command::new("node")
        .arg("--check")
        .arg(&f)
        .output()
    {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
