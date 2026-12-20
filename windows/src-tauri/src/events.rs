//! Core callbacks → webview events. Callbacks arrive on the core's network thread, so they only
//! emit (and start or stop call audio); the UI does the rest.

use crate::AppState;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use terralink_core::{
    split_location, AlertKind, AlertState, CallMode, CallState, ChatMessage, DeliveryStatus, GroupInfo, GroupReceipts, LoudAlert, NodeEventHandler, PeerInfo,
    SharedLocation,
};

/// A message as the UI shows it: the stored message plus its body and location, split by the core.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UiMessage {
    #[serde(flatten)]
    pub message: ChatMessage,
    pub body: String,
    pub location: Option<SharedLocation>,
}

impl From<ChatMessage> for UiMessage {
    fn from(message: ChatMessage) -> Self {
        let split = split_location(message.text.clone());
        UiMessage { message, body: split.body, location: split.location }
    }
}

pub fn ui_messages(list: Vec<ChatMessage>) -> Vec<UiMessage> {
    list.into_iter().map(UiMessage::from).collect()
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StatusEvent {
    message_id: String,
    status: DeliveryStatus,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ReceiptsEvent {
    message_id: String,
    receipts: GroupReceipts,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct CallEvent {
    /// The other device, or the host of a group call (this PC's own id when it hosts).
    peer_id: String,
    state: CallState,
    mode: CallMode,
    group_id: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PttEvent {
    peer_id: String,
    talking: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RingEvent {
    peer_id: String,
    state: AlertState,
    label: String,
}

/// Who rings: the caller's name, or "group · host" for a group call.
fn caller_label(peer_id: &str, group_id: Option<&str>) -> String {
    let group = group_id.and_then(|g| terralink_core::get_group(g.to_string()));
    let host = group
        .as_ref()
        .and_then(|g| g.members.iter().find(|m| m.peer_id == peer_id).map(|m| m.display_name.clone()))
        .or_else(|| terralink_core::list_peers().into_iter().find(|p| p.peer_id == peer_id).map(|p| p.display_name))
        .unwrap_or_else(|| "A nearby device".into());
    match group {
        Some(g) => format!("{} · {host}", g.name),
        None => host,
    }
}

pub struct Bridge {
    pub app: AppHandle,
}

impl NodeEventHandler for Bridge {
    fn on_peer_upserted(&self, peer: PeerInfo) {
        let _ = self.app.emit("peer", peer);
    }

    fn on_peer_lost(&self, peer_id: String) {
        let _ = self.app.emit("peer-lost", peer_id);
    }

    fn on_message_received(&self, message: ChatMessage) {
        let _ = self.app.emit("message", UiMessage::from(message));
    }

    fn on_message_status(&self, message_id: String, status: DeliveryStatus) {
        let _ = self.app.emit("status", StatusEvent { message_id, status });
    }

    fn on_group_receipts(&self, message_id: String, receipts: GroupReceipts) {
        let _ = self.app.emit("group-receipts", ReceiptsEvent { message_id, receipts });
    }

    fn on_call_state_changed(&self, peer_id: String, state: CallState, mode: CallMode, group_id: Option<String>) {
        let active = !matches!(state, CallState::Ended | CallState::Rejected);
        crate::voice::call_changed(&self.app, active, state == CallState::Connected);
        crate::alert::call_changed(active, state == CallState::Connected);
        {
            let shared = self.app.state::<AppState>();
            let mut audio = shared.audio.lock().unwrap();
            match state {
                // The caller hears the other device ringing.
                CallState::RingingRemote => audio.ringback(),
                CallState::Connected => {
                    if let Err(e) = audio.start() {
                        let _ = self.app.emit("error", format!("Audio unavailable: {e}"));
                    }
                }
                CallState::Ended | CallState::Rejected => audio.stop(),
                CallState::RingingIncoming | CallState::RingingOutgoing => {}
            }
        }
        if state == CallState::RingingIncoming {
            let name = caller_label(&peer_id, group_id.as_deref());
            crate::toast::incoming_call(&self.app, &name, mode == CallMode::PushToTalk);
        } else {
            crate::toast::clear_call(&self.app);
        }
        let _ = self.app.emit("call", CallEvent { peer_id, state, mode, group_id });
    }

    /// In a group walkie-talkie `peer_id` is whoever is talking.
    fn on_remote_ptt(&self, peer_id: String, talking: bool) {
        let _ = self.app.emit("ptt", PttEvent { peer_id, talking });
    }

    fn on_call_participants(&self, participants: Vec<String>) {
        let _ = self.app.emit("call-participants", participants);
    }

    fn on_group_updated(&self, group: GroupInfo) {
        let _ = self.app.emit("group", group);
    }

    fn on_group_removed(&self, group_id: String) {
        let _ = self.app.emit("group-removed", group_id);
    }

    fn on_alert(&self, alert: LoudAlert) {
        crate::alert::incoming(alert);
    }

    fn on_ring_state(&self, peer_id: String, state: AlertState) {
        let label = terralink_core::alert_state_label(AlertKind::Ring, state);
        let _ = self.app.emit("ring-state", RingEvent { peer_id, state, label });
    }

    fn on_sos_changed(&self) {
        let _ = self.app.emit("sos", crate::alert::active_sos());
    }
}
