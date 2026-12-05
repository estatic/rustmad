//! Общий контракт хранилища: одни и те же проверки для каждого бэкенда.

mod common;

use common::fake_qdrant::FakeQdrant;
use rustmad_core::lexical;
use rustmad_core::qdrant::{Point, PointId, QdrantClient, QdrantError, Schema};
use rustmad_core::store::Store;
use serde_json::json;

type R = Result<(), QdrantError>;

fn pt(id: u64, v: [f32; 4], text: &str, series: &str) -> Point {
    Point {
        id: PointId::Num(id),
        vector: v.to_vec(),
        payload: json!({"type": "chunk", "text": text, "sources": [{"series": series, "title": text}]}),
        sparse: Some(lexical::doc_vector(text, &[text])),
    }
}

async fn contract(store: &Store) -> R {
    assert_eq!(store.ensure_collection("c", 4).await?, Schema::Hybrid);
    store
        .upsert(
            "c",
            vec![
                pt(1, [1., 0., 0., 0.], "альфа", "s1"),
                pt(2, [0., 1., 0., 0.], "бета", "s2"),
            ],
        )
        .await?;
    let hits = store.search("c", vec![1., 0., 0., 0.], 1).await?;
    assert_eq!(hits[0].id, PointId::Num(1));
    let (page, _) = store
        .scroll_series("c", "s2", 10, None, &["sources"])
        .await?;
    assert_eq!(
        page.iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
        vec![PointId::Num(2)]
    );
    store.delete_points("c", &[PointId::Num(1)]).await?;
    assert!(store.get_points("c", &[PointId::Num(1)]).await?.is_empty());
    assert!(matches!(
        store.collection_schema("nope").await,
        Err(QdrantError::Status { status: 404, .. })
    ));
    Ok(())
}

#[tokio::test]
async fn qdrant_store_contract() -> R {
    let q = FakeQdrant::start().await;
    let store = Store::from(QdrantClient::new(&q.uri()));
    contract(&store).await
}

#[tokio::test]
async fn disk_store_contract() -> R {
    let d = std::env::temp_dir().join(format!("rustmad-store-contract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let store = Store::Disk(rustmad_core::index::DiskIndex::open(d.clone(), Some(16))?);
    let r = contract(&store).await;
    let _ = std::fs::remove_dir_all(&d);
    r
}

fn cfg_with(index: &str) -> rustmad_core::config::Config {
    let toml = format!(
        "qdrant_url = \"http://127.0.0.1:1\"\nembed_model = \"e\"\n[provider]\nbase_url = \"http://p\"\nmodel = \"m\"\n{index}"
    );
    rustmad_core::config::Config::from_toml_str(&toml, |_| None).unwrap()
}

#[test]
fn store_from_config_disk_clears_migrating() {
    let d = std::env::temp_dir().join(format!("rustmad-sfc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("MIGRATING"), b"").unwrap();
    let cfg = cfg_with(&format!(
        "[index]\nbackend = \"disk\"\ndir = \"{}\"\n",
        d.display()
    ));
    let store = rustmad_core::store::store_from_config(&cfg).unwrap();
    assert!(matches!(store, Store::Disk(_)));
    assert!(!d.join("MIGRATING").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn store_from_config_qdrant_default() {
    let cfg = cfg_with("");
    let store = rustmad_core::store::store_from_config(&cfg).unwrap();
    match store {
        Store::Qdrant { migrating, .. } => {
            assert_eq!(
                migrating,
                Some(std::path::PathBuf::from("/var/db/rustmad/index/MIGRATING"))
            )
        }
        Store::Disk(_) => panic!("expected qdrant"),
    }
}

#[tokio::test]
async fn qdrant_writes_blocked_while_migrating() -> R {
    use rustmad_core::config::ProviderCfg;
    use rustmad_core::embed::Embedder;
    use rustmad_core::http::{router, AppState};
    use rustmad_core::ingest::IngestOptions;
    use rustmad_core::jobs::IngestService;
    use rustmad_core::search::SearchService;
    use std::sync::Arc;

    let q = FakeQdrant::start().await;
    let d = std::env::temp_dir().join(format!("rustmad-migrating-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let flag = d.join("MIGRATING");
    let store =
        Arc::new(Store::from(QdrantClient::new(&q.uri())).with_migrating_flag(flag.clone()));
    store.ensure_collection("c", 4).await?;
    std::fs::write(&flag, b"").unwrap();

    let err = store
        .upsert("c", vec![pt(1, [1., 0., 0., 0.], "альфа", "s1")])
        .await
        .unwrap_err();
    assert!(matches!(err, QdrantError::Migrating), "{err}");
    assert!(matches!(
        store.delete_points("c", &[PointId::Num(1)]).await,
        Err(QdrantError::Migrating)
    ));
    assert!(matches!(
        store.ensure_collection("new", 4).await,
        Err(QdrantError::Migrating)
    ));
    assert_eq!(store.ensure_collection("c", 4).await?, Schema::Hybrid);
    assert!(store.search("c", vec![1., 0., 0., 0.], 1).await.is_ok());
    assert!(store.is_migrating());

    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let ingest = IngestService::new(
        store.clone(),
        Arc::new(Embedder::new(&cfg, "e")),
        d.clone(),
        IngestOptions::default(),
    );
    let search = SearchService::new(store.clone(), Embedder::new(&cfg, "e"));
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_ingest(Arc::new(ingest));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let r = reqwest::Client::new()
        .post(format!("http://{addr}/ingest"))
        .json(&json!({"path": "x.zim", "collection": "c"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 503);
    let body: serde_json::Value = r.json().await.unwrap();
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("идёт переезд индекса"),
        "{body}"
    );

    std::fs::remove_file(&flag).unwrap();
    assert!(!store.is_migrating());
    store
        .upsert("c", vec![pt(1, [1., 0., 0., 0.], "альфа", "s1")])
        .await?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
