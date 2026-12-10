//! What every link to the node shares: the config dump on connect, the decoding of
//! inbound packets, text packets with `want_ack`. A link only moves `ToRadio` and
//! `FromRadio` messages (HTTP calls, serial frames).

use super::{Inbound, InboundText, KnownNode, NodeInfo, TransportError};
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

/// Moves one message to or from the node.
#[async_trait::async_trait]
pub(crate) trait FrameLink: Send + Sync {
    async fn put(&self, msg: &ToRadio) -> Result<(), TransportError>;
    /// One message; `None` — nothing waiting now.
    async fn get(&self) -> Result<Option<FromRadio>, TransportError>;
}

pub(crate) fn io(e: impl std::fmt::Display) -> TransportError {
    TransportError::Io(e.to_string())
}

/// Packet ids: never 0, a start value that differs between runs.
pub(crate) struct Ids(AtomicU32);

impl Ids {
    pub(crate) fn new() -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Ids(AtomicU32::new(
            (t.subsec_nanos() ^ (t.as_secs() as u32).rotate_left(16)) | 1,
        ))
    }

    pub(crate) fn next(&self) -> u32 {
        loop {
            let id = self.0.fetch_add(1, Ordering::Relaxed);
            if id != 0 {
                return id;
            }
        }
    }
}

/// Asks for the config dump (`want_config_id = nonce`) and reads who the node is.
pub(crate) async fn connect(l: &impl FrameLink, nonce: u32) -> Result<NodeInfo, TransportError> {
    l.put(&ToRadio {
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
        let Some(f) = l.get().await? else {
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

pub(crate) fn inbound(f: FromRadio) -> Inbound {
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

/// A direct text message with `want_ack`; returns the packet id.
pub(crate) async fn send_text(
    l: &impl FrameLink,
    id: u32,
    to: NodeId,
    text: &str,
) -> Result<u32, TransportError> {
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
    l.put(&ToRadio {
        packet: Some(packet),
        ..Default::default()
    })
    .await?;
    Ok(id)
}
