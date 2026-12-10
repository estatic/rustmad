//! The few Meshtastic protobuf messages the BBS needs, written by hand with `prost`.
//! Field numbers follow the Meshtastic wire protocol (`meshtastic/protobufs`, `mesh.proto`).
//! Unknown fields are skipped on decode, so newer firmware stays readable.

use prost::Message;

/// `PortNum.TEXT_MESSAGE_APP`.
pub const TEXT_MESSAGE_APP: i32 = 1;
/// `PortNum.ROUTING_APP` (acks and delivery errors).
pub const ROUTING_APP: i32 = 5;

#[derive(Clone, PartialEq, Message)]
pub struct ToRadio {
    #[prost(message, optional, tag = "1")]
    pub packet: Option<MeshPacket>,
    #[prost(uint32, tag = "3")]
    pub want_config_id: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct FromRadio {
    #[prost(uint32, tag = "1")]
    pub id: u32,
    #[prost(message, optional, tag = "2")]
    pub packet: Option<MeshPacket>,
    #[prost(message, optional, tag = "3")]
    pub my_info: Option<MyNodeInfo>,
    #[prost(message, optional, tag = "4")]
    pub node_info: Option<NodeInfo>,
    #[prost(uint32, tag = "7")]
    pub config_complete_id: u32,
    #[prost(message, optional, tag = "13")]
    pub metadata: Option<DeviceMetadata>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MeshPacket {
    #[prost(fixed32, tag = "1")]
    pub from: u32,
    #[prost(fixed32, tag = "2")]
    pub to: u32,
    #[prost(uint32, tag = "3")]
    pub channel: u32,
    #[prost(message, optional, tag = "4")]
    pub decoded: Option<Data>,
    #[prost(fixed32, tag = "6")]
    pub id: u32,
    #[prost(bool, tag = "10")]
    pub want_ack: bool,
    /// Sender's public key of a PKI direct message (set by the node on receive).
    #[prost(bytes = "vec", tag = "16")]
    pub public_key: Vec<u8>,
    /// The packet came PKI-encrypted to this node: the sender holds the key of `from`.
    #[prost(bool, tag = "17")]
    pub pki_encrypted: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct Data {
    #[prost(int32, tag = "1")]
    pub portnum: i32,
    #[prost(bytes = "vec", tag = "2")]
    pub payload: Vec<u8>,
    #[prost(fixed32, tag = "6")]
    pub request_id: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct MyNodeInfo {
    #[prost(uint32, tag = "1")]
    pub my_node_num: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct NodeInfo {
    #[prost(uint32, tag = "1")]
    pub num: u32,
    #[prost(message, optional, tag = "2")]
    pub user: Option<User>,
}

#[derive(Clone, PartialEq, Message)]
pub struct User {
    #[prost(string, tag = "2")]
    pub long_name: String,
    #[prost(string, tag = "3")]
    pub short_name: String,
}

/// `Routing`: only `error_reason` (a oneof member, so its presence is kept).
#[derive(Clone, PartialEq, Message)]
pub struct Routing {
    #[prost(int32, optional, tag = "3")]
    pub error_reason: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct DeviceMetadata {
    #[prost(string, tag = "1")]
    pub firmware_version: String,
}
