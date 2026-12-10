#![cfg(unix)]
//! Maps component through the core: broker (rumqttd) + core + `rustmad-maps` in process,
//! with a fake `versatiles` CLI. Checks menu, open tiles, closed API, MCP split, progress SSE.

use rustmad_component::presence::{self, MqttCfg as ComponentMqtt};
use rustmad_core::components::bus::{spawn_bus, Components};
use rustmad_core::components::registry::Registry;
use rustmad_core::config::{MqttCfg, ProviderCfg};
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_maps::job::PresenceSink;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

const T: &str = "maps-e2e-token-0123456789abcdefXYZ";
const API: &str = "api-secret";
const OPS: &str = "ops-secret";
const AGENT: &str = "agent-secret";

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_broker(port: u16) {
    let text = format!(
        "id = 0\n[router]\nid = 0\nmax_connections = 100\nmax_outgoing_packet_count = 200\n\
         max_segment_size = 1048576\nmax_segment_count = 10\n[v4.1]\nname = \"v4-1\"\n\
         listen = \"127.0.0.1:{port}\"\nnext_connection_delay_ms = 1\n[v4.1.connections]\n\
         connection_timeout_ms = 60000\nmax_payload_size = 262144\nmax_inflight_count = 100\n\
         dynamic_filters = true\n"
    );
    let cfg: rumqttd::Config = toml::from_str(&text).unwrap();
    std::thread::spawn(move || {
        let _ = rumqttd::Broker::new(cfg).start();
    });
}

async fn serve_on(l: tokio::net::TcpListener, app: axum::Router) {
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
}

async fn eventually<R, F, Fut>(what: &str, within: Duration, mut f: F) -> R
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<R>>,
{
    let deadline = Instant::now() + within;
    loop {
        if let Some(v) = f().await {
            return v;
        }
        assert!(Instant::now() < deadline, "{what}: not in {within:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn get(url: &str, bearer: Option<&str>) -> (u16, String) {
    let mut r = reqwest::Client::new().get(url);
    if let Some(b) = bearer {
        r = r.bearer_auth(b);
    }
    let r = r.send().await.unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

async fn tools(core: &str, ep: &str, token: &str) -> Vec<String> {
    let v: Value = reqwest::Client::new()
        .post(format!("{core}{ep}"))
        .bearer_auth(token)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    v["result"]["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn maps_component_through_the_core() {
    let mqtt_port = free_port();
    start_broker(mqtt_port);
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Maps service: temp dir, mini catalog, fake CLI (writes 3 chunks, 300 ms apart).
    let dir = std::env::temp_dir().join(format!("rustmad-maps-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("fake-versatiles");
    std::fs::write(
        &bin,
        "#!/bin/sh\nfor a in \"$@\"; do out=\"$a\"; done\nt=\"$(dirname \"$out\")/.$(basename \"$out\").tmp\"\n\
         for i in 1 2 3; do head -c 500 /dev/zero >> \"$t\"; sleep 0.3; done\nmv \"$t\" \"$out\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let catalog = rustmad_maps::catalog::parse_index(include_bytes!(
        "../../rustmad-maps/tests/fixtures/geofabrik-mini.json"
    ))
    .unwrap();
    std::fs::write(
        dir.join("catalog.json"),
        serde_json::to_vec(&catalog).unwrap(),
    )
    .unwrap();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let maps_url = format!("http://{}", l.local_addr().unwrap());
    std::fs::write(
        dir.join("maps.toml"),
        format!(
            "token = \"{T}\"\ndir = \"{}\"\nversatiles = \"{}\"\nbase_url = \"{maps_url}\"\n",
            dir.display(),
            bin.display()
        ),
    )
    .unwrap();
    let cfg = rustmad_maps::config::Config::load(&dir.join("maps.toml")).unwrap();
    let p = Arc::new(
        presence::start(
            ComponentMqtt {
                host: "127.0.0.1".into(),
                port: mqtt_port,
                user: "rustmad".into(),
                password: "pw".into(),
            },
            rustmad_maps::manifest::manifest(&maps_url),
        )
        .await
        .unwrap(),
    );
    let maps = Arc::new(rustmad_maps::AppState::with_sink(
        cfg,
        Arc::new(PresenceSink(p.clone())),
        GrantTurns::client(),
    ));
    serve_on(l, rustmad_maps::http::router(maps.clone())).await;

    // Core with the maps registry entry.
    let reg = dir.join("components.toml");
    std::fs::write(
        &reg,
        format!("[[component]]\nid = \"maps\"\nbase_url = \"{maps_url}\"\ntoken = \"{T}\"\n"),
    )
    .unwrap();
    let c = Arc::new(Components::new(
        Registry::load(&reg, &dir.join("components.json")).unwrap(),
    ));
    let _bus = spawn_bus(
        c.clone(),
        MqttCfg {
            host: "127.0.0.1".into(),
            port: mqtt_port,
            user: "rustmad".into(),
            password: "pw".into(),
            client_id: "core-maps-e2e".into(),
        },
    );
    let pcfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&pcfg, "e"),
    );
    let state = AppState::new(Arc::new(search))
        .with_api_token(Some(API.into()))
        .with_ops_token(Some(OPS.into()))
        .with_agent_ops_token(Some(AGENT.into()))
        .with_components(c.clone());
    let cl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let core = format!("http://{}", cl.local_addr().unwrap());
    serve_on(cl, router(state)).await;

    // 1. Menu item "Maps" with key m.
    eventually("menu item", Duration::from_secs(5), || async {
        let (_, html) = get(&format!("{core}/"), None).await;
        let at = html.find("<a href=\"/c/maps/\"")?;
        let tag = &html[at..at + html[at..].find('>')?];
        (!tag.contains("menu-off") && tag.contains("accesskey=\"m\"")).then_some(())
    })
    .await;

    // 2. Page fragment inside the core page.
    let (s, html) = get(&format!("{core}/c/maps/"), None).await;
    assert_eq!(s, 200, "{html}");
    assert!(html.contains("id=\"map\""), "{html}");

    // 3. Tiles open, API closed.
    let (s, _) = get(&format!("{core}/c/maps/public/tiles/0/0/0"), None).await;
    assert!(s == 200 || s == 204, "tile: {s}");
    let (s, _) = get(&format!("{core}/c/maps/api/state"), None).await;
    assert_eq!(s, 401);

    // 4. MCP: read tools for the chat agent, write tools only for operations.
    let chat = eventually("gateway tools", Duration::from_secs(5), || async {
        let n = tools(&core, "/mcp", API).await;
        n.contains(&"maps_regions".to_string()).then_some(n)
    })
    .await;
    assert!(chat.contains(&"maps_job".to_string()), "{chat:?}");
    assert!(!chat.contains(&"maps_download".to_string()), "{chat:?}");
    let ops = tools(&core, "/mcp/ops", AGENT).await;
    assert!(ops.contains(&"maps_download".to_string()), "{ops:?}");

    // 5. Download through the core API; progress arrives over SSE.
    let http = reqwest::Client::new();
    let r = http
        .put(format!("{core}/c/maps/api/selection"))
        .bearer_auth(OPS)
        .json(&json!({"regions": ["monaco"], "max_zoom": 12}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let mut sse = http
        .get(format!("{core}/c/maps/events"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status(), 200);
    let r = http
        .post(format!("{core}/c/maps/api/download"))
        .bearer_auth(OPS)
        .json(&json!({"confirm": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
    let mut buf = String::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(buf.contains("event: progress") || buf.contains("event:progress")) {
            let chunk = sse.chunk().await.unwrap().expect("stream open");
            buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no progress event: {buf}"));
    assert!(buf.contains("eta_secs"), "{buf}");

    eventually("job done", Duration::from_secs(10), || async {
        (maps.jobs.snapshot().state == rustmad_maps::job::JobState::Done).then_some(())
    })
    .await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A download queue that grants every turn at once (the queue is tested in rustmad-maps).
#[derive(Default)]
struct GrantTurns(std::sync::Mutex<Option<Arc<rustmad_maps::fetch::FetchClient>>>);

impl GrantTurns {
    fn client() -> Arc<rustmad_maps::fetch::FetchClient> {
        let g = Arc::new(GrantTurns::default());
        let c = rustmad_maps::fetch::FetchClient::new("maps", g.clone());
        c.set_online(true);
        *g.0.lock().unwrap() = Some(c.clone());
        c
    }
}

impl rustmad_maps::fetch::Outbox for GrantTurns {
    fn send(&self, body: serde_json::Value) -> Result<(), String> {
        let c = self.0.lock().unwrap().clone().unwrap();
        let r = body["ref"].as_str().unwrap_or_default().to_string();
        let state = match body["op"].as_str() {
            Some("turn") => "turn",
            Some("release") => "done",
            _ => return Ok(()),
        };
        c.on_task(&r, json!({"ref": r, "state": state}).to_string().as_bytes());
        Ok(())
    }
}
