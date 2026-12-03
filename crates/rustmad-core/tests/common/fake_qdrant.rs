//! Qdrant в памяти: подмножество REST API, которое использует `QdrantClient`.
//! Состояние живёт между запросами, поэтому на нём проверяется слияние.
#![allow(dead_code)]

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Collection {
    dim: u64,
    /// Именованные векторы `dense` + `bm25` (B.6).
    hybrid: bool,
    /// Ключ — id в JSON-строке: порядок для scroll детерминирован.
    points: BTreeMap<String, (Value, Value)>,
}

#[derive(Default)]
struct Inner {
    collections: HashMap<String, Collection>,
    upserted: usize,
    payload_updates: usize,
    /// `query` with a vector ranks points by cosine (off: every point scores 1.0).
    rank: bool,
}

#[derive(Clone, Default)]
pub struct FakeQdrant {
    inner: Arc<Mutex<Inner>>,
    url: String,
}

impl FakeQdrant {
    pub async fn start() -> Self {
        let mut fake = FakeQdrant::default();
        let app = Router::new()
            .route("/collections", get(list_collections))
            .route(
                "/collections/{c}",
                get(get_collection)
                    .put(create_collection)
                    .delete(delete_collection),
            )
            .route("/collections/{c}/points", post(retrieve).put(upsert))
            .route("/collections/{c}/points/batch", post(batch))
            .route("/collections/{c}/points/delete", post(delete_points))
            .route("/collections/{c}/points/scroll", post(scroll))
            .route("/collections/{c}/points/query", post(query))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        fake.url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    pub fn uri(&self) -> String {
        self.url.clone()
    }

    /// From now on a vector `query` ranks points by cosine to their dense vector.
    pub fn rank_by_vector(&self) {
        self.inner.lock().unwrap().rank = true;
    }

    /// Все точки коллекции: (id, payload).
    pub fn points(&self, collection: &str) -> Vec<(Value, Value)> {
        let inner = self.inner.lock().unwrap();
        inner
            .collections
            .get(collection)
            .map(|c| {
                c.points
                    .iter()
                    .map(|(id, (_, p))| (serde_json::from_str(id).unwrap(), p.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Векторы точек коллекции: (id, vector) — как пришли в upsert.
    pub fn vectors(&self, collection: &str) -> Vec<(Value, Value)> {
        let inner = self.inner.lock().unwrap();
        inner
            .collections
            .get(collection)
            .map(|c| {
                c.points
                    .iter()
                    .map(|(id, (v, _))| (serde_json::from_str(id).unwrap(), v.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Создать коллекцию старой схемы (один безымянный вектор).
    pub fn create_dense(&self, collection: &str, dim: u64) {
        self.inner.lock().unwrap().collections.insert(
            collection.to_string(),
            Collection {
                dim,
                ..Default::default()
            },
        );
    }

    /// Сколько точек записано через upsert за всё время.
    pub fn upserted(&self) -> usize {
        self.inner.lock().unwrap().upserted
    }

    /// Сколько операций set_payload применено за всё время.
    pub fn payload_updates(&self) -> usize {
        self.inner.lock().unwrap().payload_updates
    }
}

fn ok(result: Value) -> Response {
    Json(json!({"result": result, "status": "ok", "time": 0.0})).into_response()
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"status": {"error": "Not found"}})),
    )
        .into_response()
}

fn key(id: &Value) -> String {
    id.to_string()
}

async fn get_collection(State(s): State<FakeQdrant>, Path(c): Path<String>) -> Response {
    let inner = s.inner.lock().unwrap();
    match inner.collections.get(&c) {
        Some(col) if col.hybrid => ok(
            json!({"points_count": col.points.len(), "config": {"params": {
                "vectors": {"dense": {"size": col.dim, "distance": "Cosine"}},
                "sparse_vectors": {"bm25": {"modifier": "idf"}}
            }}}),
        ),
        Some(col) => ok(json!({"points_count": col.points.len(),
            "config": {"params": {"vectors": {"size": col.dim, "distance": "Cosine"}}}})),
        None => not_found(),
    }
}

async fn list_collections(State(s): State<FakeQdrant>) -> Response {
    let inner = s.inner.lock().unwrap();
    let mut names: Vec<&String> = inner.collections.keys().collect();
    names.sort();
    let list: Vec<Value> = names.iter().map(|n| json!({"name": n})).collect();
    ok(json!({ "collections": list }))
}

async fn create_collection(
    State(s): State<FakeQdrant>,
    Path(c): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let (dim, hybrid) = match body["vectors"]["size"].as_u64() {
        Some(d) => (d, false),
        None => (body["vectors"]["dense"]["size"].as_u64().unwrap(), true),
    };
    s.inner.lock().unwrap().collections.insert(
        c,
        Collection {
            dim,
            hybrid,
            ..Default::default()
        },
    );
    ok(json!(true))
}

async fn delete_collection(State(s): State<FakeQdrant>, Path(c): Path<String>) -> Response {
    s.inner.lock().unwrap().collections.remove(&c);
    ok(json!(true))
}

async fn upsert(
    State(s): State<FakeQdrant>,
    Path(c): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let mut inner = s.inner.lock().unwrap();
    let Some(col) = inner.collections.get_mut(&c) else {
        return not_found();
    };
    let points = body["points"].as_array().unwrap().clone();
    for p in &points {
        let dense = if col.hybrid {
            let bm25 = &p["vector"]["bm25"];
            assert_eq!(
                bm25["indices"].as_array().unwrap().len(),
                bm25["values"].as_array().unwrap().len(),
                "sparse vector"
            );
            &p["vector"]["dense"]
        } else {
            &p["vector"]
        };
        assert_eq!(
            dense.as_array().unwrap().len() as u64,
            col.dim,
            "vector size"
        );
        col.points
            .insert(key(&p["id"]), (p["vector"].clone(), p["payload"].clone()));
    }
    inner.upserted += points.len();
    ok(json!({"status": "completed"}))
}

async fn retrieve(
    State(s): State<FakeQdrant>,
    Path(c): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let inner = s.inner.lock().unwrap();
    let Some(col) = inner.collections.get(&c) else {
        return not_found();
    };
    let found: Vec<Value> = body["ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|id| {
            col.points.get(&key(id)).map(|(v, p)| {
                let mut out = json!({"id": id, "payload": p});
                match &body["with_vector"] {
                    Value::Bool(true) => out["vector"] = v.clone(),
                    Value::Array(names) => {
                        let named: serde_json::Map<String, Value> = names
                            .iter()
                            .filter_map(|n| n.as_str())
                            .map(|n| (n.to_string(), v[n].clone()))
                            .collect();
                        out["vector"] = Value::Object(named);
                    }
                    _ => {}
                }
                out
            })
        })
        .collect();
    ok(json!(found))
}

async fn batch(
    State(s): State<FakeQdrant>,
    Path(c): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let mut inner = s.inner.lock().unwrap();
    let mut applied = 0;
    {
        let Some(col) = inner.collections.get_mut(&c) else {
            return not_found();
        };
        for op in body["operations"].as_array().unwrap() {
            let set = &op["set_payload"];
            assert!(!set.is_null(), "fake supports only set_payload: {op}");
            for id in set["points"].as_array().unwrap() {
                if let Some((_, payload)) = col.points.get_mut(&key(id)) {
                    for (k, v) in set["payload"].as_object().unwrap() {
                        payload[k] = v.clone();
                    }
                    applied += 1;
                }
            }
        }
    }
    inner.payload_updates += applied;
    ok(json!([]))
}

async fn delete_points(
    State(s): State<FakeQdrant>,
    Path(c): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let mut inner = s.inner.lock().unwrap();
    let Some(col) = inner.collections.get_mut(&c) else {
        return not_found();
    };
    for id in body["points"].as_array().unwrap() {
        col.points.remove(&key(id));
    }
    ok(json!({"status": "completed"}))
}

async fn scroll(
    State(s): State<FakeQdrant>,
    Path(c): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let inner = s.inner.lock().unwrap();
    let Some(col) = inner.collections.get(&c) else {
        return not_found();
    };
    let limit = body["limit"].as_u64().unwrap_or(10) as usize;
    let start = body.get("offset").map(key);
    let keys: Vec<String> = body["with_payload"]
        .as_array()
        .map(|a| a.iter().map(|k| k.as_str().unwrap().to_string()).collect())
        .unwrap_or_default();
    let mut matched = col
        .points
        .iter()
        .filter(|(id, _)| start.as_ref().is_none_or(|s| *id >= s))
        .filter(|(_, (_, p))| matches_filter(p, &body["filter"]));
    let page: Vec<Value> = matched
        .by_ref()
        .take(limit)
        .map(|(id, (v, p))| {
            let payload: Value = if body["with_payload"] == json!(true) {
                p.clone()
            } else {
                Value::Object(
                    keys.iter()
                        .filter_map(|k| p.get(k).map(|v| (k.clone(), v.clone())))
                        .collect(),
                )
            };
            let mut out =
                json!({"id": serde_json::from_str::<Value>(id).unwrap(), "payload": payload});
            match &body["with_vector"] {
                Value::Bool(true) => out["vector"] = v.clone(),
                Value::Array(names) => {
                    let named: serde_json::Map<String, Value> = names
                        .iter()
                        .filter_map(|n| n.as_str())
                        .map(|n| (n.to_string(), v[n].clone()))
                        .collect();
                    out["vector"] = Value::Object(named);
                }
                _ => {}
            }
            out
        })
        .collect();
    let next = matched
        .next()
        .map(|(id, _)| serde_json::from_str::<Value>(id).unwrap());
    ok(json!({"points": page, "next_page_offset": next}))
}

/// Поиск без векторной математики: все точки со счётом 1.0, первые `limit`.
async fn query(
    State(s): State<FakeQdrant>,
    Path(c): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let inner = s.inner.lock().unwrap();
    let Some(col) = inner.collections.get(&c) else {
        return not_found();
    };
    let limit = body["limit"].as_u64().unwrap_or(10) as usize;
    if inner.rank {
        if let Some(q) = body["query"].as_array() {
            let q: Vec<f64> = q.iter().filter_map(Value::as_f64).collect();
            let cos = |v: &Value| {
                let v: Vec<f64> = v
                    .get("dense")
                    .unwrap_or(v)
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_f64).collect())
                    .unwrap_or_default();
                let dot: f64 = q.iter().zip(&v).map(|(a, b)| a * b).sum();
                let n = |x: &[f64]| x.iter().map(|a| a * a).sum::<f64>().sqrt().max(1e-12);
                dot / (n(&q) * n(&v))
            };
            let mut scored: Vec<(f64, &String, &Value)> = col
                .points
                .iter()
                .map(|(id, (v, p))| (cos(v), id, p))
                .collect();
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));
            let points: Vec<Value> = scored
                .into_iter()
                .take(limit)
                .map(|(sc, id, p)| {
                    json!({"id": serde_json::from_str::<Value>(id).unwrap(), "score": sc, "payload": p})
                })
                .collect();
            return ok(json!({ "points": points }));
        }
    }
    let points: Vec<Value> = col
        .points
        .iter()
        .take(limit)
        .map(|(id, (_, p))| {
            json!({"id": serde_json::from_str::<Value>(id).unwrap(), "score": 1.0, "payload": p})
        })
        .collect();
    ok(json!({ "points": points }))
}

/// Только `must` с `match.value`; ключ вида `a[].b` обходит массив.
fn matches_filter(payload: &Value, filter: &Value) -> bool {
    filter["must"].as_array().into_iter().flatten().all(|cond| {
        let want = &cond["match"]["value"];
        values_at(payload, cond["key"].as_str().unwrap())
            .iter()
            .any(|v| v == want)
    })
}

fn values_at(v: &Value, path: &str) -> Vec<Value> {
    let mut current = vec![v.clone()];
    for part in path.split('.') {
        let (name, each) = match part.strip_suffix("[]") {
            Some(n) => (n, true),
            None => (part, false),
        };
        current = current
            .iter()
            .flat_map(|v| {
                let x = v[name].clone();
                if each {
                    x.as_array().cloned().unwrap_or_default()
                } else {
                    vec![x]
                }
            })
            .collect();
    }
    current
}
