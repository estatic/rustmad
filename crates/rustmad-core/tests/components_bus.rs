use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use rustmad_component::{topic_event, topic_manifest, topic_status};
use rustmad_core::components::bus::{handle_publish, spawn_bus, Components};
use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::MqttCfg;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOKEN: &str = "maps-secret-token-0123456789abcdef";
const BASE: &str = "http://10.10.0.170:8096";

fn components(name: &str) -> (PathBuf, Arc<Components>) {
    let d = std::env::temp_dir().join(format!("rustmad-bus-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!("[[component]]\nid = \"maps\"\nbase_url = \"{BASE}\"\ntoken = \"{TOKEN}\"\n"),
    )
    .unwrap();
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    (d, Arc::new(Components::new(r)))
}

fn manifest() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "contract": 1, "id": "maps", "name": "Карты", "version": "0.1.0",
        "base_url": BASE, "health": "/health",
        "menu": [{"label": "Карты", "path": "/", "order": 70}]
    }))
    .unwrap()
}

#[tokio::test]
async fn handle_publish_routes_topics() {
    let (d, c) = components("route");
    let mut rx = c.subscribe_events();

    handle_publish(&c, &topic_manifest("maps"), &manifest());
    assert_eq!(
        c.registry.get("maps").unwrap().manifest.unwrap().name,
        "Карты"
    );
    let cache = std::fs::read_to_string(d.join("components.json")).unwrap();
    assert!(cache.contains("Карты") && !cache.contains(TOKEN));

    handle_publish(&c, &topic_status("maps"), b"online");
    assert_eq!(c.registry.get("maps").unwrap().status, Status::Online);
    handle_publish(&c, &topic_status("maps"), b"offline");
    assert_eq!(c.registry.get("maps").unwrap().status, Status::Offline);
    handle_publish(&c, &topic_status("maps"), b"weird");
    assert_eq!(c.registry.get("maps").unwrap().status, Status::Offline);

    let ev = json!({"ts": "2026-11-25T10:00:00Z", "data": {"done": 3}});
    handle_publish(
        &c,
        &topic_event("maps", "state"),
        &serde_json::to_vec(&ev).unwrap(),
    );
    let got = rx.try_recv().expect("event delivered");
    assert_eq!(got, ("maps".to_string(), "state".to_string(), ev));

    // Too big, not JSON, unknown component, foreign topic → nothing.
    let big = json!({"ts": "t", "data": "x".repeat(65_536)});
    handle_publish(
        &c,
        &topic_event("maps", "state"),
        &serde_json::to_vec(&big).unwrap(),
    );
    handle_publish(&c, &topic_event("maps", "state"), b"{not json");
    handle_publish(
        &c,
        &topic_event("other", "state"),
        b"{\"ts\":\"t\",\"data\":1}",
    );
    handle_publish(&c, "homeassistant/sensor/x/state", b"{}");
    assert!(rx.try_recv().is_err(), "no more events");

    // Garbage manifest keeps the previous one; empty retained payload clears it.
    handle_publish(&c, &topic_manifest("maps"), b"{garbage");
    assert!(c.registry.get("maps").unwrap().manifest.is_some());
    handle_publish(&c, &topic_manifest("maps"), b"");
    assert!(c.registry.get("maps").unwrap().manifest.is_none());
    let cache = std::fs::read_to_string(d.join("components.json")).unwrap();
    assert!(!cache.contains("Карты"), "cache follows the clear");
}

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
max_payload_size = 1048576
max_inflight_count = 100
dynamic_filters = true
"#
    );
    let cfg: rumqttd::Config = toml::from_str(&text).unwrap();
    std::thread::spawn(move || {
        let mut broker = rumqttd::Broker::new(cfg);
        let _ = broker.start();
    });
}

/// Финальное ревью I2: сохранённое сообщение больше 256 КБ в `rustmad/#` не рвёт шину ядра
/// навсегда (rumqttc: пакет больше предела — ошибка соединения, retain приходит снова).
#[tokio::test]
async fn oversized_retained_does_not_break_bus() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut opts = MqttOptions::new("test-big", "127.0.0.1", port);
    opts.set_max_packet_size(1_048_576, 1_048_576);
    let (client, mut el) = AsyncClient::new(opts, 10);
    client
        .publish(
            topic_manifest("other"),
            QoS::AtLeastOnce,
            true,
            vec![b'x'; 300_000],
        )
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "big publish timed out");
        if let Ok(Ok(Event::Incoming(Packet::PubAck(_)))) =
            tokio::time::timeout(Duration::from_secs(1), el.poll()).await
        {
            break;
        }
    }
    publish_component(port).await;

    let (_d, c) = components("big");
    let _h = spawn_bus(c.clone(), mqtt_cfg(port, "core-big"));
    assert!(
        wait_online(&c, Duration::from_secs(5)).await,
        "bus survives an oversized retained message"
    );
}

/// Component side: publish retained manifest and `online`, wait for both acks.
async fn publish_component(port: u16) {
    let mut opts = MqttOptions::new("test-maps", "127.0.0.1", port);
    opts.set_keep_alive(Duration::from_secs(5));
    opts.set_max_packet_size(262_144, 262_144);
    let (client, mut el) = AsyncClient::new(opts, 10);
    client
        .publish(topic_manifest("maps"), QoS::AtLeastOnce, true, manifest())
        .await
        .unwrap();
    client
        .publish(topic_status("maps"), QoS::AtLeastOnce, true, "online")
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut acks = 0;
    while acks < 2 {
        assert!(Instant::now() < deadline, "component publish timed out");
        match tokio::time::timeout(Duration::from_secs(1), el.poll()).await {
            Ok(Ok(Event::Incoming(Packet::PubAck(_)))) => acks += 1,
            Ok(Ok(_)) => {}
            Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(_) => {}
        }
    }
}

fn mqtt_cfg(port: u16, client_id: &str) -> MqttCfg {
    MqttCfg {
        host: "127.0.0.1".into(),
        port,
        user: "rustmad".into(),
        password: "pw".into(),
        client_id: client_id.into(),
    }
}

async fn wait_online(c: &Components, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if let Some(e) = c.registry.get("maps") {
            if e.status == Status::Online && e.manifest.is_some() {
                return true;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test]
async fn bus_receives_retained_manifest() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    publish_component(port).await;

    let (_d, c) = components("retained");
    let _h = spawn_bus(c.clone(), mqtt_cfg(port, "core-retained"));
    assert!(
        wait_online(&c, Duration::from_secs(3)).await,
        "retained manifest + online in ≤ 3 s"
    );
}

#[tokio::test]
async fn bus_survives_broker_absent() {
    let port = free_port();
    let (_d, c) = components("absent");
    let h = spawn_bus(c.clone(), mqtt_cfg(port, "core-absent"));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!h.is_finished(), "bus keeps retrying without a broker");
    assert_eq!(c.registry.get("maps").unwrap().status, Status::Unknown);

    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    publish_component(port).await;
    assert!(
        wait_online(&c, Duration::from_secs(10)).await,
        "connects when broker appears, ≤ 10 s"
    );
}
