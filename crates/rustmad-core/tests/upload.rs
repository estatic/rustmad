//! v3 G.1: загрузка файлов через UI — потоковый `POST /ops/upload?name=`, манифест файлов.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::files::{FileState, FileStore};
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const OPS: &str = "ops-secret";
const AGENT: &str = "agent-secret";

struct App {
    url: String,
    addr: std::net::SocketAddr,
    dir: PathBuf,
}

async fn spawn_max(name: &str, max: Option<u64>) -> App {
    let dir = std::env::temp_dir().join(format!("rustmad-upload-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library")).unwrap();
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
    let mut store = FileStore::new(dir.join("library"), dir.join("files.json"));
    if let Some(m) = max {
        store = store.with_max_bytes(m);
    }
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_ops_token(Some(OPS.into()))
        .with_agent_ops_token(Some(AGENT.into()))
        .with_files(Arc::new(store));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    App {
        url: format!("http://{addr}"),
        addr,
        dir,
    }
}

async fn spawn(name: &str) -> App {
    spawn_max(name, None).await
}

async fn upload(app: &App, name: &str, body: &'static [u8], token: Option<&str>) -> (u16, Value) {
    let mut r = reqwest::Client::new()
        .post(format!("{}/ops/upload", app.url))
        .query(&[("name", name)])
        .header("content-type", "application/octet-stream")
        .body(body);
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    let r = r.send().await.unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

async fn files(app: &App) -> Vec<Value> {
    let v: Value = reqwest::Client::new()
        .get(format!("{}/ops/files", app.url))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    v["files"].as_array().unwrap().clone()
}

/// Файлы каталога библиотеки (включая скрытые временные).
fn library(app: &App) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(app.dir.join("library"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn upload_md_lands_in_library_and_manifest() {
    let app = spawn("md").await;
    let (s, b) = upload(&app, "Заметки.md", b"# Title\n\ntext", Some(OPS)).await;
    assert_eq!(s, 201, "{b}");
    assert_eq!(b["name"], "Заметки.md");
    assert_eq!(b["kind"], "markdown");
    assert_eq!(b["state"], "new");
    assert_eq!(b["size"], 13);
    assert_eq!(library(&app), vec!["Заметки.md".to_string()]);
    assert_eq!(
        std::fs::read(app.dir.join("library/Заметки.md")).unwrap(),
        b"# Title\n\ntext"
    );
    let list = files(&app).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "Заметки.md");
    assert!(app.dir.join("files.json").is_file());
}

#[tokio::test]
async fn upload_rejects_bad_names() {
    let app = spawn("names").await;
    for name in [
        "../a.md",
        "a/b.md",
        "a\\b.md",
        ".hidden.md",
        "a\u{7}.md",
        "",
        "..",
    ] {
        let (s, _) = upload(&app, name, b"x", Some(OPS)).await;
        assert_eq!(s, 400, "{name:?}");
    }
    assert!(library(&app).is_empty());
    assert!(files(&app).await.is_empty());
}

#[tokio::test]
async fn upload_rejects_unknown_type() {
    let app = spawn("type").await;
    let (s, _) = upload(&app, "a.exe", b"x", Some(OPS)).await;
    assert_eq!(s, 415);
    assert!(library(&app).is_empty());
}

#[tokio::test]
async fn upload_existing_name_conflicts() {
    let app = spawn("dup").await;
    assert_eq!(upload(&app, "a.html", b"old", Some(OPS)).await.0, 201);
    let (s, _) = upload(&app, "a.html", b"new", Some(OPS)).await;
    assert_eq!(s, 409);
    assert_eq!(
        std::fs::read(app.dir.join("library/a.html")).unwrap(),
        b"old"
    );
    assert_eq!(
        library(&app),
        vec!["a.html".to_string()],
        "нет временных файлов"
    );
}

#[tokio::test]
async fn upload_needs_ops_token() {
    let app = spawn("auth").await;
    assert_eq!(upload(&app, "a.md", b"x", None).await.0, 401);
    assert_eq!(upload(&app, "a.md", b"x", Some(AGENT)).await.0, 401);
    assert!(library(&app).is_empty());
}

#[tokio::test]
async fn upload_too_large_is_413_and_removed() {
    let app = spawn_max("big", Some(4)).await;
    let (s, _) = upload(&app, "a.md", b"0123456789", Some(OPS)).await;
    assert_eq!(s, 413);
    assert!(library(&app).is_empty());
    assert!(files(&app).await.is_empty());
}

/// Клиент обрывает поток: временный файл удалён, записи в манифесте нет.
#[tokio::test]
async fn aborted_upload_leaves_nothing() {
    let app = spawn("abort").await;
    let mut tcp = tokio::net::TcpStream::connect(app.addr).await.unwrap();
    let head = format!(
        "POST /ops/upload?name=a.md HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {OPS}\r\n\
         Content-Type: application/octet-stream\r\nContent-Length: 100000\r\n\r\n"
    );
    tcp.write_all(head.as_bytes()).await.unwrap();
    tcp.write_all(&[b'x'; 1000]).await.unwrap();
    tcp.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(tcp);
    for _ in 0..40 {
        if library(&app).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(library(&app).is_empty(), "{:?}", library(&app));
    assert!(files(&app).await.is_empty());
}

/// Перезапуск во время индексации: `indexing` → `new`, файл не висит.
#[tokio::test]
async fn restart_resets_indexing() {
    let app = spawn("restart").await;
    assert_eq!(upload(&app, "a.md", b"x", Some(OPS)).await.0, 201);
    let store = FileStore::new(app.dir.join("library"), app.dir.join("files.json"));
    store
        .set_state("a.md", FileState::Indexing, Some("job-1".into()), None)
        .unwrap();
    assert_eq!(store.reset_indexing().unwrap(), 1);
    let e = store.get("a.md").unwrap();
    assert_eq!((e.state, e.job), (FileState::New, None));
}

/// Перезапуск сохраняет офсет прерванного файла и ставит пометку.
/// Итог `indexed` или `failed` офсет очищает.
#[tokio::test]
async fn restart_keeps_resume_offset() {
    let app = spawn("resume").await;
    assert_eq!(upload(&app, "a.md", b"x", Some(OPS)).await.0, 201);
    let store = FileStore::new(app.dir.join("library"), app.dir.join("files.json"));
    assert_eq!(store.get("a.md").unwrap().resume, None);
    store
        .set_state("a.md", FileState::Indexing, Some("job-1".into()), None)
        .unwrap();
    store.set_resume("a.md", Some(40)).unwrap();
    assert_eq!(store.reset_indexing().unwrap(), 1);
    let e = store.get("a.md").unwrap();
    assert_eq!(
        (e.state, e.resume, e.interrupted),
        (FileState::New, Some(40), true)
    );
    assert!(rustmad_core::i18n::localize(
        rustmad_core::i18n::Lang::Ru,
        &e.error.unwrap(),
        rustmad_core::i18n::Esc::Html
    )
    .contains("со статьи 40"));
    store
        .set_state("a.md", FileState::Indexed, None, None)
        .unwrap();
    let e = store.get("a.md").unwrap();
    assert_eq!((e.resume, e.interrupted), (None, false));
    store.set_resume("a.md", Some(7)).unwrap();
    store
        .set_state("a.md", FileState::Failed, None, Some("x".into()))
        .unwrap();
    assert_eq!(
        store.get("a.md").unwrap().resume,
        Some(7),
        "failed хранит офсет: повторный запуск продолжит с него"
    );
}

/// Перезапуск во время удаления: `deleting` → `failed` с подсказкой повторить.
#[tokio::test]
async fn restart_fails_unfinished_delete() {
    let app = spawn("deleting").await;
    assert_eq!(upload(&app, "a.md", b"x", Some(OPS)).await.0, 201);
    let store = FileStore::new(app.dir.join("library"), app.dir.join("files.json"));
    store
        .set_state("a.md", FileState::Deleting, None, None)
        .unwrap();
    assert_eq!(store.reset_indexing().unwrap(), 1);
    let e = store.get("a.md").unwrap();
    assert_eq!(e.state, FileState::Failed);
    assert!(rustmad_core::i18n::localize(
        rustmad_core::i18n::Lang::Ru,
        &e.error.unwrap(),
        rustmad_core::i18n::Esc::Html
    )
    .contains("удаление прервано"));
}

/// ZIM, лежащие в библиотеке до v3, видны в списке как проиндексированные.
#[tokio::test]
async fn existing_zims_are_listed_as_indexed() {
    let app = spawn("zims").await;
    std::fs::write(app.dir.join("library/old.zim"), b"zim").unwrap();
    let list = files(&app).await;
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0]["name"].as_str(), list[0]["state"].as_str()),
        (Some("old.zim"), Some("indexed"))
    );
}

/// Ревью v3 I3: служба умерла во время загрузки — при старте брошенные `.upload-*` удаляются,
/// служебные каталоги (`.transcripts`) остаются.
#[tokio::test]
async fn startup_sweeps_partial_uploads() {
    let app = spawn("sweep").await;
    let lib = app.dir.join("library");
    std::fs::write(lib.join(".upload-deadbeef"), b"half").unwrap();
    std::fs::create_dir_all(lib.join(".transcripts")).unwrap();
    std::fs::write(lib.join("keep.md"), b"x").unwrap();
    let store = FileStore::new(lib.clone(), app.dir.join("files.json"));
    assert_eq!(store.sweep_partial_uploads().unwrap(), 1);
    assert!(!lib.join(".upload-deadbeef").exists());
    assert!(lib.join(".transcripts").is_dir() && lib.join("keep.md").is_file());
}
