//! How the component talks to the node: the node's HTTP API or USB serial; Bluetooth
//! may come later behind the same trait.

pub mod frame;
pub mod http;
mod node;
pub mod serial;

use crate::settings::NodeId;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownNode {
    pub num: NodeId,
    pub long_name: String,
    pub short_name: String,
}

/// The home node, read on connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInfo {
    pub num: NodeId,
    pub long_name: String,
    pub short_name: String,
    pub firmware: String,
    /// Nodes the home node knows (for the allow-list picker).
    pub nodes: Vec<KnownNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InboundText {
    pub id: u32,
    pub from: NodeId,
    pub to: NodeId,
    pub channel: u32,
    pub text: String,
    /// PKI direct message: `from` is proven by the sender's key (firmware 2.5+).
    pub pki: bool,
    /// The sender's public key (PKI messages only).
    pub public_key: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inbound {
    Text(InboundText),
    /// Delivery report of our packet `request_id`.
    Ack {
        request_id: u32,
        ok: bool,
    },
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// Network, HTTP status, timeouts.
    Io(String),
    /// The node sent something we cannot read.
    Protocol(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Io(m) => write!(f, "node unreachable: {m}"),
            TransportError::Protocol(m) => write!(f, "node protocol: {m}"),
        }
    }
}

impl std::error::Error for TransportError {}

#[async_trait::async_trait]
pub trait Transport: Send + Sync {
    /// (Re)starts the session with the node and reads who it is.
    async fn connect(&self) -> Result<NodeInfo, TransportError>;
    /// One message from the node; `None` — nothing waiting.
    async fn recv(&self) -> Result<Option<Inbound>, TransportError>;
    /// A direct text message with `want_ack`; returns the packet id.
    async fn send_text(&self, to: NodeId, text: &str) -> Result<u32, TransportError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    Up(NodeInfo),
    Down(String),
}

#[derive(Debug, Clone, Copy)]
pub struct ReaderTiming {
    /// Pause when the node has nothing for us.
    pub idle: Duration,
    /// First pause after a failure; doubles up to `max_backoff`.
    pub first_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for ReaderTiming {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(1),
            first_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
        }
    }
}

/// Reads the node forever: messages go to `tx`, the link state to `status`. A failure
/// marks the link down and reconnects with a growing pause. Ends when `tx` is closed.
pub async fn run_reader(
    t: Arc<dyn Transport>,
    tx: mpsc::Sender<Inbound>,
    status: watch::Sender<LinkStatus>,
    timing: ReaderTiming,
) {
    let mut backoff = timing.first_backoff;
    loop {
        match t.connect().await {
            Ok(info) => {
                backoff = timing.first_backoff;
                status.send_replace(LinkStatus::Up(info));
            }
            Err(e) => {
                status.send_replace(LinkStatus::Down(e.to_string()));
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(timing.max_backoff);
                continue;
            }
        }
        loop {
            match t.recv().await {
                Ok(Some(msg)) => {
                    if tx.send(msg).await.is_err() {
                        return;
                    }
                }
                Ok(None) => tokio::time::sleep(timing.idle).await,
                Err(e) => {
                    status.send_replace(LinkStatus::Down(e.to_string()));
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(timing.max_backoff);
                    break;
                }
            }
        }
    }
}
