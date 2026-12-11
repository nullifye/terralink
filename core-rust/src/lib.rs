//! TerraLink core engine (shared by the Android and macOS apps through UniFFI).

mod audio;
mod crypto;
mod discovery;
mod mesh;
mod node;
mod storage;
mod transport;

pub use audio::{AudioPipeline, FRAME_SAMPLES, SAMPLE_RATE};
pub use node::Node;

use arc_swap::ArcSwapOption;
use std::sync::{Arc, Mutex};

uniffi::include_scaffolding!("terralink");

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TerraLinkError {
    #[error("Node is already running")]
    AlreadyRunning,
    #[error("Node is not running")]
    NotRunning,
    #[error("Network failure")]
    NetworkFailure,
    #[error("Cryptography failure")]
    CryptoFailure,
    #[error("Audio codec failure")]
    AudioCodecFailure,
    #[error("Storage failure")]
    StorageFailure,
    #[error("Peer not found")]
    PeerNotFound,
    #[error("Peer is not directly reachable (voice needs a direct link)")]
    PeerNotDirect,
    #[error("A call is already in progress")]
    CallInProgress,
    #[error("No active call")]
    NoActiveCall,
    #[error("Invalid input")]
    InvalidInput,
}

#[derive(Clone, Debug)]
pub struct NodeConfig {
    pub display_name: String,
    pub storage_dir: String,
    pub listen_port: u16,
    pub beacon_interval_secs: u32,
    pub enable_discovery: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalIdentity {
    pub peer_id: String,
    pub display_name: String,
    pub listen_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerInfo {
    pub peer_id: String,
    pub display_name: String,
    pub ip_address: String,
    pub port: u16,
    pub hop_count: u8,
    pub last_seen_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetInterface {
    pub name: String,
    pub ip_address: String,
    pub prefix_len: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryStatus {
    Pending,
    Sent,
    Delivered,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub message_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub recipient_id: Option<String>,
    pub text: String,
    pub timestamp_epoch: u64,
    pub hops: u8,
    pub is_outgoing: bool,
    pub status: DeliveryStatus,
    /// Present for call-history entries (local only, never sent over the mesh).
    pub call: Option<CallRecord>,
}

/// How a call ended, from this device's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallOutcome {
    /// Connected; `duration_secs` is the talk time.
    Completed,
    /// Declined by the callee (outgoing: they declined; incoming: you declined).
    Declined,
    /// Incoming call that was not answered.
    Missed,
    /// Outgoing call you cancelled before it was answered.
    Cancelled,
    /// Outgoing call that rang out unanswered.
    NoAnswer,
    /// Could not be set up or the link dropped while ringing.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallRecord {
    pub mode: CallMode,
    pub outcome: CallOutcome,
    pub duration_secs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallMode {
    FullDuplex,
    PushToTalk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState {
    RingingIncoming,
    RingingOutgoing,
    Connected,
    Ended,
    Rejected,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CallStats {
    pub peer_id: String,
    pub mode: CallMode,
    pub duration_secs: u32,
    pub packet_loss_pct: f32,
    pub bitrate_kbps: f32,
    pub buffer_ms: u32,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub transmitting: bool,
    pub muted: bool,
}

pub trait NodeEventHandler: Send + Sync {
    fn on_peer_upserted(&self, peer: PeerInfo);
    fn on_peer_lost(&self, peer_id: String);
    fn on_message_received(&self, message: ChatMessage);
    fn on_message_status(&self, message_id: String, status: DeliveryStatus);
    fn on_call_state_changed(&self, peer_id: String, state: CallState, mode: CallMode);
    fn on_remote_ptt(&self, peer_id: String, talking: bool);
}

// ---------------------------------------------------------------------------
// Process-wide node used by the FFI surface
// ---------------------------------------------------------------------------

static NODE: Mutex<Option<Arc<Node>>> = Mutex::new(None);
static AUDIO: ArcSwapOption<AudioPipeline> = ArcSwapOption::const_empty();

fn node() -> Result<Arc<Node>, TerraLinkError> {
    NODE.lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or(TerraLinkError::NotRunning)
}

pub fn start_node(config: NodeConfig, handler: Box<dyn NodeEventHandler>) -> Result<(), TerraLinkError> {
    let mut guard = NODE.lock().map_err(|_| TerraLinkError::AlreadyRunning)?;
    if guard.is_some() {
        return Err(TerraLinkError::AlreadyRunning);
    }
    let node = Node::start(config, Arc::from(handler))?;
    AUDIO.store(Some(node.audio()));
    *guard = Some(Arc::new(node));
    Ok(())
}

pub fn stop_node() {
    let taken = NODE.lock().ok().and_then(|mut g| g.take());
    AUDIO.store(None);
    if let Some(n) = taken {
        n.stop();
    }
}

pub fn local_identity() -> Option<LocalIdentity> {
    node().ok().map(|n| n.identity())
}

pub fn set_beacon_interval(secs: u32) {
    if let Ok(n) = node() {
        n.set_beacon_interval(secs);
    }
}

/// Renames this node while it runs; peers see the new name within a beacon.
pub fn set_display_name(name: String) -> Result<(), TerraLinkError> {
    node()?.set_display_name(&name)
}

pub fn register_external_peer(ip_address: String, port: u16) -> Result<(), TerraLinkError> {
    node()?.register_external_peer(&ip_address, port)
}

pub fn list_peers() -> Vec<PeerInfo> {
    node().map(|n| n.list_peers()).unwrap_or_default()
}

pub fn network_interfaces() -> Vec<NetInterface> {
    discovery::network_interfaces()
}

pub fn send_direct_message(peer_id: String, text: String) -> Result<String, TerraLinkError> {
    node()?.send_direct_message(&peer_id, &text)
}

pub fn send_broadcast_message(text: String) -> Result<String, TerraLinkError> {
    node()?.send_broadcast_message(&text)
}

pub fn get_message_history(peer_id: Option<String>, limit: u32) -> Vec<ChatMessage> {
    node()
        .map(|n| n.history(peer_id.as_deref(), limit))
        .unwrap_or_default()
}

pub fn start_call(peer_id: String, mode: CallMode) -> Result<(), TerraLinkError> {
    node()?.start_call(&peer_id, mode)
}

pub fn accept_call() -> Result<(), TerraLinkError> {
    node()?.accept_call()
}

pub fn reject_call() {
    if let Ok(n) = node() {
        n.reject_call();
    }
}

pub fn end_call() {
    if let Ok(n) = node() {
        n.end_call();
    }
}

pub fn set_ptt_transmitting(active: bool) {
    if let Ok(n) = node() {
        n.set_ptt_transmitting(active);
    }
}

pub fn set_mic_muted(muted: bool) {
    if let Ok(n) = node() {
        n.set_mic_muted(muted);
    }
}

pub fn get_call_stats() -> Option<CallStats> {
    node().ok().and_then(|n| n.call_stats())
}

// ---------------------------------------------------------------------------
// Real-time audio C ABI (see include/terralink_audio.h)
// ---------------------------------------------------------------------------

/// # Safety
/// `samples` must point to `frames` readable `i16` values.
#[no_mangle]
pub unsafe extern "C" fn terralink_audio_write_capture(samples: *const i16, frames: usize) {
    if samples.is_null() || frames == 0 {
        return;
    }
    let guard = AUDIO.load();
    if let Some(a) = guard.as_ref() {
        a.write_capture(std::slice::from_raw_parts(samples, frames));
    }
}

/// # Safety
/// `out` must point to `frames` writable `i16` values.
#[no_mangle]
pub unsafe extern "C" fn terralink_audio_read_playback(out: *mut i16, frames: usize) {
    if out.is_null() || frames == 0 {
        return;
    }
    let out = std::slice::from_raw_parts_mut(out, frames);
    let guard = AUDIO.load();
    match guard.as_ref() {
        Some(a) => a.read_playback(out),
        None => out.fill(0),
    }
}
