//! Импорт с мержем: только новые фрагменты, `also_from` у повторов, `force_index`.

use rustmad_core::config::{ProviderCfg, WebCfg};
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::files::FileStore;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::web::fetch::Net;
use rustmad_core::web::searx::WebResult;
use rustmad_core::web::sets::CachedPage;
use rustmad_core::web::Web;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const DUP: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

/// Вектор по метке в тексте фрагмента.
fn vector_of(text: &str) -> Vec<f32> {
    // `UNIQ<i>` — свой единичный вектор: фрагменты не похожи друг на друга.
    if let Some(i) = text
        .split_whitespace()
        .find_map(|w| w.strip_prefix("UNIQ").and_then(|n| n.parse::<usize>().ok()))
    {
        // Сдвиг на 4: первые координаты заняты векторами DUP/SAME/NEW и точки 7.
        let mut v = vec![0.0; 132];
        v[i + 4] = 1.0;
        return v;
    }
    if text.contains("SHINGLE") {
        // Вектор далёк от всех точек библиотеки: повтор узнаётся только по тексту.
        return vec![0.0, 0.6, 0.8, 0.0];
    }
    if text.contains("DUP") {
        DUP.to_vec()
    } else if text.contains("SAME") {
        vec![0.0, 1.0, 0.0, 0.0]
    } else if text.contains("NEW") {
        vec![0.0, 0.0, 1.0, 0.0]
    } else {
        vec![0.0, 0.0, 0.0, 1.0]
    }
}

struct Embeddings;
impl Respond for Embeddings {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let data: Vec<Value> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, t)| json!({"index": i, "embedding": vector_of(t.as_str().unwrap())}))
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
    }
}

/// Библиотека. Поиск (`points/query`) — только кандидаты с приблизительным счётом
/// 0.5 (квантованные векторы): решать по нему нельзя. Точный косинус ядро считает
/// по полным векторам кандидатов (`POST points`): точка 42 — вектор `DUP`.
struct Library {
    queries: Arc<Mutex<Vec<Value>>>,
}
impl Respond for Library {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        self.queries.lock().unwrap().push(body.clone());
        let q: Vec<f32> = serde_json::from_value(body["query"].clone()).unwrap();
        let ids = if q == DUP { vec![42, 7] } else { vec![7, 9] };
        let points: Vec<Value> = ids
            .into_iter()
            .map(|id| json!({"id": id, "score": 0.5, "payload": {}}))
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({"result": {"points": points}}))
    }
}

/// `POST points` — полные векторы и payload кандидатов.
struct Vectors {
    also_from: Value,
}
impl Respond for Vectors {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["with_vector"], json!(["dense"]), "{body}");
        let result: Vec<Value> = body["ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| match id.as_u64().unwrap() {
                42 => json!({"id": 42, "payload": {"text": "dup", "also_from": self.also_from},
                             "vector": {"dense": DUP}}),
                // Точка 9: тот же текст, что абзац SHINGLE, но с другой границей
                // фрагмента (перед ним — конец другого абзаца).
                9 => json!({"id": 9, "payload": {"text": format!("tail of other text. {}", para("SHINGLE"))},
                            "vector": {"dense": [0.0, 0.0, 0.0, 1.0]}}),
                _ => json!({"id": 7, "payload": {"text": "far"},
                            "vector": {"dense": [0.0, 0.0, 0.0, 1.0]}}),
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "result": result }))
    }
}

struct Env {
    url: String,
    web: Arc<Web>,
    files: Arc<FileStore>,
    qdrant: MockServer,
    queries: Arc<Mutex<Vec<Value>>>,
    _embed: MockServer,
}

async fn env(also_from: Value) -> Env {
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(Embeddings)
        .mount(&embed)
        .await;
    let qdrant = MockServer::start().await;
    let queries = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("GET"))
        .and(path("/collections/library"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"result": {"config": {"params": {
                "vectors": {"dense": {"size": 4, "distance": "Cosine"}},
                "sparse_vectors": {"bm25": {}}
            }}}}),
        ))
        .mount(&qdrant)
        .await;
    Mock::given(method("POST"))
        .and(path("/collections/library/points/query"))
        .respond_with(Library {
            queries: queries.clone(),
        })
        .mount(&qdrant)
        .await;
    Mock::given(method("POST"))
        .and(path("/collections/library/points"))
        .respond_with(Vectors { also_from })
        .mount(&qdrant)
        .await;
    Mock::given(method("POST"))
        .and(path("/collections/library/points/batch"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": [], "status": "ok"})),
        )
        .mount(&qdrant)
        .await;
    let provider = ProviderCfg {
        base_url: embed.uri(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&provider, "nomic-embed-text").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let search = SearchService::new(QdrantClient::new(&qdrant.uri()), embedder);
    let web = Arc::new(Web::new(
        WebCfg {
            searxng_url: "http://searx.invalid".into(),
            ..WebCfg::default()
        },
        &provider,
        Net::AnyForTests,
    ));
    let dir = std::env::temp_dir().join(format!("rustmad-merge-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let files = Arc::new(FileStore::new(dir.clone(), dir.join("files.json")));
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_ops_token(Some("ops".into()))
        .with_open_ops(false)
        .with_files(files.clone())
        .with_web(web.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    Env {
        url: format!("http://{addr}"),
        web,
        files,
        qdrant,
        queries,
        _embed: embed,
    }
}

/// Абзац длиной ~800 символов: чанкер режет страницу по абзацам.
fn para(mark: &str) -> String {
    format!("{mark} {}", "word ".repeat(160).trim_end())
}

/// Набор из страниц с готовым текстом в кэше (без загрузки из сети).
fn set_with(e: &Env, pages: &[(&str, String)]) -> String {
    let results: Vec<WebResult> = pages
        .iter()
        .map(|(u, _)| WebResult {
            title: u.to_string(),
            url: format!("https://e.example/{u}"),
            host: "e.example".into(),
            snippet: String::new(),
        })
        .collect();
    let set = e.web.sets.insert("q".into(), results);
    for (n, (u, text)) in pages.iter().enumerate() {
        e.web.sets.cache_page(
            &set,
            n,
            CachedPage {
                kind: rustmad_core::web::fetch::PageKind::Html,
                title: format!("Page {u}"),
                text: text.clone(),
                summary: None,
                text_dropped: false,
            },
        );
    }
    set
}

async fn import(e: &Env, set: &str, items: Value) -> Value {
    let r = reqwest::Client::new()
        .post(format!("{}/ops/web/import", e.url))
        .bearer_auth("ops")
        .json(&json!({"set": set, "items": items, "merge": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 202);
    let id = r.json::<Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    for _ in 0..200 {
        let s = e.web.imports.get(&id).unwrap();
        if s.state == "done" {
            return serde_json::to_value(s).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("merge import not done");
}

fn web_files(e: &Env) -> Vec<(String, String, bool)> {
    let mut v: Vec<_> = e
        .files
        .list()
        .unwrap()
        .into_iter()
        .filter(|f| f.name.starts_with("web-"))
        .map(|f| {
            let text = std::fs::read_to_string(e.files.dir().join(&f.name)).unwrap();
            (f.name, text, f.force_index)
        })
        .collect();
    v.sort();
    v
}

async fn payload_updates(e: &Env) -> Vec<Value> {
    e.qdrant
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().ends_with("/points/batch"))
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap())
        .collect()
}

#[tokio::test]
async fn merge_skips_library_duplicates_and_tags_also_from() {
    let e = env(json!(["https://old.example/x"])).await;
    let set = set_with(&e, &[("a", format!("{}\n\n{}", para("DUP"), para("NEW")))]);
    let s = import(&e, &set, json!([0])).await;
    assert_eq!(s["fragments_skipped"], 1, "{s}");
    assert_eq!(s["fragments_saved"], 1, "{s}");
    assert_eq!(s["pages_saved"], 1, "{s}");
    let files = web_files(&e);
    assert_eq!(files.len(), 1);
    assert!(files[0].1.contains("NEW word"), "{}", files[0].1);
    assert!(!files[0].1.contains("DUP"), "{}", files[0].1);
    let ups = payload_updates(&e).await;
    assert_eq!(ups.len(), 1, "{ups:?}");
    let op = &ups[0]["operations"][0]["set_payload"];
    assert_eq!(op["points"], json!([42]));
    assert_eq!(
        op["payload"]["also_from"],
        json!(["https://old.example/x", "https://e.example/a"])
    );
}

#[tokio::test]
async fn merge_dedups_between_selected_pages() {
    let e = env(json!([])).await;
    let set = set_with(
        &e,
        &[
            ("a", para("SAME")),
            ("b", format!("{}\n\n{}", para("SAME"), para("NEW"))),
        ],
    );
    let s = import(&e, &set, json!([0, 1])).await;
    assert_eq!(s["pages_saved"], 2, "{s}");
    assert_eq!(s["fragments_saved"], 2, "{s}");
    assert_eq!(s["fragments_skipped"], 1, "{s}");
    let files = web_files(&e);
    let b = files.iter().find(|f| f.0.contains("page-b")).unwrap();
    assert!(!b.1.contains("SAME"), "{}", b.1);
    assert!(b.1.contains("NEW word"), "{}", b.1);
    // Повтор внутри импорта не трогает библиотеку.
    assert!(payload_updates(&e).await.is_empty());
}

#[tokio::test]
async fn merge_all_duplicates_creates_no_file() {
    let e = env(json!([])).await;
    let set = set_with(
        &e,
        &[("a", format!("{}\n\n{}", para("DUP one"), para("DUP two")))],
    );
    let s = import(&e, &set, json!([0])).await;
    assert_eq!(s["pages_saved"], 0, "{s}");
    assert_eq!(s["fragments_saved"], 0, "{s}");
    assert_eq!(s["fragments_skipped"], 2, "{s}");
    assert!(web_files(&e).is_empty());
}

#[tokio::test]
async fn merge_also_from_is_capped_and_unique() {
    let full: Vec<String> = (0..20).map(|i| format!("https://o{i}.example/")).collect();
    let e = env(json!(full)).await;
    let set = set_with(&e, &[("a", para("DUP"))]);
    import(&e, &set, json!([0])).await;
    assert!(
        payload_updates(&e).await.is_empty(),
        "20 адресов — список не растёт"
    );

    let e = env(json!(["https://e.example/a"])).await;
    let set = set_with(&e, &[("a", para("DUP"))]);
    import(&e, &set, json!([0])).await;
    assert!(payload_updates(&e).await.is_empty(), "адрес уже есть");
}

#[tokio::test]
async fn merge_sets_force_index() {
    let e = env(json!([])).await;
    let set = set_with(&e, &[("a", para("NEW"))]);
    import(&e, &set, json!([0])).await;
    let files = web_files(&e);
    assert_eq!(files.len(), 1);
    assert!(files[0].2, "force_index");
}

#[tokio::test]
async fn nearest_uses_dense_on_hybrid() {
    let e = env(json!([])).await;
    let set = set_with(&e, &[("a", para("NEW"))]);
    import(&e, &set, json!([0])).await;
    let q = e.queries.lock().unwrap().clone();
    assert!(!q.is_empty());
    assert_eq!(q[0]["using"], "dense", "{}", q[0]);
    assert_eq!(q[0]["limit"], 3);
    // Без пересчёта по полным векторам: поиск только в RAM (квантование).
    assert_eq!(q[0]["params"]["quantization"]["rescore"], false, "{}", q[0]);
    assert!(q[0].get("prefetch").is_none(), "{}", q[0]);
}

#[tokio::test]
async fn merge_embeds_in_batches_of_32() {
    let e = env(json!([])).await;
    let text = (0..70)
        .map(|i| para(&format!("UNIQ{i}")))
        .collect::<Vec<_>>()
        .join("\n\n");
    let set = set_with(&e, &[("a", text)]);
    let s = import(&e, &set, json!([0])).await;
    assert_eq!(s["fragments_saved"], 70, "{s}");
    let sizes: Vec<usize> = e
        ._embed
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            serde_json::from_slice::<Value>(&r.body).unwrap()["input"]
                .as_array()
                .unwrap()
                .len()
        })
        .collect();
    assert_eq!(sizes, vec![32, 32, 6], "{sizes:?}");
}

/// Страница изменилась после прошлого импорта с мержем: новые фрагменты
/// сохраняются в файл с суффиксом, а не теряются из-за имени.
#[tokio::test]
async fn merge_reimport_of_changed_page_keeps_new_text() {
    let e = env(json!([])).await;
    let set = set_with(&e, &[("a", para("UNIQ1"))]);
    let s = import(&e, &set, json!([0])).await;
    assert_eq!(s["pages_saved"], 1, "{s}");
    let set = set_with(
        &e,
        &[("a", format!("{}\n\n{}", para("UNIQ1"), para("UNIQ2")))],
    );
    let s = import(&e, &set, json!([0])).await;
    assert_eq!(s["errors"], json!([]), "{s}");
    assert_eq!(s["pages_saved"], 1, "{s}");
    let files = web_files(&e);
    assert_eq!(files.len(), 2, "{files:?}");
    let second = files
        .iter()
        .find(|f| f.0.ends_with("-2.md"))
        .expect("suffixed file");
    assert!(second.1.contains("UNIQ2"), "{}", second.1);
}

/// Тот же текст с другими границами фрагмента: косинус ниже порога, но повтор
/// узнаётся по тексту кандидатов (пятисловные цепочки).
#[tokio::test]
async fn merge_detects_same_text_with_shifted_boundaries() {
    let e = env(json!([])).await;
    let set = set_with(
        &e,
        &[("a", format!("{}\n\n{}", para("SHINGLE"), para("NEW")))],
    );
    let s = import(&e, &set, json!([0])).await;
    assert_eq!(s["fragments_skipped"], 1, "{s}");
    assert_eq!(s["fragments_saved"], 1, "{s}");
    let files = web_files(&e);
    assert!(!files[0].1.contains("SHINGLE"), "{}", files[0].1);
    let ups = payload_updates(&e).await;
    assert_eq!(
        ups[0]["operations"][0]["set_payload"]["points"],
        json!([9]),
        "{ups:?}"
    );
}
