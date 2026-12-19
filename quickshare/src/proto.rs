//! The Quick Share messages we use, written by hand from the Apache-2.0 definitions in
//! google/nearby (offline_wire_formats.proto, wire_format.proto) and google/ukey2 (ukey.proto,
//! securemessage.proto, securegcm.proto, device_to_device_messages.proto). Unused fields are left
//! out; prost skips them. Enums are plain `i32`, as an unknown value must not be an error.

use bytes::Bytes;

// ---- UKEY2 key exchange ----

pub mod ukey_type {
    pub const ALERT: i32 = 1;
    pub const CLIENT_INIT: i32 = 2;
    pub const SERVER_INIT: i32 = 3;
    pub const CLIENT_FINISH: i32 = 4;
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ukey2Message {
    #[prost(int32, optional, tag = "1")]
    pub message_type: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub message_data: Option<Vec<u8>>,
}

pub mod alert {
    pub const BAD_MESSAGE: i32 = 1;
    pub const BAD_MESSAGE_TYPE: i32 = 2;
    pub const BAD_MESSAGE_DATA: i32 = 4;
    pub const BAD_VERSION: i32 = 100;
    pub const BAD_RANDOM: i32 = 101;
    pub const BAD_HANDSHAKE_CIPHER: i32 = 102;
    pub const BAD_NEXT_PROTOCOL: i32 = 103;
    pub const BAD_PUBLIC_KEY: i32 = 104;
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ukey2Alert {
    #[prost(int32, optional, tag = "1")]
    pub alert_type: Option<i32>,
}

pub const CIPHER_P256_SHA512: i32 = 100;

#[derive(Clone, PartialEq, prost::Message)]
pub struct CipherCommitment {
    #[prost(int32, optional, tag = "1")]
    pub handshake_cipher: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub commitment: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ukey2ClientInit {
    #[prost(int32, optional, tag = "1")]
    pub version: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub random: Option<Vec<u8>>,
    #[prost(message, repeated, tag = "3")]
    pub cipher_commitments: Vec<CipherCommitment>,
    #[prost(string, optional, tag = "4")]
    pub next_protocol: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ukey2ServerInit {
    #[prost(int32, optional, tag = "1")]
    pub version: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub random: Option<Vec<u8>>,
    #[prost(int32, optional, tag = "3")]
    pub handshake_cipher: Option<i32>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub public_key: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ukey2ClientFinished {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub public_key: Option<Vec<u8>>,
}

pub const KEY_EC_P256: i32 = 1;

#[derive(Clone, PartialEq, prost::Message)]
pub struct EcP256PublicKey {
    #[prost(bytes = "vec", required, tag = "1")]
    pub x: Vec<u8>,
    #[prost(bytes = "vec", required, tag = "2")]
    pub y: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct GenericPublicKey {
    #[prost(int32, required, tag = "1")]
    pub key_type: i32,
    #[prost(message, optional, tag = "2")]
    pub ec_p256: Option<EcP256PublicKey>,
}

// ---- SecureMessage encryption ----

pub const SIG_HMAC_SHA256: i32 = 1;
pub const ENC_AES_256_CBC: i32 = 2;
pub const GCM_DEVICE_TO_DEVICE_MESSAGE: i32 = 13;

#[derive(Clone, PartialEq, prost::Message)]
pub struct SecureMessage {
    #[prost(bytes = "bytes", required, tag = "1")]
    pub header_and_body: Bytes,
    #[prost(bytes = "bytes", required, tag = "2")]
    pub signature: Bytes,
}

#[derive(Clone, PartialEq, prost::Message)]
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

#[derive(Clone, PartialEq, prost::Message)]
pub struct HeaderAndBody {
    #[prost(message, required, tag = "1")]
    pub header: Header,
    #[prost(bytes = "bytes", required, tag = "2")]
    pub body: Bytes,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct GcmMetadata {
    #[prost(int32, required, tag = "1")]
    pub message_type: i32,
    #[prost(int32, optional, tag = "2")]
    pub version: Option<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct DeviceToDeviceMessage {
    #[prost(bytes = "bytes", optional, tag = "1")]
    pub message: Option<Bytes>,
    #[prost(int32, optional, tag = "2")]
    pub sequence_number: Option<i32>,
}

// ---- Nearby Connections ----

pub const VERSION_V1: i32 = 1;

pub mod frame {
    pub const CONNECTION_REQUEST: i32 = 1;
    pub const CONNECTION_RESPONSE: i32 = 2;
    pub const PAYLOAD_TRANSFER: i32 = 3;
    pub const UPGRADE: i32 = 4;
    pub const KEEP_ALIVE: i32 = 5;
    pub const DISCONNECTION: i32 = 6;
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct OfflineFrame {
    #[prost(int32, optional, tag = "1")]
    pub version: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub v1: Option<OfflineV1>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct OfflineV1 {
    #[prost(int32, optional, tag = "1")]
    pub frame_type: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub connection_request: Option<ConnectionRequest>,
    #[prost(message, optional, tag = "3")]
    pub connection_response: Option<ConnectionResponse>,
    #[prost(message, optional, tag = "4")]
    pub payload_transfer: Option<PayloadTransfer>,
    #[prost(message, optional, tag = "5")]
    pub upgrade: Option<Upgrade>,
    #[prost(message, optional, tag = "6")]
    pub keep_alive: Option<KeepAlive>,
    #[prost(message, optional, tag = "7")]
    pub disconnection: Option<Disconnection>,
}

impl OfflineFrame {
    pub fn with(frame_type: i32, fill: impl FnOnce(&mut OfflineV1)) -> Self {
        let mut v1 = OfflineV1 { frame_type: Some(frame_type), ..Default::default() };
        fill(&mut v1);
        Self { version: Some(VERSION_V1), v1: Some(v1) }
    }

    pub fn upgrade(self) -> Option<Upgrade> {
        self.v1.filter(|v| v.frame_type == Some(frame::UPGRADE)).and_then(|v| v.upgrade)
    }

    pub fn upgrade_event(&self) -> Option<i32> {
        self.v1.as_ref().filter(|v| v.frame_type == Some(frame::UPGRADE))?.upgrade.as_ref()?.event
    }
}

pub mod medium {
    pub const WIFI_HOTSPOT: i32 = 3;
    pub const BLE: i32 = 4;
    pub const WIFI_LAN: i32 = 5;
    pub const WIFI_DIRECT: i32 = 8;
    pub const BLE_L2CAP: i32 = 10;
}

pub const DIRECT_WITH_PASSWORD: i32 = 1;

#[derive(Clone, PartialEq, prost::Message)]
pub struct MediumMetadata {
    #[prost(bool, optional, tag = "1")]
    pub supports_5_ghz: Option<bool>,
    #[prost(message, optional, tag = "7")]
    pub channels: Option<Channels>,
    /// Where the device can join a Wi-Fi Direct group.
    #[prost(message, optional, tag = "8")]
    pub direct_channels: Option<Channels>,
    /// Where it can join a hotspot.
    #[prost(message, optional, tag = "11")]
    pub hotspot_channels: Option<Channels>,
    #[prost(message, optional, tag = "12")]
    pub role: Option<MediumRole>,
    #[prost(int32, repeated, tag = "13")]
    pub direct_types: Vec<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Channels {
    /// Frequencies in MHz.
    #[prost(int32, repeated, tag = "1")]
    pub channels: Vec<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct MediumRole {
    #[prost(bool, optional, tag = "1")]
    pub direct_owner: Option<bool>,
    #[prost(bool, optional, tag = "2")]
    pub direct_client: Option<bool>,
    #[prost(bool, optional, tag = "3")]
    pub hotspot_host: Option<bool>,
    #[prost(bool, optional, tag = "4")]
    pub hotspot_client: Option<bool>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ConnectionRequest {
    #[prost(string, optional, tag = "1")]
    pub endpoint_id: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub endpoint_name: Option<String>,
    #[prost(int32, repeated, packed = "false", tag = "5")]
    pub mediums: Vec<i32>,
    #[prost(bytes = "vec", optional, tag = "6")]
    pub endpoint_info: Option<Vec<u8>>,
    #[prost(message, optional, tag = "7")]
    pub medium_metadata: Option<MediumMetadata>,
    #[prost(int32, optional, tag = "8")]
    pub keep_alive_interval_millis: Option<i32>,
    #[prost(int32, optional, tag = "9")]
    pub keep_alive_timeout_millis: Option<i32>,
}

pub const RESPONSE_ACCEPT: i32 = 1;

#[derive(Clone, PartialEq, prost::Message)]
pub struct ConnectionResponse {
    #[prost(int32, optional, tag = "1")]
    pub status: Option<i32>,
    #[prost(int32, optional, tag = "3")]
    pub response: Option<i32>,
    #[prost(message, optional, tag = "4")]
    pub os_info: Option<OsInfo>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct OsInfo {
    #[prost(int32, optional, tag = "1")]
    pub os_type: Option<i32>,
}

pub const PACKET_DATA: i32 = 1;
pub const PACKET_CONTROL: i32 = 2;
pub const PAYLOAD_BYTES: i32 = 1;
pub const PAYLOAD_FILE: i32 = 2;
pub const LAST_CHUNK: i32 = 1;
pub const CONTROL_ERROR: i32 = 1;
pub const CONTROL_CANCELED: i32 = 2;

#[derive(Clone, PartialEq, prost::Message)]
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

#[derive(Clone, PartialEq, prost::Message)]
pub struct PayloadHeader {
    #[prost(int64, optional, tag = "1")]
    pub id: Option<i64>,
    #[prost(int32, optional, tag = "2")]
    pub payload_type: Option<i32>,
    #[prost(int64, optional, tag = "3")]
    pub total_size: Option<i64>,
    #[prost(bool, optional, tag = "4")]
    pub is_sensitive: Option<bool>,
    #[prost(string, optional, tag = "5")]
    pub file_name: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PayloadChunk {
    #[prost(int32, optional, tag = "1")]
    pub flags: Option<i32>,
    #[prost(int64, optional, tag = "2")]
    pub offset: Option<i64>,
    #[prost(bytes = "bytes", optional, tag = "3")]
    pub body: Option<Bytes>,
    #[prost(int32, optional, tag = "4")]
    pub index: Option<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PayloadControl {
    #[prost(int32, optional, tag = "1")]
    pub event: Option<i32>,
    #[prost(int64, optional, tag = "2")]
    pub offset: Option<i64>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct KeepAlive {
    #[prost(bool, optional, tag = "1")]
    pub ack: Option<bool>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Disconnection {}

// ---- changing networks during a connection ----

pub mod upgrade {
    pub const PATH_AVAILABLE: i32 = 1;
    pub const LAST_WRITE: i32 = 2;
    pub const SAFE_TO_CLOSE: i32 = 3;
    pub const CLIENT_INTRODUCTION: i32 = 4;
    pub const FAILURE: i32 = 5;
    pub const CLIENT_INTRODUCTION_ACK: i32 = 6;
    /// Asks the sending device to make the network, which the receiving one usually does.
    pub const PATH_REQUEST: i32 = 7;
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Empty {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Upgrade {
    #[prost(int32, optional, tag = "1")]
    pub event: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub path: Option<UpgradePath>,
    #[prost(message, optional, tag = "3")]
    pub introduction: Option<ClientIntroduction>,
    #[prost(message, optional, tag = "4")]
    pub ack: Option<Empty>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct UpgradePath {
    #[prost(int32, optional, tag = "1")]
    pub medium: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub hotspot: Option<WifiHotspot>,
    #[prost(message, optional, tag = "6")]
    pub direct: Option<WifiDirect>,
    /// The new connection isn't encrypted again: the network has a password of its own.
    #[prost(bool, optional, tag = "7")]
    pub unencrypted: Option<bool>,
    #[prost(bool, optional, tag = "9")]
    pub supports_ack: Option<bool>,
    /// Accompanies `PATH_REQUEST`.
    #[prost(message, optional, tag = "10")]
    pub request: Option<PathRequest>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PathRequest {
    /// What the receiving device can join.
    #[prost(int32, repeated, tag = "1")]
    pub mediums: Vec<i32>,
    #[prost(message, optional, tag = "2")]
    pub metadata: Option<MediumMetadata>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ServiceAddress {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub ip: Option<Vec<u8>>,
    #[prost(int32, optional, tag = "2")]
    pub port: Option<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WifiHotspot {
    #[prost(string, optional, tag = "1")]
    pub ssid: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub password: Option<String>,
    #[prost(int32, optional, tag = "3")]
    pub port: Option<i32>,
    #[prost(string, optional, tag = "4")]
    pub gateway: Option<String>,
    #[prost(int32, optional, tag = "5")]
    pub frequency: Option<i32>,
    #[prost(message, repeated, tag = "6")]
    pub addresses: Vec<ServiceAddress>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WifiDirect {
    #[prost(string, optional, tag = "1")]
    pub ssid: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub password: Option<String>,
    #[prost(int32, optional, tag = "3")]
    pub port: Option<i32>,
    #[prost(int32, optional, tag = "4")]
    pub frequency: Option<i32>,
    #[prost(string, optional, tag = "5")]
    pub gateway: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ClientIntroduction {
    #[prost(string, optional, tag = "1")]
    pub endpoint_id: Option<String>,
    /// Agrees to what the offer said.
    #[prost(bool, optional, tag = "2")]
    pub unencrypted: Option<bool>,
}

// ---- control messages inside a Bluetooth channel (ble_frames.proto) ----

pub mod control {
    pub const INTRODUCTION: i32 = 1;
    pub const ACK: i32 = 3;
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SocketControl {
    #[prost(int32, optional, tag = "1")]
    pub kind: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub introduction: Option<SocketIntroduction>,
    #[prost(message, optional, tag = "4")]
    pub ack: Option<SocketAck>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SocketIntroduction {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub service: Option<Vec<u8>>,
    #[prost(int32, optional, tag = "2")]
    pub version: Option<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SocketAck {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub service: Option<Vec<u8>>,
    #[prost(int32, optional, tag = "2")]
    pub size: Option<i32>,
}

// ---- Quick Share, carried inside bytes payloads ----

pub mod share {
    pub const INTRODUCTION: i32 = 1;
    pub const RESPONSE: i32 = 2;
    pub const PAIRED_KEY_ENCRYPTION: i32 = 3;
    pub const PAIRED_KEY_RESULT: i32 = 4;
    pub const CANCEL: i32 = 6;

    pub const STATUS_ACCEPT: i32 = 1;
    pub const STATUS_REJECT: i32 = 2;
    pub const STATUS_NOT_ENOUGH_SPACE: i32 = 3;
    pub const STATUS_UNSUPPORTED: i32 = 4;
    pub const STATUS_TIMED_OUT: i32 = 5;

    pub const PAIRED_KEY_UNABLE: i32 = 3;

    pub const FILE_UNKNOWN: i32 = 0;
    pub const FILE_IMAGE: i32 = 1;
    pub const FILE_VIDEO: i32 = 2;
    pub const FILE_ANDROID_APP: i32 = 3;
    pub const FILE_AUDIO: i32 = 4;
    pub const FILE_DOCUMENT: i32 = 5;

    pub const TEXT_PLAIN: i32 = 1;
    pub const TEXT_LINK: i32 = 2;
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ShareFrame {
    #[prost(int32, optional, tag = "1")]
    pub version: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub v1: Option<ShareV1>,
}

impl ShareFrame {
    pub fn with(frame_type: i32, fill: impl FnOnce(&mut ShareV1)) -> Self {
        let mut v1 = ShareV1 { frame_type: Some(frame_type), ..Default::default() };
        fill(&mut v1);
        Self { version: Some(VERSION_V1), v1: Some(v1) }
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ShareV1 {
    #[prost(int32, optional, tag = "1")]
    pub frame_type: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub introduction: Option<Introduction>,
    #[prost(message, optional, tag = "3")]
    pub connection_response: Option<ShareResponse>,
    #[prost(message, optional, tag = "4")]
    pub paired_key_encryption: Option<PairedKeyEncryption>,
    #[prost(message, optional, tag = "5")]
    pub paired_key_result: Option<PairedKeyResult>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Introduction {
    #[prost(message, repeated, tag = "1")]
    pub files: Vec<FileMetadata>,
    #[prost(message, repeated, tag = "2")]
    pub texts: Vec<TextMetadata>,
    #[prost(message, repeated, tag = "4")]
    pub wifi: Vec<OtherMetadata>,
    #[prost(message, repeated, tag = "5")]
    pub apps: Vec<OtherMetadata>,
    /// More introductions follow before the list is complete.
    #[prost(bool, optional, tag = "12")]
    pub expect_more: Option<bool>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct FileMetadata {
    #[prost(string, optional, tag = "1")]
    pub name: Option<String>,
    #[prost(int32, optional, tag = "2")]
    pub file_type: Option<i32>,
    #[prost(int64, optional, tag = "3")]
    pub payload_id: Option<i64>,
    #[prost(int64, optional, tag = "4")]
    pub size: Option<i64>,
    #[prost(string, optional, tag = "5")]
    pub mime_type: Option<String>,
    #[prost(int64, optional, tag = "6")]
    pub id: Option<i64>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TextMetadata {
    #[prost(string, optional, tag = "2")]
    pub title: Option<String>,
    #[prost(int32, optional, tag = "3")]
    pub text_type: Option<i32>,
    /// The payload with the text, of the kind `PAYLOAD_BYTES`.
    #[prost(int64, optional, tag = "4")]
    pub payload_id: Option<i64>,
    #[prost(int64, optional, tag = "5")]
    pub size: Option<i64>,
    #[prost(int64, optional, tag = "6")]
    pub id: Option<i64>,
}

/// Wi-Fi passwords and apps: counted only, as they aren't supported.
#[derive(Clone, PartialEq, prost::Message)]
pub struct OtherMetadata {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ShareResponse {
    #[prost(int32, optional, tag = "1")]
    pub status: Option<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PairedKeyEncryption {
    #[prost(bytes = "vec", optional, tag = "1")]
    pub signed_data: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub secret_id_hash: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "4")]
    pub qr_code_handshake_data: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PairedKeyResult {
    #[prost(int32, optional, tag = "1")]
    pub status: Option<i32>,
}
