mod common;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use rustmad_fetch::config::Config;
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

#[tokio::test]
async fn mqtt_e2e() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let files = tempfile::tempdir().unwrap();
    std::fs::write(files.path().join("a.bin"), common::bytes(50_000)).unwrap();
    let srv = common::serve(files.path()).await;
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::parse(&format!(
        "requesters = [\"maps\"]\n[mqtt]\nhost = \"127.0.0.1\"\nport = {port}\npassword = \"pw\"\n"
    ))
    .unwrap();
    cfg.token = "t".repeat(40);
    cfg.root = d.path().join("data");
    cfg.state_dir = d.path().join("state");
    let _app = rustmad_fetch::mqtt::start(cfg).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    let mut o = MqttOptions::new("maps-test", "127.0.0.1", port);
    o.set_keep_alive(Duration::from_secs(5));
    let (c, mut el) = AsyncClient::new(o, 10);
    c.subscribe("rustmad/fetch/tasks/+/+", QoS::AtLeastOnce)
        .await
        .unwrap();
    // A requester that is not an installed component is refused (its name could be a
    // folder of the core in the shared data folder).
    let bad = format!(
        r#"{{"op":"download","ref":"x","url":"{}/a.bin","dest":"a.bin"}}"#,
        srv.base
    );
    c.publish(
        "rustmad/fetch/requests/library",
        QoS::AtLeastOnce,
        false,
        bad.into_bytes(),
    )
    .await
    .unwrap();
    let body = format!(
        r#"{{"op":"download","ref":"maps:a","url":"{}/a.bin","dest":"pbf/a.bin"}}"#,
        srv.base
    );
    c.publish(
        "rustmad/fetch/requests/maps",
        QoS::AtLeastOnce,
        false,
        body.into_bytes(),
    )
    .await
    .unwrap();
    let t = Instant::now();
    let mut refused = false;
    let mut done = false;
    loop {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "done={done} refused={refused}"
        );
        if let Ok(Ok(Event::Incoming(Packet::Publish(p)))) =
            tokio::time::timeout(Duration::from_millis(200), el.poll()).await
        {
            let v: serde_json::Value = serde_json::from_slice(&p.payload).unwrap();
            if p.topic == "rustmad/fetch/tasks/library/x" {
                assert_eq!(v["state"], "failed", "{v}");
                refused = true;
                continue;
            }
            assert_eq!(p.topic, "rustmad/fetch/tasks/maps/maps:a");
            if v["state"] == "done" {
                assert_eq!(v["dest"], "pbf/a.bin");
                done = true;
            }
        }
        if done && refused {
            break;
        }
    }
    assert_eq!(
        std::fs::read(d.path().join("data/maps/pbf/a.bin"))
            .unwrap()
            .len(),
        50_000
    );
    assert!(!d.path().join("data/library").exists());
}
