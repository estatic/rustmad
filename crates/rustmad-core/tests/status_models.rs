//! Status of a local llama.cpp server: "waiting for a model" while a model folder is empty.
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::services::{model_state, ModelState, ServiceTarget};
use serde_json::Value;
use std::sync::Arc;

struct Dir(std::path::PathBuf);
impl Dir {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dirs(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("rustmad-models-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("chat")).unwrap();
    std::fs::create_dir_all(d.join("embed")).unwrap();
    Dir(d)
}

#[test]
fn empty_dir_is_waiting() {
    let t = dirs("empty_dir_is_waiting");
    assert_eq!(model_state(t.path()), ModelState::Waiting);
    // One folder with a model is not enough: chat and embeddings each need one.
    std::fs::write(t.path().join("chat/q.gguf"), b"x").unwrap();
    assert_eq!(model_state(t.path()), ModelState::Waiting);
    // A missing folder is waiting too, not an error.
    assert_eq!(model_state(&t.path().join("nope")), ModelState::Waiting);
}

#[test]
fn gguf_files_are_present() {
    let t = dirs("gguf_files_are_present");
    std::fs::write(t.path().join("chat/qwen.gguf"), b"x").unwrap();
    std::fs::write(t.path().join("embed/nomic.gguf"), b"x").unwrap();
    assert_eq!(
        model_state(t.path()),
        ModelState::Present(vec!["chat/qwen.gguf".into(), "embed/nomic.gguf".into()])
    );
}

#[test]
fn non_gguf_ignored() {
    let t = dirs("non_gguf_ignored");
    std::fs::write(t.path().join("chat/readme.txt"), b"x").unwrap();
    std::fs::write(t.path().join("embed/nomic.gguf.part"), b"x").unwrap();
    std::fs::create_dir_all(t.path().join("chat/dir.gguf")).unwrap();
    assert_eq!(model_state(t.path()), ModelState::Waiting);
}

#[tokio::test]
async fn status_page_says_waiting() {
    let t = dirs("status_page_says_waiting");
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let targets = vec![
        ServiceTarget::new("provider", "http://127.0.0.1:1", "/v1/models")
            .with_models_dir(t.path()),
    ];
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::En)
        .with_services(targets);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let body: Value = reqwest::get(format!("http://{addr}/services"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let s = &body["services"][0];
    assert_eq!(s["status"], "down");
    assert_eq!(
        s["detail"],
        "waiting for a model: put a .gguf file into models/chat and models/embed"
    );
}
