// SPDX-License-Identifier: GPL-2.0-only
//! Nearby Connections transport frames (`offline_wire_formats.proto`).
use prost::Message;

pub const CONNECTION_REQUEST: i32 = 1;
pub const CONNECTION_RESPONSE: i32 = 2;
pub const PAYLOAD_TRANSFER: i32 = 3;
pub const BANDWIDTH_UPGRADE: i32 = 4;
pub const KEEP_ALIVE: i32 = 5;
pub const DISCONNECTION: i32 = 6;

pub const BLUETOOTH: i32 = 2;
pub const WIFI_HOTSPOT: i32 = 3;
pub const WIFI_LAN: i32 = 5;

pub const ACCEPT: i32 = 1;
pub const REJECT: i32 = 2;
pub const WINDOWS: i32 = 3;

pub const DATA: i32 = 1;
pub const CONTROL: i32 = 2;
pub const BYTES: i32 = 1;
pub const FILE: i32 = 2;
pub const LAST_CHUNK: i32 = 1;
pub const PAYLOAD_ERROR: i32 = 1;
pub const PAYLOAD_CANCELED: i32 = 2;
pub const PAYLOAD_RECEIVED_ACK: i32 = 3;

pub const UPGRADE_PATH_AVAILABLE: i32 = 1;
pub const LAST_WRITE: i32 = 2;
pub const SAFE_TO_CLOSE: i32 = 3;
pub const CLIENT_INTRODUCTION: i32 = 4;
pub const UPGRADE_FAILURE: i32 = 5;
pub const CLIENT_INTRODUCTION_ACK: i32 = 6;
pub const UPGRADE_PATH_REQUEST: i32 = 7;

#[derive(Clone, PartialEq, Message)]
pub struct OfflineFrame {
    #[prost(int32, optional, tag = "1")]
    pub version: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub v1: Option<V1Frame>,
}
#[derive(Clone, PartialEq, Message)]
pub struct V1Frame {
    #[prost(int32, optional, tag = "1")]
    pub kind: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub connection_request: Option<ConnectionRequest>,
    #[prost(message, optional, tag = "3")]
    pub connection_response: Option<ConnectionResponse>,
    #[prost(message, optional, tag = "4")]
    pub payload_transfer: Option<PayloadTransfer>,
    #[prost(message, optional, tag = "5")]
    pub bandwidth_upgrade: Option<BandwidthUpgrade>,
    #[prost(message, optional, tag = "6")]
    pub keep_alive: Option<KeepAlive>,
    #[prost(message, optional, tag = "7")]
    pub disconnection: Option<Disconnection>,
}
#[derive(Clone, PartialEq, Message)]
pub struct ConnectionRequest {
    #[prost(string, optional, tag = "1")]
    pub endpoint_id: Option<String>,
    /// UTF-8 of the endpoint info read as Latin-1, as the phones send it.
    #[prost(bytes = "vec", optional, tag = "2")]
    pub endpoint_name: Option<Vec<u8>>,
    #[prost(int32, repeated, packed = "false", tag = "5")]
    pub mediums: Vec<i32>,
    #[prost(bytes = "vec", optional, tag = "6")]
    pub endpoint_info: Option<Vec<u8>>,
}
#[derive(Clone, PartialEq, Message)]
pub struct OsInfo {
    #[prost(int32, optional, tag = "1")]
    pub kind: Option<i32>,
}
#[derive(Clone, PartialEq, Message)]
pub struct ConnectionResponse {
    #[prost(int32, optional, tag = "1")]
    pub status: Option<i32>,
    #[prost(int32, optional, tag = "3")]
    pub response: Option<i32>,
    #[prost(message, optional, tag = "4")]
    pub os_info: Option<OsInfo>,
}
#[derive(Clone, PartialEq, Message)]
pub struct PayloadTransfer {
    #[prost(int32, optional, tag = "1")]
    pub packet_type: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub header: Option<PayloadHeader>,
    #[prost(message, optional, tag = "3")]
    pub chunk: Option<PayloadChunk>,
    #[prost(message, optional, tag = "4")]
    pub control: Option<PayloadControl>,
}
#[derive(Clone, PartialEq, Message)]
pub struct PayloadHeader {
    #[prost(int64, optional, tag = "1")]
    pub id: Option<i64>,
    #[prost(int32, optional, tag = "2")]
    pub kind: Option<i32>,
    #[prost(int64, optional, tag = "3")]
    pub total_size: Option<i64>,
    #[prost(bool, optional, tag = "4")]
    pub is_sensitive: Option<bool>,
    #[prost(bytes = "vec", optional, tag = "5")]
    pub file_name: Option<Vec<u8>>,
}
#[derive(Clone, PartialEq, Message)]
pub struct PayloadChunk {
    #[prost(int32, optional, tag = "1")]
    pub flags: Option<i32>,
    #[prost(int64, optional, tag = "2")]
    pub offset: Option<i64>,
    #[prost(bytes = "vec", optional, tag = "3")]
    pub body: Option<Vec<u8>>,
}
#[derive(Clone, PartialEq, Message)]
pub struct PayloadControl {
    #[prost(int32, optional, tag = "1")]
    pub event: Option<i32>,
    #[prost(int64, optional, tag = "2")]
    pub offset: Option<i64>,
}
#[derive(Clone, PartialEq, Message)]
pub struct KeepAlive {
    #[prost(bool, optional, tag = "1")]
    pub ack: Option<bool>,
    #[prost(uint32, optional, tag = "2")]
    pub seq_num: Option<u32>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Disconnection {
    #[prost(bool, optional, tag = "1")]
    pub request_safe_to_disconnect: Option<bool>,
    #[prost(bool, optional, tag = "2")]
    pub ack_safe_to_disconnect: Option<bool>,
}
#[derive(Clone, PartialEq, Message)]
pub struct ServiceAddress {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub ip_address: Option<Vec<u8>>,
    #[prost(int32, optional, tag = "2")]
    pub port: Option<i32>,
}
#[derive(Clone, PartialEq, Message)]
pub struct WifiLanSocket {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub ip_address: Option<Vec<u8>>,
    #[prost(int32, optional, tag = "2")]
    pub wifi_port: Option<i32>,
    #[prost(message, repeated, tag = "3")]
    pub address_candidates: Vec<ServiceAddress>,
}
#[derive(Clone, PartialEq, Message)]
pub struct UpgradePathRequest {
    #[prost(int32, repeated, tag = "1")]
    pub mediums: Vec<i32>,
}
#[derive(Clone, PartialEq, Message)]
pub struct UpgradePathInfo {
    #[prost(int32, optional, tag = "1")]
    pub medium: Option<i32>,
    #[prost(message, optional, tag = "3")]
    pub wifi_lan_socket: Option<WifiLanSocket>,
    #[prost(bool, optional, tag = "7")]
    pub supports_disabling_encryption: Option<bool>,
    #[prost(bool, optional, tag = "9")]
    pub supports_client_introduction_ack: Option<bool>,
    #[prost(message, optional, tag = "10")]
    pub upgrade_path_request: Option<UpgradePathRequest>,
}
#[derive(Clone, PartialEq, Message)]
pub struct ClientIntroduction {
    #[prost(string, optional, tag = "1")]
    pub endpoint_id: Option<String>,
    #[prost(bool, optional, tag = "2")]
    pub supports_disabling_encryption: Option<bool>,
    #[prost(string, optional, tag = "3")]
    pub last_endpoint_id: Option<String>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Empty {}
#[derive(Clone, PartialEq, Message)]
pub struct BandwidthUpgrade {
    #[prost(int32, optional, tag = "1")]
    pub event: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub path: Option<UpgradePathInfo>,
    #[prost(message, optional, tag = "3")]
    pub introduction: Option<ClientIntroduction>,
    #[prost(message, optional, tag = "4")]
    pub introduction_ack: Option<Empty>,
    #[prost(message, optional, tag = "5")]
    pub safe_to_close: Option<Empty>,
}

pub fn wire(v1: V1Frame) -> Vec<u8> {
    OfflineFrame {
        version: Some(1),
        v1: Some(v1),
    }
    .encode_to_vec()
}
pub fn parse(raw: &[u8]) -> Option<V1Frame> {
    OfflineFrame::decode(raw).ok()?.v1
}
