//! USB serial: frames `0x94 0xC3 <len u16 BE> <protobuf>`, log text between frames.

use prost::Message;
use rustmad_mesh::proto::{
    Data, FromRadio, MeshPacket, MyNodeInfo, NodeInfo as PNodeInfo, Routing, ToRadio, User,
    ROUTING_APP, TEXT_MESSAGE_APP,
};
use rustmad_mesh::settings::NodeId;
use rustmad_mesh::transport::frame::{encode, Decoder, MAX_LEN};
use rustmad_mesh::transport::serial::SerialTransport;
use rustmad_mesh::transport::{Inbound, Transport};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

const ME: u32 = 0x0a0b0c0d;

#[test]
fn frame_round_trip() {
    assert_eq!(encode(b"abc"), vec![0x94, 0xC3, 0, 3, b'a', b'b', b'c']);
    let mut d = Decoder::default();
    d.push(&encode(b"hello"));
    assert_eq!(d.next_frame().as_deref(), Some(&b"hello"[..]));
    assert_eq!(d.next_frame(), None);
}

#[test]
fn log_text_before_a_frame_is_skipped() {
    let mut d = Decoder::default();
    d.push(b"INFO | ??:??:?? 3 [Router] boot\r\n\x94");
    assert_eq!(d.next_frame(), None);
    let f = encode(b"xy");
    d.push(&f[1..3]);
    assert_eq!(d.next_frame(), None, "header and half the length");
    d.push(&f[3..]);
    assert_eq!(d.next_frame().as_deref(), Some(&b"xy"[..]));
}

#[test]
fn oversized_length_is_not_a_frame() {
    let mut d = Decoder::default();
    let n = (MAX_LEN + 1) as u16;
    d.push(&[0x94, 0xC3, (n >> 8) as u8, n as u8]);
    d.push(&encode(b"ok"));
    assert_eq!(d.next_frame().as_deref(), Some(&b"ok"[..]));
}

#[test]
fn endless_garbage_does_not_grow_the_buffer() {
    let mut d = Decoder::default();
    for _ in 0..1000 {
        d.push(&[b'x'; 100]);
        assert_eq!(d.next_frame(), None);
    }
    assert!(d.buffered() < 2 * MAX_LEN, "{}", d.buffered());
}

/// A fake node on the other end of a duplex pipe.
async fn node(mut s: DuplexStream, seen: Arc<Mutex<Vec<ToRadio>>>) {
    let mut d = Decoder::default();
    let mut buf = [0u8; 256];
    loop {
        let n = match s.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        d.push(&buf[..n]);
        while let Some(f) = d.next_frame() {
            let m = ToRadio::decode(f.as_slice()).unwrap();
            seen.lock().unwrap().push(m.clone());
            let mut out = Vec::new();
            if m.want_config_id != 0 {
                out.extend_from_slice(b"DEBUG | log line\n");
                for fr in [
                    FromRadio {
                        my_info: Some(MyNodeInfo { my_node_num: ME }),
                        ..Default::default()
                    },
                    FromRadio {
                        node_info: Some(PNodeInfo {
                            num: ME,
                            user: Some(User {
                                long_name: "Home".into(),
                                short_name: "HM".into(),
                            }),
                        }),
                        ..Default::default()
                    },
                    FromRadio {
                        config_complete_id: m.want_config_id,
                        ..Default::default()
                    },
                    FromRadio {
                        packet: Some(MeshPacket {
                            from: 7,
                            to: ME,
                            id: 99,
                            decoded: Some(Data {
                                portnum: TEXT_MESSAGE_APP,
                                payload: b"what is ohm".to_vec(),
                                request_id: 0,
                            }),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ] {
                    out.extend_from_slice(&encode(&fr.encode_to_vec()));
                }
            }
            if let Some(p) = &m.packet {
                let ack = Routing {
                    error_reason: Some(0),
                }
                .encode_to_vec();
                let fr = FromRadio {
                    packet: Some(MeshPacket {
                        from: ME,
                        to: ME,
                        decoded: Some(Data {
                            portnum: ROUTING_APP,
                            payload: ack,
                            request_id: p.id,
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                out.extend_from_slice(&encode(&fr.encode_to_vec()));
            }
            if s.write_all(&out).await.is_err() {
                return;
            }
        }
    }
}

fn rig() -> (SerialTransport, Arc<Mutex<Vec<ToRadio>>>, Arc<AtomicU32>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let opens = Arc::new(AtomicU32::new(0));
    let (s2, o2) = (seen.clone(), opens.clone());
    let t = SerialTransport::with_opener(move || {
        o2.fetch_add(1, Ordering::SeqCst);
        let (a, b) = tokio::io::duplex(4096);
        tokio::spawn(node(b, s2.clone()));
        Ok(Box::new(a))
    });
    (t, seen, opens)
}

async fn recv_some(t: &SerialTransport) -> Inbound {
    for _ in 0..50 {
        if let Some(m) = t.recv().await.unwrap() {
            return m;
        }
    }
    panic!("nothing received");
}

#[tokio::test]
async fn connect_reads_the_node_and_skips_log_text() {
    let (t, _seen, opens) = rig();
    let info = t.connect().await.unwrap();
    assert_eq!(info.num, NodeId(ME));
    assert_eq!(info.long_name, "Home");
    assert_eq!(opens.load(Ordering::SeqCst), 1);
    match recv_some(&t).await {
        Inbound::Text(m) => {
            assert_eq!(m.from, NodeId(7));
            assert_eq!(m.text, "what is ohm");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn send_text_writes_a_packet_and_gets_an_ack() {
    let (t, seen, _) = rig();
    t.connect().await.unwrap();
    let _ = recv_some(&t).await; // the text from the dump
    let id = t
        .send_text(NodeId(7), "Ohm: unit of resistance")
        .await
        .unwrap();
    assert_eq!(
        recv_some(&t).await,
        Inbound::Ack {
            request_id: id,
            ok: true
        }
    );
    let sent = seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|m| m.packet.clone())
        .unwrap();
    assert_eq!(sent.to, 7);
    assert!(sent.want_ack);
    assert_eq!(sent.decoded.unwrap().payload, b"Ohm: unit of resistance");
}

#[tokio::test]
async fn recv_before_connect_is_an_error_and_connect_reopens() {
    let (t, _, opens) = rig();
    assert!(t.recv().await.is_err());
    t.connect().await.unwrap();
    t.connect().await.unwrap();
    assert_eq!(opens.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn open_failure_is_an_io_error() {
    let t = SerialTransport::new(std::path::Path::new("/nonexistent/cuaU9"));
    assert!(t.connect().await.is_err());
}
