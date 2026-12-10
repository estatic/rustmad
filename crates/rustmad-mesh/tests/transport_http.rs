//! The Meshtastic HTTP API transport against a fake node.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::Router;
use prost::Message;
use rustmad_mesh::proto::{
    Data, DeviceMetadata, FromRadio, MeshPacket, MyNodeInfo, NodeInfo as PNodeInfo, Routing,
    ToRadio, User, ROUTING_APP, TEXT_MESSAGE_APP,
};
use rustmad_mesh::settings::NodeId;
use rustmad_mesh::transport::http::HttpTransport;
use rustmad_mesh::transport::{
    run_reader, Inbound, LinkStatus, ReaderTiming, Transport, TransportError,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const ME: u32 = 0x0a0b0c0d;
const PEER: u32 = 0x11223344;

#[derive(Default)]
struct Node {
    out: Mutex<VecDeque<Vec<u8>>>,
    got: Mutex<Vec<ToRadio>>,
    broken: AtomicBool,
    /// Answer want_config with endless node_info frames and no config_complete.
    flood: AtomicBool,
}

impl Node {
    fn push(&self, f: FromRadio) {
        self.out.lock().unwrap().push_back(f.encode_to_vec());
    }
}

fn node_info(num: u32, long: &str, short: &str) -> FromRadio {
    FromRadio {
        node_info: Some(PNodeInfo {
            num,
            user: Some(User {
                long_name: long.into(),
                short_name: short.into(),
            }),
        }),
        ..Default::default()
    }
}

async fn toradio(State(n): State<Arc<Node>>, body: Bytes) -> StatusCode {
    if n.broken.load(Ordering::SeqCst) {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }
    let msg = ToRadio::decode(body).unwrap();
    if msg.want_config_id != 0 && !n.flood.load(Ordering::SeqCst) {
        n.push(FromRadio {
            my_info: Some(MyNodeInfo { my_node_num: ME }),
            ..Default::default()
        });
        n.push(node_info(ME, "Home base", "HOME"));
        n.push(node_info(PEER, "Pocket", "PCKT"));
        n.push(FromRadio {
            metadata: Some(DeviceMetadata {
                firmware_version: "2.7.15".into(),
            }),
            ..Default::default()
        });
        n.push(FromRadio {
            config_complete_id: msg.want_config_id,
            ..Default::default()
        });
    }
    n.got.lock().unwrap().push(msg);
    StatusCode::OK
}

async fn fromradio(State(n): State<Arc<Node>>) -> (StatusCode, Vec<u8>) {
    if n.broken.load(Ordering::SeqCst) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Vec::new());
    }
    if n.flood.load(Ordering::SeqCst) {
        return (StatusCode::OK, node_info(7, "x", "x").encode_to_vec());
    }
    let next = n.out.lock().unwrap().pop_front().unwrap_or_default();
    (StatusCode::OK, next)
}

async fn fake_node() -> (Arc<Node>, String) {
    let node = Arc::new(Node::default());
    let app = Router::new()
        .route("/api/v1/toradio", put(toradio))
        .route("/api/v1/fromradio", get(fromradio))
        .with_state(node.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (node, format!("http://{addr}"))
}

fn text_packet(id: u32, from: u32, to: u32, text: &str) -> FromRadio {
    FromRadio {
        packet: Some(MeshPacket {
            from,
            to,
            channel: 0,
            id,
            want_ack: true,
            decoded: Some(Data {
                portnum: TEXT_MESSAGE_APP,
                payload: text.as_bytes().to_vec(),
                request_id: 0,
            }),
            public_key: vec![9, 9],
            pki_encrypted: true,
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn connect_reads_own_node_and_peers() {
    let (_node, url) = fake_node().await;
    let t = HttpTransport::new(&url);
    let info = t.connect().await.unwrap();
    assert_eq!(info.num, NodeId(ME));
    assert_eq!(info.long_name, "Home base");
    assert_eq!(info.short_name, "HOME");
    assert_eq!(info.firmware, "2.7.15");
    assert!(info
        .nodes
        .iter()
        .any(|n| n.num == NodeId(PEER) && n.long_name == "Pocket"));
}

#[tokio::test]
async fn recv_decodes_text_ack_and_empty() {
    let (node, url) = fake_node().await;
    let t = HttpTransport::new(&url);
    t.connect().await.unwrap();
    node.push(text_packet(42, PEER, ME, "что такое ток"));
    let routing = Routing {
        error_reason: Some(0),
    }
    .encode_to_vec();
    node.push(FromRadio {
        packet: Some(MeshPacket {
            from: PEER,
            to: ME,
            decoded: Some(Data {
                portnum: ROUTING_APP,
                payload: routing,
                request_id: 77,
            }),
            ..Default::default()
        }),
        ..Default::default()
    });

    match t.recv().await.unwrap() {
        Some(Inbound::Text(m)) => {
            assert_eq!(
                (m.id, m.from, m.to, m.channel),
                (42, NodeId(PEER), NodeId(ME), 0)
            );
            assert_eq!(m.text, "что такое ток");
            assert!(m.pki);
            assert_eq!(m.public_key, [9, 9]);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        t.recv().await.unwrap(),
        Some(Inbound::Ack {
            request_id: 77,
            ok: true
        })
    );
    assert_eq!(t.recv().await.unwrap(), None);
}

#[tokio::test]
async fn send_text_puts_a_direct_packet_with_ack() {
    let (node, url) = fake_node().await;
    let t = HttpTransport::new(&url);
    t.connect().await.unwrap();
    let id = t.send_text(NodeId(PEER), "ответ").await.unwrap();
    assert_ne!(id, 0);
    let got = node.got.lock().unwrap();
    let p = got.last().unwrap().packet.clone().unwrap();
    assert_eq!((p.to, p.id, p.want_ack), (PEER, id, true));
    let d = p.decoded.unwrap();
    assert_eq!(
        (d.portnum, d.payload.as_slice()),
        (TEXT_MESSAGE_APP, "ответ".as_bytes())
    );
}

#[tokio::test]
async fn reader_survives_a_node_outage() {
    let (node, url) = fake_node().await;
    let t: Arc<dyn Transport> = Arc::new(HttpTransport::new(&url));
    let (tx, mut rx) = mpsc::channel(8);
    let (st_tx, mut st_rx) = watch::channel(LinkStatus::Down("starting".into()));
    let timing = ReaderTiming {
        idle: Duration::from_millis(10),
        first_backoff: Duration::from_millis(20),
        max_backoff: Duration::from_millis(50),
    };
    tokio::spawn(run_reader(t, tx, st_tx, timing));

    let wait_for = |want_up: bool| {
        let mut st = st_rx.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if matches!(*st.borrow_and_update(), LinkStatus::Up(_)) == want_up {
                        return;
                    }
                    st.changed().await.unwrap();
                }
            })
            .await
            .expect("status")
        }
    };
    wait_for(true).await;
    node.broken.store(true, Ordering::SeqCst);
    wait_for(false).await;
    node.broken.store(false, Ordering::SeqCst);
    wait_for(true).await;

    node.push(text_packet(9, PEER, ME, "снова"));
    let got = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Inbound::Text(m)) = rx.recv().await {
                return m;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(got.text, "снова");
    let _ = st_rx.borrow_and_update();
}

#[tokio::test]
async fn connect_gives_up_on_an_endless_config_dump() {
    let (node, url) = fake_node().await;
    node.flood.store(true, Ordering::SeqCst);
    let t = HttpTransport::new(&url);
    let e = tokio::time::timeout(Duration::from_secs(20), t.connect())
        .await
        .expect("connect must stop")
        .unwrap_err();
    assert!(e.to_string().contains("config"), "{e}");
}

#[tokio::test]
async fn oversized_frame_is_rejected() {
    let (node, url) = fake_node().await;
    let t = HttpTransport::new(&url);
    t.connect().await.unwrap();
    node.push(node_info(0x66, &"a".repeat(70 * 1024), "big"));
    assert!(matches!(t.recv().await, Err(TransportError::Protocol(_))));
}

#[tokio::test]
async fn long_names_are_cut() {
    let (node, url) = fake_node().await;
    let t = HttpTransport::new(&url);
    // Answer the next want_config with a peer whose name is huge.
    node.push(node_info(0x55, &"ы".repeat(300), &"z".repeat(100)));
    let info = t.connect().await.unwrap();
    let peer = info.nodes.iter().find(|n| n.num == NodeId(0x55)).unwrap();
    assert!(peer.long_name.len() <= 40 && peer.short_name.len() <= 40);
}
