//! The node's HTTP API: `PUT /api/v1/toradio`, `GET /api/v1/fromradio` (one protobuf
//! `FromRadio` per call, empty body — nothing waiting). The API has no password: anyone
//! on the LAN can drive the node; USB serial closes that hole.

use super::node::{self, io, FrameLink, Ids};
use super::{Inbound, NodeInfo, Transport, TransportError};
use crate::proto::{FromRadio, ToRadio};
use crate::settings::NodeId;
use prost::Message;
use std::time::Duration;

/// Largest accepted `FromRadio` (real ones are under 1 KiB).
const MAX_FRAME_BYTES: usize = 64 * 1024;

pub struct HttpTransport {
    base: String,
    http: reqwest::Client,
    ids: Ids,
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
            ids: Ids::new(),
        }
    }
}

#[async_trait::async_trait]
impl FrameLink for HttpTransport {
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

#[async_trait::async_trait]
impl Transport for HttpTransport {
    async fn connect(&self) -> Result<NodeInfo, TransportError> {
        node::connect(self, self.ids.next()).await
    }

    async fn recv(&self) -> Result<Option<Inbound>, TransportError> {
        Ok(self.get().await?.map(node::inbound))
    }

    async fn send_text(&self, to: NodeId, text: &str) -> Result<u32, TransportError> {
        node::send_text(self, self.ids.next(), to, text).await
    }
}
