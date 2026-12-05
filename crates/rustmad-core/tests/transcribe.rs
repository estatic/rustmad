//! v3 H.1: расшифровка аудио и видео (ffmpeg → WAV 16 кГц моно → whisper.cpp → текст).
//! Программы — поддельные sh-скрипты: пишут аргументы в журнал и создают ожидаемые файлы.

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::{ProviderCfg, TranscribeCfg};
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::files::{FileState, FileStore};
use rustmad_core::ingest::IngestOptions;
use rustmad_core::jobs::{IngestService, JobState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::transcribe::{transcribe, TranscribeError};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustmad-tr-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library")).unwrap();
    dir
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Поддельные программы: ffmpeg пишет WAV в последний аргумент; whisper пишет `<-of>.txt`.
fn fake_cfg(dir: &Path) -> TranscribeCfg {
    let log = dir.join("calls.log");
    script(
        &dir.join("ffmpeg"),
        &format!(
            "echo \"ffmpeg $*\" >> {log}\nfor a; do last=$a; done\necho WAV > \"$last\"",
            log = log.display()
        ),
    );
    script(
        &dir.join("whisper-cli"),
        &format!(
            "echo \"whisper $*\" >> {log}\nwhile [ $# -gt 0 ]; do [ \"$1\" = -of ] && of=$2; shift; done\nprintf ' Привет из аудио.\\n' > \"$of.txt\"",
            log = log.display()
        ),
    );
    TranscribeCfg {
        ffmpeg: dir.join("ffmpeg"),
        whisper: dir.join("whisper-cli"),
        model: dir.join("ggml-base.bin"),
        ..TranscribeCfg::default()
    }
}

#[tokio::test]
async fn transcribe_runs_ffmpeg_then_whisper() {
    let dir = tmp("run");
    let cfg = fake_cfg(&dir);
    let input = dir.join("library/talk.mp3");
    std::fs::write(&input, b"mp3").unwrap();
    let text = transcribe(&cfg, &input).await.unwrap();
    assert_eq!(text, "Привет из аудио.");
    let log = std::fs::read_to_string(dir.join("calls.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(lines[0].starts_with("ffmpeg -nostdin -y -i "), "{log}");
    assert!(lines[0].contains("-ar 16000 -ac 1 -f wav"), "{log}");
    assert!(lines[1].starts_with("whisper -m "), "{log}");
    assert!(
        lines[1].contains("-l auto") && lines[1].contains("-otxt"),
        "{log}"
    );
    assert!(
        lines[1].contains(" -f /"),
        "вход whisper — флагом -f: {log}"
    );
    // Временные WAV и TXT удалены.
    let wav = lines[0].rsplit(' ').next().unwrap();
    assert!(!Path::new(wav).exists(), "{wav}");
    assert!(!Path::new(&wav.replace(".wav", ".txt")).exists());
}

#[tokio::test]
async fn missing_tool_is_clear_error() {
    let dir = tmp("missing");
    let mut cfg = fake_cfg(&dir);
    cfg.whisper = dir.join("no-such-whisper");
    let input = dir.join("library/talk.mp3");
    std::fs::write(&input, b"mp3").unwrap();
    let err = transcribe(&cfg, &input).await.unwrap_err();
    assert!(matches!(err, TranscribeError::Missing(_)), "{err:?}");
    assert!(err.to_string().contains("no-such-whisper"), "{err}");
}

/// Зависшая программа не держит очередь: предел времени, процесс убит.
#[tokio::test]
async fn hung_tool_times_out_and_is_killed() {
    let dir = tmp("hung");
    let mut cfg = fake_cfg(&dir);
    cfg.timeout_secs = 1;
    let pid = dir.join("pid");
    script(
        &cfg.ffmpeg,
        &format!("echo $$ > {}\nexec sleep 30", pid.display()),
    );
    let input = dir.join("library/talk.mp3");
    std::fs::write(&input, b"mp3").unwrap();
    let started = std::time::Instant::now();
    let err = transcribe(&cfg, &input).await.unwrap_err();
    assert!(matches!(err, TranscribeError::Timeout(1)), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let pid = std::fs::read_to_string(&pid).unwrap();
    let alive = std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .status()
        .unwrap()
        .success();
    assert!(!alive, "процесс {pid} не убит");
}

/// Обёртка (скрипт) запускает программу дочерним процессом: при тайм-ауте убивается
/// вся группа процессов, а не только обёртка.
#[tokio::test]
async fn timeout_kills_grandchildren() {
    let dir = tmp("grand");
    let mut cfg = fake_cfg(&dir);
    cfg.timeout_secs = 1;
    let pid = dir.join("pid");
    script(
        &cfg.ffmpeg,
        &format!("sleep 30 &\necho $! > {}\nwait", pid.display()),
    );
    let input = dir.join("library/talk.mp3");
    std::fs::write(&input, b"mp3").unwrap();
    let err = transcribe(&cfg, &input).await.unwrap_err();
    assert!(matches!(err, TranscribeError::Timeout(1)), "{err:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let pid = std::fs::read_to_string(&pid).unwrap();
    let alive = std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .status()
        .unwrap()
        .success();
    if alive {
        let _ = std::process::Command::new("kill").arg(pid.trim()).status();
    }
    assert!(!alive, "внук {pid} не убит");
}

/// `timeout_secs = 0` — без предела, а не мгновенный отказ.
#[tokio::test]
async fn zero_timeout_means_no_limit() {
    let dir = tmp("zero");
    let mut cfg = fake_cfg(&dir);
    cfg.timeout_secs = 0;
    let input = dir.join("library/talk.mp3");
    std::fs::write(&input, b"mp3").unwrap();
    assert_eq!(transcribe(&cfg, &input).await.unwrap(), "Привет из аудио.");
}

#[tokio::test]
async fn failing_tool_reports_stderr() {
    let dir = tmp("fail");
    let cfg = fake_cfg(&dir);
    script(&cfg.ffmpeg, "echo 'Invalid data found' >&2\nexit 1");
    let input = dir.join("library/talk.mp3");
    std::fs::write(&input, b"mp3").unwrap();
    let err = transcribe(&cfg, &input).await.unwrap_err();
    assert!(err.to_string().contains("Invalid data found"), "{err}");
}

async fn wait(ingest: &IngestService, id: &str) -> JobState {
    for _ in 0..300 {
        let s = ingest.status(id).unwrap();
        if s.state != JobState::Running {
            return s.state;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("job still running");
}

#[tokio::test]
async fn media_job_indexes_transcript() {
    let dir = tmp("job");
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(FakeEmbeddings)
        .mount(&embed)
        .await;
    let qdrant = FakeQdrant::start().await;
    let pcfg = ProviderCfg {
        base_url: embed.uri(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Arc::new(Embedder::new(&pcfg, "e").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    }));
    let opts = IngestOptions {
        dim: DIM as u64,
        ..IngestOptions::default()
    };
    let make = |t: Option<TranscribeCfg>| {
        let s = IngestService::new(
            QdrantClient::new(&qdrant.uri()).into(),
            embedder.clone(),
            dir.join("library"),
            opts,
        );
        match t {
            Some(t) => s.with_transcribe(t),
            None => s,
        }
    };
    let store = Arc::new(FileStore::new(dir.join("library"), dir.join("files.json")));
    store
        .receive("talk.mp3", axum::body::Body::from("mp3"))
        .await
        .unwrap();

    // Без настройки расшифровки — отказ сразу, файл остаётся `new`.
    assert!(make(None)
        .start_file(store.clone(), "talk.mp3", "library")
        .is_err());
    assert_eq!(store.get("talk.mp3").unwrap().state, FileState::New);

    let ingest = make(Some(fake_cfg(&dir)));
    let id = ingest
        .start_file(store.clone(), "talk.mp3", "library")
        .unwrap();
    assert_eq!(wait(&ingest, &id).await, JobState::Done);
    assert_eq!(store.get("talk.mp3").unwrap().state, FileState::Indexed);
    let points = qdrant.points("library");
    assert_eq!(points.len(), 1);
    assert!(points[0].1["text"]
        .as_str()
        .unwrap()
        .contains("Привет из аудио"));
    assert_eq!(points[0].1["sources"][0]["series"], "file:talk.mp3");
    assert_eq!(points[0].1["sources"][0]["title"], "talk");

    // Расшифровка сохранена: читалка не запускает whisper заново.
    let saved = std::fs::read_to_string(store.transcript_path("talk.mp3")).unwrap();
    assert!(saved.contains("Привет из аудио"), "{saved}");
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = rustmad_core::search::SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let state = rustmad_core::http::AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_files(store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, rustmad_core::http::router(state))
            .await
            .unwrap()
    });
    let r = reqwest::get(format!("http://{addr}/reader/file?name=talk.mp3"))
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let html = r.text().await.unwrap();
    assert!(
        html.contains("<h1>talk</h1>") && html.contains("Привет из аудио"),
        "{html}"
    );
    // Список файлов не показывает служебный каталог расшифровок.
    assert!(store
        .list()
        .unwrap()
        .iter()
        .all(|f| !f.name.starts_with('.')));
}
