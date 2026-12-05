//! Named LLM providers with a live switch: translator, curator and web summaries read the
//! active provider per call.
use rustmad_core::config::ProviderCfg;
use rustmad_core::llm::Llm;
use rustmad_core::translate::Translator;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn p(url: &str, model: &str) -> ProviderCfg {
    ProviderCfg {
        base_url: url.into(),
        model: model.into(),
        ..Default::default()
    }
}

#[test]
fn switch_during_call_keeps_old_for_running_call() {
    let llm = Llm::new("ollama", p("http://a:1", "m1"));
    let running = llm.current();
    llm.set("llamacpp", p("http://b:2", "m2"));
    assert_eq!(
        running.base_url, "http://a:1",
        "a running call keeps its snapshot"
    );
    assert_eq!(llm.current().base_url, "http://b:2");
    assert_eq!(llm.active(), "llamacpp");
}

async fn server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": "# T\n\nText."}}]
        })))
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn translator_uses_switched_provider() {
    let (a, b) = (server().await, server().await);
    let llm = Llm::new("a", p(&a.uri(), "m1"));
    let dir = std::env::temp_dir().join(format!("rustmad-llm-switch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let t = Translator::from_llm(llm.clone(), dir);
    t.translate("zim:x/One", "Один", "Первый текст.", "en")
        .await
        .unwrap();
    let after_a = a.received_requests().await.unwrap().len();
    assert!(after_a > 0);
    llm.set("b", p(&b.uri(), "m2"));
    let (tr, _) = t
        .translate("zim:x/Two", "Два", "Второй текст.", "en")
        .await
        .unwrap();
    assert_eq!(
        a.received_requests().await.unwrap().len(),
        after_a,
        "old server not used"
    );
    assert!(!b.received_requests().await.unwrap().is_empty());
    assert_eq!(tr.model, "m2");
}

// --- llm.active in Operations: live switch of core and ZeroClaw ---

use rustmad_core::embed::Embedder;
use rustmad_core::http::AppState;
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::sync::Arc;
use wiremock::matchers::{body_json, header};

fn config(dir: &std::path::Path, zeroclaw_url: &str) -> std::path::PathBuf {
    let f = dir.join("rustmad.toml");
    std::fs::write(
        &f,
        format!(
            r#"qdrant_url = "http://127.0.0.1:1"
embed_model = "e"
zeroclaw_url = "{zeroclaw_url}"
zeroclaw_token = "zt"
zeroclaw_agents = ["assistant", "operator", "navigator", "reviewer"]
[provider]
base_url = "http://127.0.0.1:1"
model = "m"
[llm]
active = "llamacpp"
[llm.providers.ollama]
base_url = "http://ollama:11434"
model = "qwen4"
zeroclaw_provider = "ollama.home"
[llm.providers.llamacpp]
base_url = "http://llamacpp:8080"
model = "Qwen4"
zeroclaw_provider = "llamacpp.pc"
"#
        ),
    )
    .unwrap();
    f
}

fn state(name: &str, zeroclaw_url: &str) -> (AppState, Arc<Llm>, std::path::PathBuf) {
    let d = std::env::temp_dir().join(format!("rustmad-llm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = config(&d, zeroclaw_url);
    let cfg = p("http://127.0.0.1:1", "m");
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let llm = Llm::new("llamacpp", p("http://llamacpp:8080", "Qwen4"));
    let st = AppState::new(Arc::new(search))
        .with_config_path(f.clone())
        .with_llm(llm.clone());
    (st, llm, f)
}

#[tokio::test]
async fn llm_active_switches_live_without_restart() {
    let (st, llm, f) = state("live", "");
    let v = rustmad_core::ops::apply_setting(&st, "llm.active", "ollama")
        .await
        .unwrap();
    assert_eq!(v["restart_required"], json!(false));
    assert_eq!(llm.active(), "ollama");
    assert_eq!(llm.current().base_url, "http://ollama:11434");
    assert!(std::fs::read_to_string(f)
        .unwrap()
        .contains("active = \"ollama\""));
    assert!(
        v["zeroclaw"].as_str().unwrap().starts_with("not switched"),
        "{v}"
    );
}

#[tokio::test]
async fn llm_active_rejects_unknown_name() {
    let (st, llm, _) = state("unknown", "");
    let e = rustmad_core::ops::apply_setting(&st, "llm.active", "lmstudio")
        .await
        .unwrap_err();
    assert_eq!(e.status, 400);
    assert!(
        e.message.contains("llamacpp") && e.message.contains("ollama"),
        "{}",
        e.message
    );
    assert_eq!(llm.active(), "llamacpp");
}

#[tokio::test]
async fn llm_provider_urls_not_settable() {
    let (st, _, _) = state("urls", "");
    let e = rustmad_core::ops::apply_setting(&st, "llm.providers.ollama.base_url", "http://evil:1")
        .await
        .unwrap_err();
    assert_eq!(e.status, 400);
}

fn zc_config(provider: &str) -> serde_json::Value {
    json!({"agents": {
        "assistant": {"model_provider": provider},
        "operator": {"model_provider": provider},
        "navigator": {"model_provider": provider},
        "reviewer": {"model_provider": provider}}})
}

#[tokio::test]
async fn zeroclaw_patch_sends_one_replace_per_agent() {
    let zc = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(zc_config("llamacpp.pc")))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&zc)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(zc_config("ollama.home")))
        .with_priority(2)
        .mount(&zc)
        .await;
    let ops: Vec<_> = ["assistant", "navigator", "operator", "reviewer"]
        .iter()
        .map(|a| json!({"op": "replace", "path": format!("/agents/{a}/model_provider"), "value": "ollama.home"}))
        .collect();
    Mock::given(method("PATCH"))
        .and(path("/api/config"))
        .and(header("authorization", "Bearer zt"))
        .and(body_json(json!(ops)))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"saved": true})))
        .expect(1)
        .mount(&zc)
        .await;
    let (st, llm, _) = state("zcok", &zc.uri());
    let v = rustmad_core::ops::apply_setting(&st, "llm.active", "ollama")
        .await
        .unwrap();
    assert_eq!(v["zeroclaw"], "switched", "{v}");
    assert_eq!(llm.active(), "ollama");
}

#[tokio::test]
async fn zeroclaw_patch_failure_reported() {
    let zc = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(zc_config("llamacpp.pc")))
        .mount(&zc)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/api/config"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&zc)
        .await;
    let (st, llm, _) = state("zcfail", &zc.uri());
    let v = rustmad_core::ops::apply_setting(&st, "llm.active", "ollama")
        .await
        .unwrap();
    assert_eq!(v["zeroclaw"], "not switched: HTTP 403", "{v}");
    assert_eq!(llm.active(), "ollama", "core switched anyway");
}

#[tokio::test]
async fn services_show_zeroclaw_provider_mismatch() {
    let zc = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(zc_config("llamacpp.pc")))
        .mount(&zc)
        .await;
    let (st, llm, _) = state("svc", &zc.uri());
    let st = st.with_api_token(Some("api-secret".into()));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(l, rustmad_core::http::router(st))
            .await
            .unwrap()
    });
    let get = || async {
        let v: serde_json::Value = reqwest::Client::new()
            .get(format!("http://{a}/services"))
            .bearer_auth("api-secret")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        v["services"].as_array().unwrap().clone()
    };
    let find = |s: &[serde_json::Value], n: &str| s.iter().find(|x| x["name"] == n).cloned();
    let s = get().await;
    let z = find(&s, "zeroclaw-llm").expect("zeroclaw-llm line");
    assert_eq!(z["status"], "up", "{z}");
    llm.set("ollama", p("http://ollama:11434", "qwen4"));
    let s = get().await;
    let z = find(&s, "zeroclaw-llm").unwrap();
    assert_eq!(z["status"], "down");
    let d = z["detail"].as_str().unwrap();
    assert!(
        d.contains("llamacpp.pc") && d.contains("ollama.home"),
        "{d}"
    );
}

#[tokio::test]
async fn zeroclaw_hang_times_out() {
    let zc = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(zc_config("llamacpp.pc"))
                .set_delay(std::time::Duration::from_secs(30)),
        )
        .mount(&zc)
        .await;
    let (st, llm, _) = state("zchang", &zc.uri());
    let t = std::time::Instant::now();
    let v = rustmad_core::ops::apply_setting(&st, "llm.active", "ollama")
        .await
        .unwrap();
    assert!(
        t.elapsed() < std::time::Duration::from_secs(15),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(v["zeroclaw"], "not switched: timeout", "{v}");
    assert_eq!(llm.active(), "ollama");
}
