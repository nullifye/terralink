//! Core callbacks → webview events. Callbacks arrive on the core's network thread, so they only
//! emit (and start or stop call audio); the UI does the rest.

use crate::AppState;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use terralink_core::{
    split_location, CallMode, CallState, ChatMessage, DeliveryStatus, NodeEventHandler, PeerInfo, SharedLocation,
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
struct CallEvent {
    peer_id: String,
    state: CallState,
    mode: CallMode,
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

    fn on_call_state_changed(&self, peer_id: String, state: CallState, mode: CallMode) {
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
            let name = terralink_core::list_peers()
                .into_iter()
                .find(|p| p.peer_id == peer_id)
                .map(|p| p.display_name)
                .unwrap_or_else(|| "A nearby device".into());
            crate::toast::incoming_call(&self.app, &name, mode == CallMode::PushToTalk);
        } else {
            crate::toast::clear_call(&self.app);
        }
        let _ = self.app.emit("call", CallEvent { peer_id, state, mode });
    }

    fn on_remote_ptt(&self, _peer_id: String, talking: bool) {
        let _ = self.app.emit("ptt", talking);
    }
}
