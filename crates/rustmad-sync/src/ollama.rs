//! Models from an Ollama store (a peer that runs Ollama, not llama.cpp). The model layer
//! of an Ollama manifest is a GGUF blob: it is served as `chat/<name>-<tag>.gguf` or
//! `embed/<name>-<tag>.gguf`, its digest is its sha256 (the receiver checks it).
//! Layout: `<dir>/manifests/registry.ollama.ai/<ns>/<name>/<tag>`, `<dir>/blobs/sha256-<hex>`.

use crate::manifest::{self, Item};
use serde::Deserialize;
use std::io;
use std::path::{Path, PathBuf};

const MODEL_LAYER: &str = "application/vnd.ollama.image.model";

#[derive(Deserialize)]
struct OllamaManifest {
    #[serde(default)]
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct Layer {
    #[serde(rename = "mediaType", default)]
    media_type: String,
    #[serde(default)]
    digest: String,
}

fn safe_part(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// `qwen3:8b` → (`library`, `qwen3`, `8b`); `user/tiny:q4` → (`user`, `tiny`, `q4`).
fn parse(model: &str) -> Option<(&str, &str, &str)> {
    let (name, tag) = model.split_once(':').unwrap_or((model, "latest"));
    let (ns, n) = match name.split_once('/') {
        Some((ns, n)) => (ns, n),
        None => ("library", name),
    };
    (safe_part(ns) && safe_part(n) && safe_part(tag)).then_some((ns, n, tag))
}

fn one(dir: &Path, role: &str, model: &str) -> Option<(Item, PathBuf)> {
    let (ns, name, tag) = parse(model)?;
    let rel: PathBuf = ["manifests", "registry.ollama.ai", ns, name, tag]
        .iter()
        .collect();
    let mpath = manifest::resolve(dir, &rel)?;
    let m: OllamaManifest = serde_json::from_slice(&std::fs::read(mpath).ok()?).ok()?;
    let layer = m.layers.iter().find(|l| l.media_type == MODEL_LAYER)?;
    let hex = layer.digest.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    let Some(blob) = manifest::resolve(dir, &Path::new("blobs").join(format!("sha256-{hex}")))
    else {
        eprintln!("rustmad-sync: ollama: no blob for {model}; skipped");
        return None;
    };
    let size = std::fs::metadata(&blob).ok()?.len();
    let short = if ns == "library" {
        name.to_string()
    } else {
        format!("{ns}-{name}")
    };
    let item = Item {
        kind: "models".into(),
        id: format!("{role}/{short}-{tag}.gguf"),
        size,
        sha256: hex,
    };
    manifest::valid_id("models", &item.id)?;
    Some((item, blob))
}

fn entries(dir: &Path, chat: &[String], embed: &[String]) -> Vec<(Item, PathBuf)> {
    let mut out: Vec<(Item, PathBuf)> = chat
        .iter()
        .filter_map(|m| one(dir, "chat", m))
        .chain(embed.iter().filter_map(|m| one(dir, "embed", m)))
        .collect();
    out.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    out.dedup_by(|a, b| a.0.id == b.0.id);
    out
}

/// The listed chat and embed models found in the store, sorted by id. A model that is
/// missing or has no blob is skipped.
pub fn items(dir: &Path, chat: &[String], embed: &[String]) -> io::Result<Vec<Item>> {
    Ok(entries(dir, chat, embed).into_iter().map(|e| e.0).collect())
}

/// The blob behind an item id, if it is one of the listed models.
pub fn resolve(dir: &Path, chat: &[String], embed: &[String], id: &str) -> Option<PathBuf> {
    entries(dir, chat, embed)
        .into_iter()
        .find(|e| e.0.id == id)
        .map(|e| e.1)
}
