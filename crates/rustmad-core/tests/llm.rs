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
