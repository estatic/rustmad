#![cfg(unix)]
//! Maps job through a real download service: broker, `rustmad-fetch` with curl, the maps
//! queue client over MQTT, a local Geofabrik stand-in and a fake `versatiles`.

use rustmad_component::presence::{self, MqttCfg};
use rustmad_maps::catalog::parse_index;
use rustmad_maps::config::Config;
use rustmad_maps::job::{JobState, Jobs, NoEvents};
use rustmad_maps::selection::Selection;
use rustmad_maps::tiles::TileStore;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_broker(port: u16) {
    let text = format!(
        r#"
id = 0
[router]
id = 0
max_connections = 100
max_outgoing_packet_count = 200
max_segment_size = 1048576
max_segment_count = 10
[v4.1]
name = "v4-1"
listen = "127.0.0.1:{port}"
next_connection_delay_ms = 1
[v4.1.connections]
connection_timeout_ms = 60000
max_payload_size = 262144
max_inflight_count = 100
dynamic_filters = true
"#
    );
    let cfg: rumqttd::Config = toml::from_str(&text).unwrap();
    std::thread::spawn(move || {
        let _ = rumqttd::Broker::new(cfg).start();
    });
}

/// Geofabrik stand-in: the monaco PBF and its md5.
async fn geofabrik(body: Vec<u8>) -> String {
    use md5::{Digest, Md5};
    let sum: String = Md5::digest(&body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let app = axum::Router::new()
        .route(
            "/europe/monaco-latest.osm.pbf",
            axum::routing::get(move || async move { body }),
        )
        .route(
            "/europe/monaco-latest.osm.pbf.md5",
            axum::routing::get(move || async move { format!("{sum}  monaco-latest.osm.pbf\n") }),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{a}/")
}

const FAKE_CLI: &str =
    "#!/bin/sh\nfor a in \"$@\"; do out=\"$a\"; done\nhead -c 1000 /dev/zero > \"$out\"\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn maps_job_through_fetch() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let maps_dir = data.join("maps");
    std::fs::create_dir_all(&maps_dir).unwrap();

    // The download service.
    let mut fcfg = rustmad_fetch::config::Config::parse(&format!(
        "requesters = [\"maps\"]\n[mqtt]\nhost = \"127.0.0.1\"\nport = {port}\npassword = \"pw\"\n"
    ))
    .unwrap();
    fcfg.token = "t".repeat(40);
    fcfg.root = data.clone();
    fcfg.state_dir = d.path().join("fetch-state");
    let _fetch = rustmad_fetch::mqtt::start(fcfg).await.unwrap();

    // Maps: presence, the queue client, the job.
    let pbf: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    let base = geofabrik(pbf.clone()).await;
    let bin = d.path().join("fake-versatiles");
    std::fs::write(&bin, FAKE_CLI).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cp = d.path().join("maps.toml");
    std::fs::write(
        &cp,
        format!(
            "token = \"{}\"\ndir = \"{}\"\nversatiles = \"{}\"\nplanet_url = \"http://planet.invalid/p\"\ngeofabrik_url = \"{base}\"\n",
            "t".repeat(32),
            maps_dir.display(),
            bin.display()
        ),
    )
    .unwrap();
    let cfg = Config::load(&cp).unwrap();
    let p = Arc::new(
        presence::start(
            MqttCfg {
                host: "127.0.0.1".into(),
                port,
                user: "rustmad".into(),
                password: "pw".into(),
            },
            rustmad_maps::manifest::manifest("http://127.0.0.1:1"),
        )
        .await
        .unwrap(),
    );
    let client = rustmad_maps::fetch::connect("maps", p.clone()).unwrap();
    let built: Arc<Mutex<Vec<Vec<PathBuf>>>> = Default::default();
    let b2 = built.clone();
    let j = Jobs::new(
        &cfg,
        Arc::new(TileStore::default()),
        Arc::new(NoEvents),
        client.clone(),
    )
    .with_tick(Duration::from_millis(100))
    .with_graph_build(Arc::new(move |p: &[PathBuf]| {
        b2.lock().unwrap().push(p.to_vec());
        Ok(())
    }));
    let catalog = parse_index(include_bytes!("fixtures/geofabrik-mini.json")).unwrap();
    j.start(
        Selection {
            regions: vec!["monaco".into()],
            max_zoom: 12,
            routing: true,
            sea: false,
        },
        &catalog,
        true,
    )
    .unwrap();

    let t = Instant::now();
    while j.snapshot().state == JobState::Running {
        assert!(t.elapsed() < Duration::from_secs(30), "{:?}", j.snapshot());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(j.snapshot().state, JobState::Done, "{:?}", j.snapshot());
    assert_eq!(
        std::fs::read(maps_dir.join("pbf/monaco.osm.pbf")).unwrap(),
        pbf
    );
    assert!(maps_dir.join("tiles/monaco.pmtiles").exists());
    assert_eq!(
        *built.lock().unwrap(),
        [vec![maps_dir.join("pbf/monaco.osm.pbf")]]
    );
    // The retained task states came over MQTT.
    let t = Instant::now();
    while client.state("maps:tiles:1:monaco").as_deref() != Some("done") {
        assert!(t.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(client.state("maps:pbf:1:monaco").as_deref(), Some("done"));
}
