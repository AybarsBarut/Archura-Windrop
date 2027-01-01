// SPDX-License-Identifier: GPL-2.0-only
//! The Quick Share messages this worker reads and writes, with the field numbers
//! of google/nearby: `ukey.proto`, `securemessage.proto`, `securegcm.proto`,
//! `offline_wire_formats.proto` (transport) and `wire_format.proto` (sharing).
//!
//! Text that a phone chooses is declared as `bytes`: the wire format is the same
//! and one badly encoded name must not make the whole frame unreadable.

/// UKEY2 handshake and the encrypted envelope around every later frame.
pub mod secure {
    use prost::Message;

    pub const CLIENT_INIT: i32 = 2;
    pub const SERVER_INIT: i32 = 3;
    pub const CLIENT_FINISH: i32 = 4;
    pub const P256_SHA512: i32 = 100;
    pub const EC_P256: i32 = 1;
    pub const HMAC_SHA256: i32 = 1;
    pub const AES_256_CBC: i32 = 2;
    /// `securegcm.Type.DEVICE_TO_DEVICE_MESSAGE`.
    pub const DEVICE_TO_DEVICE_MESSAGE: i32 = 13;

    #[derive(Clone, PartialEq, Message)]
    pub struct Ukey2Message {
        #[prost(int32, optional, tag = "1")]
        pub message_type: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub message_data: Option<Vec<u8>>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct CipherCommitment {
        #[prost(int32, optional, tag = "1")]
        pub handshake_cipher: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub commitment: Option<Vec<u8>>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct ClientInit {
        #[prost(int32, optional, tag = "1")]
        pub version: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub random: Option<Vec<u8>>,
        #[prost(message, repeated, tag = "3")]
        pub cipher_commitments: Vec<CipherCommitment>,
        #[prost(string, optional, tag = "4")]
        pub next_protocol: Option<String>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct ServerInit {
        #[prost(int32, optional, tag = "1")]
        pub version: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub random: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "3")]
        pub handshake_cipher: Option<i32>,
        #[prost(bytes = "vec", optional, tag = "4")]
        pub public_key: Option<Vec<u8>>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct ClientFinished {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub public_key: Option<Vec<u8>>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct EcP256PublicKey {
        #[prost(bytes = "vec", required, tag = "1")]
        pub x: Vec<u8>,
        #[prost(bytes = "vec", required, tag = "2")]
        pub y: Vec<u8>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct GenericPublicKey {
        #[prost(int32, required, tag = "1")]
        pub kind: i32,
        #[prost(message, optional, tag = "2")]
        pub ec_p256: Option<EcP256PublicKey>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct SecureMessage {
        #[prost(bytes = "vec", required, tag = "1")]
        pub header_and_body: Vec<u8>,
        #[prost(bytes = "vec", required, tag = "2")]
        pub signature: Vec<u8>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct Header {
        #[prost(int32, required, tag = "1")]
        pub signature_scheme: i32,
        #[prost(int32, required, tag = "2")]
        pub encryption_scheme: i32,
        #[prost(bytes = "vec", optional, tag = "5")]
        pub iv: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "6")]
        pub public_metadata: Option<Vec<u8>>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct HeaderAndBody {
        #[prost(message, required, tag = "1")]
        pub header: Header,
        #[prost(bytes = "vec", required, tag = "2")]
        pub body: Vec<u8>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct GcmMetadata {
        #[prost(int32, required, tag = "1")]
        pub kind: i32,
        #[prost(int32, optional, tag = "2")]
        pub version: Option<i32>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct DeviceToDeviceMessage {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub message: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "2")]
        pub sequence_number: Option<i32>,
    }
}

/// Sharing frames (`wire_format.proto`), carried inside BYTES payloads.
pub mod sharing {
    use prost::Message;

    pub const INTRODUCTION: i32 = 1;
    pub const RESPONSE: i32 = 2;
    pub const PAIRED_KEY_ENCRYPTION: i32 = 3;
    pub const PAIRED_KEY_RESULT: i32 = 4;
    pub const CANCEL: i32 = 6;

    pub const ACCEPT: i32 = 1;
    pub const REJECT: i32 = 2;
    /// `PairedKeyResultFrame.Status.UNABLE`: no contact certificates on this PC.
    pub const UNABLE: i32 = 3;
    pub const TEXT: i32 = 1;
    pub const URL: i32 = 2;

    #[derive(Clone, PartialEq, Message)]
    pub struct Frame {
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
        pub introduction: Option<Introduction>,
        #[prost(message, optional, tag = "3")]
        pub connection_response: Option<ConnectionResponse>,
        #[prost(message, optional, tag = "4")]
        pub paired_key_encryption: Option<PairedKeyEncryption>,
        #[prost(message, optional, tag = "5")]
        pub paired_key_result: Option<PairedKeyResult>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct Introduction {
        #[prost(message, repeated, tag = "1")]
        pub files: Vec<FileMetadata>,
        #[prost(message, repeated, tag = "2")]
        pub texts: Vec<TextMetadata>,
        #[prost(bool, optional, tag = "6")]
        pub start_transfer: Option<bool>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct FileMetadata {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub name: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "2")]
        pub kind: Option<i32>,
        #[prost(int64, optional, tag = "3")]
        pub payload_id: Option<i64>,
        #[prost(int64, optional, tag = "4")]
        pub size: Option<i64>,
        #[prost(string, optional, tag = "5")]
        pub mime_type: Option<String>,
        #[prost(int64, optional, tag = "6")]
        pub id: Option<i64>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct TextMetadata {
        #[prost(bytes = "vec", optional, tag = "2")]
        pub title: Option<Vec<u8>>,
        #[prost(int32, optional, tag = "3")]
        pub kind: Option<i32>,
        #[prost(int64, optional, tag = "4")]
        pub payload_id: Option<i64>,
        #[prost(int64, optional, tag = "5")]
        pub size: Option<i64>,
        #[prost(int64, optional, tag = "6")]
        pub id: Option<i64>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct ConnectionResponse {
        #[prost(int32, optional, tag = "1")]
        pub status: Option<i32>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct PairedKeyEncryption {
        #[prost(bytes = "vec", optional, tag = "1")]
        pub signed_data: Option<Vec<u8>>,
        #[prost(bytes = "vec", optional, tag = "2")]
        pub secret_id_hash: Option<Vec<u8>>,
    }
    #[derive(Clone, PartialEq, Message)]
    pub struct PairedKeyResult {
        #[prost(int32, optional, tag = "1")]
        pub status: Option<i32>,
    }

    pub fn wire(v1: V1Frame) -> Vec<u8> {
        Frame {
            version: Some(1),
            v1: Some(v1),
        }
        .encode_to_vec()
    }
    pub fn parse(raw: &[u8]) -> Option<V1Frame> {
        Frame::decode(raw).ok()?.v1
    }
}
