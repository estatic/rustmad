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
