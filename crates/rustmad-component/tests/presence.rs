//! Присутствие компонента по MQTT: сохранённый манифест, `online`, LWT `offline`.

use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use rustmad_component::presence::{self, MqttCfg};
use rustmad_component::Manifest;
use serde_json::json;
use std::collections::HashMap;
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

fn manifest() -> Manifest {
    serde_json::from_value(json!({
        "contract": 1, "id": "hello", "name": "Привет", "version": "0.1.0",
        "base_url": "http://127.0.0.1:9000", "health": "/health"
    }))
    .unwrap()
}

/// Наблюдатель: подписан на `rustmad/#`, копит последние сообщения по темам.
struct Observer {
    el: rumqttc::EventLoop,
    _c: AsyncClient,
    seen: HashMap<String, Vec<u8>>,
}

impl Observer {
    async fn new(port: u16) -> Observer {
        let mut o = MqttOptions::new("observer", "127.0.0.1", port);
        o.set_keep_alive(Duration::from_secs(5));
        let (c, el) = AsyncClient::new(o, 10);
        c.subscribe("rustmad/#", QoS::AtLeastOnce).await.unwrap();
        Observer {
            el,
            _c: c,
            seen: HashMap::new(),
        }
    }

    /// Ждёт, пока `topic` получит `payload`.
    async fn wait(&mut self, topic: &str, ok: impl Fn(&[u8]) -> bool, within: Duration) {
        let deadline = Instant::now() + within;
        loop {
            if self.seen.get(topic).is_some_and(|p| ok(p)) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{topic}: not seen; got {:?}",
                self.seen.keys()
            );
            if let Ok(Ok(Event::Incoming(Packet::Publish(p)))) =
                tokio::time::timeout(Duration::from_millis(200), self.el.poll()).await
            {
                self.seen.insert(p.topic.clone(), p.payload.to_vec());
            }
        }
    }
}

fn cfg(port: u16) -> MqttCfg {
    MqttCfg {
        host: "127.0.0.1".into(),
        port,
        user: "rustmad".into(),
        password: "pw".into(),
    }
}

#[tokio::test]
async fn manifest_retained_and_lwt_on_drop() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let p = presence::start(cfg(port), manifest()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Наблюдатель приходит позже: манифест и статус — из сохранённых (retain).
    let mut obs = Observer::new(port).await;
    let s = Duration::from_secs(5);
    obs.wait(
        "rustmad/components/hello/manifest",
        |b| serde_json::from_slice::<Manifest>(b).is_ok_and(|m| m.id == "hello"),
        s,
    )
    .await;
    obs.wait("rustmad/components/hello/status", |b| b == b"online", s)
        .await;

    p.publish_event("tick", json!({"n": 1})).await.unwrap();
    obs.wait(
        "rustmad/hello/events/tick",
        |b| {
            serde_json::from_slice::<serde_json::Value>(b).is_ok_and(|v| {
                v["data"]["n"] == 1 && v["ts"].as_str().is_some_and(|t| t.ends_with('Z'))
            })
        },
        s,
    )
    .await;

    // Обрыв без DISCONNECT: брокер публикует LWT.
    drop(p);
    obs.wait("rustmad/components/hello/status", |b| b == b"offline", s)
        .await;
}

#[tokio::test]
async fn shutdown_publishes_offline() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = presence::start(cfg(port), manifest()).await.unwrap();
    let mut obs = Observer::new(port).await;
    let s = Duration::from_secs(5);
    obs.wait("rustmad/components/hello/status", |b| b == b"online", s)
        .await;
    p.shutdown().await;
    obs.wait("rustmad/components/hello/status", |b| b == b"offline", s)
        .await;
}

/// Финальное ревью I3: без брокера `publish_event` не зависает (канал rumqttc ограничен,
/// цикл без соединения его не читает). Событие отбрасывается с ошибкой.
#[tokio::test]
async fn publish_event_does_not_block_without_broker() {
    let port = free_port();
    let p = presence::start(cfg(port), manifest()).await.unwrap();
    let r = tokio::time::timeout(Duration::from_secs(3), async {
        let mut errors = 0;
        for i in 0..400 {
            if p.publish_event("tick", json!({ "n": i })).await.is_err() {
                errors += 1;
            }
        }
        errors
    })
    .await;
    let errors = r.expect("400 events return in ≤ 3 s without a broker");
    assert!(errors > 0, "full queue is reported as an error");
}

async fn plain_client(port: u16, id: &str) -> (AsyncClient, rumqttc::EventLoop) {
    let mut o = MqttOptions::new(id, "127.0.0.1", port);
    o.set_keep_alive(Duration::from_secs(5));
    AsyncClient::new(o, 10)
}

#[tokio::test]
async fn subscribe_and_publish_roundtrip() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = presence::start(cfg(port), manifest()).await.unwrap();
    let mut rx = p.subscribe("rustmad/fetch/requests/+").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (c, mut el) = plain_client(port, "sender").await;
    c.publish(
        "rustmad/fetch/requests/maps",
        QoS::AtLeastOnce,
        false,
        b"{\"x\":1}".to_vec(),
    )
    .await
    .unwrap();
    // Drive the sender's loop until the message comes back to the component.
    let got = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                m = rx.recv() => return m,
                _ = el.poll() => {}
            }
        }
    })
    .await
    .expect("message within 5 s")
    .unwrap();
    assert_eq!(got.0, "rustmad/fetch/requests/maps");
    assert_eq!(got.1, b"{\"x\":1}".to_vec());
}

#[tokio::test]
async fn publish_retained_seen_by_late_subscriber() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = presence::start(cfg(port), manifest()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    p.publish(
        "rustmad/fetch/tasks/maps/r1",
        b"{\"state\":\"done\"}".to_vec(),
        1,
        true,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut obs = Observer::new(port).await;
    obs.wait(
        "rustmad/fetch/tasks/maps/r1",
        |b| b == b"{\"state\":\"done\"}",
        Duration::from_secs(5),
    )
    .await;
}

#[tokio::test]
async fn foreign_topic_refused() {
    let port = free_port();
    let p = presence::start(cfg(port), manifest()).await.unwrap();
    assert!(p.subscribe("other/#").is_err());
    assert!(p.publish("x/y", vec![], 0, false).await.is_err());
    assert!(p.publish("rustmad/a/+", vec![], 0, false).await.is_err());
}

#[test]
fn topic_filter_matching() {
    use rustmad_component::presence::topic_matches as m;
    assert!(m("rustmad/fetch/requests/+", "rustmad/fetch/requests/maps"));
    assert!(!m(
        "rustmad/fetch/requests/+",
        "rustmad/fetch/requests/maps/x"
    ));
    assert!(m("rustmad/#", "rustmad/a/b"));
    assert!(m(
        "rustmad/components/+/status",
        "rustmad/components/maps/status"
    ));
    assert!(!m(
        "rustmad/components/+/status",
        "rustmad/components/maps/manifest"
    ));
}
