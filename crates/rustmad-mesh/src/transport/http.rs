//! The node's HTTP API: `PUT /api/v1/toradio`, `GET /api/v1/fromradio` (one protobuf
//! `FromRadio` per call, empty body — nothing waiting). The API has no password: anyone
//! on the LAN can drive the node; USB serial closes that hole.

use super::{Inbound, InboundText, KnownNode, NodeInfo, Transport, TransportError};
use crate::proto::{self, FromRadio, MeshPacket, ToRadio};
use crate::settings::NodeId;
use crate::text::truncate_bytes;
use prost::Message;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// How many empty reads `connect` tolerates while waiting for the config dump.
const CONFIG_EMPTY_READS: u32 = 50;
const CONFIG_EMPTY_PAUSE: Duration = Duration::from_millis(100);
/// Most frames in one config dump (a node with a big node DB sends a few hundred).
const CONFIG_MAX_FRAMES: u32 = 2000;
/// Most nodes kept from the dump.
const MAX_NODES: usize = 500;
/// Most bytes of a node name kept.
const NAME_BYTES: usize = 40;
/// Largest accepted `FromRadio` (real ones are under 1 KiB).
const MAX_FRAME_BYTES: usize = 64 * 1024;

pub struct HttpTransport {
    base: String,
    http: reqwest::Client,
    next_id: AtomicU32,
}

fn io(e: impl std::fmt::Display) -> TransportError {
    TransportError::Io(e.to_string())
}

/// A start value for packet ids that differs between runs.
fn seed() -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (t.subsec_nanos() ^ (t.as_secs() as u32).rotate_left(16)) | 1
}

impl HttpTransport {
    pub fn new(base_url: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self {
            base: base_url.trim_end_matches('/').to_string(),
            http,
            next_id: AtomicU32::new(seed()),
        }
    }

    fn id(&self) -> u32 {
        loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 {
                return id;
            }
        }
    }

    async fn put(&self, msg: &ToRadio) -> Result<(), TransportError> {
        let r = self
            .http
            .put(format!("{}/api/v1/toradio", self.base))
            .header("Content-Type", "application/x-protobuf")
            .body(msg.encode_to_vec())
            .send()
            .await
            .map_err(io)?;
        if !r.status().is_success() {
            return Err(io(format!("toradio: HTTP {}", r.status())));
        }
        Ok(())
    }

    async fn get(&self) -> Result<Option<FromRadio>, TransportError> {
        let r = self
            .http
            .get(format!("{}/api/v1/fromradio?all=false", self.base))
            .send()
            .await
            .map_err(io)?;
        if !r.status().is_success() {
            return Err(io(format!("fromradio: HTTP {}", r.status())));
        }
        if r.content_length()
            .is_some_and(|n| n > MAX_FRAME_BYTES as u64)
        {
            return Err(TransportError::Protocol("frame too large".into()));
        }
        let mut body = Vec::new();
        let mut r = r;
        while let Some(chunk) = r.chunk().await.map_err(io)? {
            if body.len() + chunk.len() > MAX_FRAME_BYTES {
                return Err(TransportError::Protocol("frame too large".into()));
            }
            body.extend_from_slice(&chunk);
        }
        if body.is_empty() {
            return Ok(None);
        }
        FromRadio::decode(body.as_slice())
            .map(Some)
            .map_err(|e| TransportError::Protocol(e.to_string()))
    }
}

fn inbound(f: FromRadio) -> Inbound {
    let Some(MeshPacket {
        from,
        to,
        channel,
        decoded: Some(d),
        id,
        public_key,
        pki_encrypted,
        ..
    }) = f.packet
    else {
        return Inbound::Other;
    };
    match d.portnum {
        proto::TEXT_MESSAGE_APP => Inbound::Text(InboundText {
            id,
            from: NodeId(from),
            to: NodeId(to),
            channel,
            text: String::from_utf8_lossy(&d.payload).into_owned(),
            pki: pki_encrypted,
            public_key,
        }),
        proto::ROUTING_APP => match proto::Routing::decode(d.payload.as_slice()) {
            Ok(proto::Routing {
                error_reason: Some(reason),
            }) => Inbound::Ack {
                request_id: d.request_id,
                ok: reason == 0,
            },
            _ => Inbound::Other,
        },
        _ => Inbound::Other,
    }
}

#[async_trait::async_trait]
impl Transport for HttpTransport {
    async fn connect(&self) -> Result<NodeInfo, TransportError> {
        let nonce = self.id();
        self.put(&ToRadio {
            want_config_id: nonce,
            ..Default::default()
        })
        .await?;
        let (mut me, mut firmware, mut nodes) = (None, String::new(), Vec::new());
        let (mut empty, mut frames) = (0, 0);
        loop {
            frames += 1;
            if frames > CONFIG_MAX_FRAMES {
                return Err(io("config dump too long"));
            }
            let Some(f) = self.get().await? else {
                empty += 1;
                if empty > CONFIG_EMPTY_READS {
                    return Err(io("no config from the node"));
                }
                tokio::time::sleep(CONFIG_EMPTY_PAUSE).await;
                continue;
            };
            if let Some(m) = &f.my_info {
                me = Some(m.my_node_num);
            }
            if let Some(m) = &f.metadata {
                firmware = m.firmware_version.clone();
            }
            if let Some(n) = &f.node_info {
                // The own node always counts; peers only up to the cap.
                if nodes.len() < MAX_NODES || me == Some(n.num) {
                    let u = n.user.clone().unwrap_or_default();
                    nodes.push(KnownNode {
                        num: NodeId(n.num),
                        long_name: truncate_bytes(&u.long_name, NAME_BYTES).to_string(),
                        short_name: truncate_bytes(&u.short_name, NAME_BYTES).to_string(),
                    });
                }
            }
            if f.config_complete_id == nonce {
                break;
            }
        }
        let me = me.ok_or_else(|| TransportError::Protocol("no my_info in config".into()))?;
        let own = nodes.iter().find(|n| n.num.0 == me).cloned();
        nodes.retain(|n| n.num.0 != me);
        Ok(NodeInfo {
            num: NodeId(me),
            long_name: own
                .as_ref()
                .map(|n| n.long_name.clone())
                .unwrap_or_default(),
            short_name: own.map(|n| n.short_name).unwrap_or_default(),
            firmware,
            nodes,
        })
    }

    async fn recv(&self) -> Result<Option<Inbound>, TransportError> {
        Ok(self.get().await?.map(inbound))
    }

    async fn send_text(&self, to: NodeId, text: &str) -> Result<u32, TransportError> {
        let id = self.id();
        let packet = MeshPacket {
            to: to.0,
            id,
            want_ack: true,
            decoded: Some(proto::Data {
                portnum: proto::TEXT_MESSAGE_APP,
                payload: text.as_bytes().to_vec(),
                request_id: 0,
            }),
            ..Default::default()
        };
        self.put(&ToRadio {
            packet: Some(packet),
            ..Default::default()
        })
        .await?;
        Ok(id)
    }
}
