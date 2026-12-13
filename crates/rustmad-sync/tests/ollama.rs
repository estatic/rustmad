mod common;
use common::{pair_fixed, serve_with, KEY};
use rustmad_sync::{ollama, sign};
use std::path::Path;

fn sha(b: &[u8]) -> String {
    rustmad_sync::hex(&sign::body_hash(b))
}

/// An Ollama store: one manifest per model, blobs by digest.
fn model(store: &Path, name: &str, tag: &str, blob: &[u8], extra_layer: bool) -> String {
    let d = sha(blob);
    let blobs = store.join("blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::write(blobs.join(format!("sha256-{d}")), blob).unwrap();
    let (ns, n) = name.split_once('/').unwrap_or(("library", name));
    let m = store.join("manifests/registry.ollama.ai").join(ns).join(n);
    std::fs::create_dir_all(&m).unwrap();
    let mut layers = vec![serde_json::json!({
        "mediaType": "application/vnd.ollama.image.model", "digest": format!("sha256:{d}"), "size": blob.len()
    })];
    if extra_layer {
        std::fs::write(blobs.join(format!("sha256-{}", sha(b"tmpl"))), b"tmpl").unwrap();
        layers.push(serde_json::json!({
            "mediaType": "application/vnd.ollama.image.template", "digest": format!("sha256:{}", sha(b"tmpl")), "size": 4
        }));
    }
    std::fs::write(
        m.join(tag),
        serde_json::json!({"schemaVersion": 2, "layers": layers}).to_string(),
    )
    .unwrap();
    d
}

#[test]
fn ollama_manifest_maps_to_gguf_item() {
    let d = tempfile::tempdir().unwrap();
    let digest = model(d.path(), "qwen3", "8b", b"0123456789abcdef", false);
    model(
        d.path(),
        "nomic-embed-text",
        "latest",
        b"embed-bytes",
        false,
    );
    model(d.path(), "other", "latest", b"not listed", false);
    let items =
        ollama::items(d.path(), &["qwen3:8b".into()], &["nomic-embed-text".into()]).unwrap();
    let ids: Vec<_> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        ["chat/qwen3-8b.gguf", "embed/nomic-embed-text-latest.gguf"]
    );
    assert_eq!(items[0].sha256, digest);
    assert_eq!(items[0].size, 16);
    assert_eq!(items[0].kind, "models");
    let p = ollama::resolve(d.path(), &["qwen3:8b".into()], &[], "chat/qwen3-8b.gguf").unwrap();
    assert_eq!(std::fs::read(p).unwrap(), b"0123456789abcdef");
    assert!(ollama::resolve(
        d.path(),
        &["qwen3:8b".into()],
        &[],
        "chat/other-latest.gguf"
    )
    .is_none());
}

#[test]
fn non_model_layers_ignored() {
    let d = tempfile::tempdir().unwrap();
    model(d.path(), "qwen3", "8b", b"weights", true);
    let items = ollama::items(d.path(), &["qwen3:8b".into()], &[]).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].size, 7);
}

#[test]
fn missing_blob_skipped_with_warning() {
    let d = tempfile::tempdir().unwrap();
    let digest = model(d.path(), "qwen3", "8b", b"weights", false);
    std::fs::remove_file(d.path().join(format!("blobs/sha256-{digest}"))).unwrap();
    model(d.path(), "user/tiny", "q4", b"tiny", false);
    let items = ollama::items(
        d.path(),
        &["qwen3:8b".into(), "user/tiny:q4".into(), "absent".into()],
        &[],
    )
    .unwrap();
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["chat/user-tiny-q4.gguf"]
    );
}

#[test]
fn bad_model_names_refused() {
    let d = tempfile::tempdir().unwrap();
    model(d.path(), "qwen3", "8b", b"w", false);
    for bad in ["../qwen3:8b", "qwen3:../../x", "a/b/c:d", ""] {
        assert!(
            ollama::items(d.path(), &[bad.into()], &[])
                .unwrap()
                .is_empty(),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn models_from_ollama_served() {
    let kinds = r#"
[[kinds]]
kind = "models"
dir = "{dir}/models"
ollama_dir = "{dir}/ollama"
chat_models = ["qwen3:8b"]
"#;
    let n = serve_with("home", kinds).await;
    pair_fixed(&n);
    model(
        &n.dir.path().join("ollama"),
        "qwen3",
        "8b",
        b"gguf-bytes",
        false,
    );
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &KEY,
        0,
        rustmad_sync::peer::Role::Joiner,
        reqwest::Method::GET,
        "/sync/manifest?kind=models",
        b"",
    )
    .send()
    .await
    .unwrap();
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["items"][0]["id"], "chat/qwen3-8b.gguf");
    let r = sign::signed(
        &c,
        &n.base,
        &KEY,
        0,
        rustmad_sync::peer::Role::Joiner,
        reqwest::Method::GET,
        "/sync/item/models?id=chat%2Fqwen3-8b.gguf",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"gguf-bytes");
}
