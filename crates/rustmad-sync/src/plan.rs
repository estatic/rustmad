//! `rustmad-sync plan`: what the paired node offers, per kind, with sizes — the first-boot
//! installer shows it before the migration. A kind the peer does not answer is left out.

use crate::sign::Conn;
use serde_json::{json, Map, Value};

/// `chat/…` or `embed/…` (the folder part of a model id).
pub fn model_role(id: &str) -> &str {
    id.split_once('/').map(|(r, _)| r).unwrap_or("chat")
}

async fn peer_json(conn: &Conn, path: &str) -> Option<Value> {
    let r = conn
        .req(reqwest::Method::GET, path, b"")
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

/// `{"kinds":{kind:{"bytes","items":[…]}}}` for the asked kinds.
pub async fn plan(conn: &Conn, kinds: &[String]) -> Value {
    let mut out = Map::new();
    for k in kinds {
        let v = match k.as_str() {
            "books" | "uploads" | "maps" | "models" => {
                let Ok(items) = crate::receive::peer_items(conn, k).await else {
                    continue;
                };
                let bytes: u64 = items.iter().fold(0u64, |a, i| a.saturating_add(i.size));
                let list: Vec<Value> = items
                    .iter()
                    .map(|i| {
                        let mut e = json!({"id": i.id, "bytes": i.size});
                        if k == "models" {
                            e["role"] = model_role(&i.id).into();
                        } else {
                            e["title"] = i.id.rsplit('/').next().unwrap_or(&i.id).into();
                        }
                        e
                    })
                    .collect();
                json!({"bytes": bytes, "items": list})
            }
            "index" => {
                let Some(v) = peer_json(conn, "/sync/index/info").await else {
                    continue;
                };
                let cols: Vec<Value> = v["collections"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| json!({"id": c}))
                    .collect();
                json!({"bytes": 0, "embed_model": v["embed_model"], "items": cols})
            }
            "wiki" => {
                let Some(v) = peer_json(conn, "/sync/wiki/pages").await else {
                    continue;
                };
                let pages: Vec<Value> = v
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|p| json!({"id": p}))
                    .collect();
                json!({"bytes": 0, "items": pages})
            }
            _ => continue,
        };
        out.insert(k.clone(), v);
    }
    json!({ "kinds": out })
}

/// The plan as tab-separated lines for the installer (no JSON parser there):
/// `kind <name> <bytes> <items>` per kind, and `model <role> <bytes> <id>` per model.
pub fn summary(plan: &Value) -> String {
    let mut s = String::new();
    let Some(kinds) = plan["kinds"].as_object() else {
        return s;
    };
    for (k, v) in kinds {
        let items = v["items"].as_array().map(Vec::len).unwrap_or(0);
        s.push_str(&format!(
            "kind\t{k}\t{}\t{items}\n",
            v["bytes"].as_u64().unwrap_or(0)
        ));
        if k == "models" {
            for m in v["items"].as_array().into_iter().flatten() {
                let id = m["id"].as_str().unwrap_or("");
                // Ids are checked paths; a tab or a line end cannot be in one.
                s.push_str(&format!(
                    "model\t{}\t{}\t{id}\n",
                    m["role"].as_str().unwrap_or("chat"),
                    m["bytes"].as_u64().unwrap_or(0)
                ));
            }
        }
    }
    s
}
