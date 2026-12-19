//! The UI's calls into the core, one command each. Errors come back as text for the InfoBar.

use crate::{ble, events::{ui_messages, Bridge, UiMessage}, location, lora, setup, system, toast, updater, voice, AppState};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};
use terralink_core as core;
use terralink_core::{
    CallMode, CallStats, GroupInfo, LocalIdentity, MailboxUsage, MessageInfo, NodeConfig, NodeDiagnostics, PeerDetails,
    PeerInfo, PingResult, PinnedSite, RadioStatus, SavedPeerRecord, SharedLocation, TerraLinkError, UnreadCount,
};

type Res<T> = Result<T, String>;

/// The same wording as the Mac and Android apps.
pub fn describe(e: TerraLinkError) -> String {
    match e {
        TerraLinkError::AlreadyRunning => "the node is already running".into(),
        TerraLinkError::NotRunning => "the node is not running".into(),
        TerraLinkError::NetworkFailure => format!("network unavailable (is port {} busy?)", crate::listen_port()),
        TerraLinkError::CryptoFailure => "secure session could not be established".into(),
        TerraLinkError::AudioCodecFailure => "audio codec failure".into(),
        TerraLinkError::StorageFailure => "storage failure".into(),
        TerraLinkError::PeerNotFound => "peer not reachable".into(),
        TerraLinkError::PeerNotDirect => {
            "calls reach up to 3 hops, and every device on the way needs TerraLink 0.7.0 or later".into()
        }
        TerraLinkError::VoiceNeedsWifi => "voice calls need Wi-Fi or Bluetooth (TerraLink 0.6.0 or later on both devices)".into(),
        TerraLinkError::TooLongForLora => "messages over LoRa must be 1,000 characters or shorter".into(),
        TerraLinkError::CallInProgress => "another call is in progress".into(),
        TerraLinkError::NoActiveCall => "no active call".into(),
        TerraLinkError::InvalidInput => "invalid input".into(),
        TerraLinkError::NotGroupAdmin => "Only the group's creator can do that".into(),
        TerraLinkError::GroupNotFound => "This group no longer exists here".into(),
        TerraLinkError::GroupFull => "Groups hold up to 32 people".into(),
        TerraLinkError::PeerNeedsUpdate => "the other device needs TerraLink 0.8.0 or later".into(),
        TerraLinkError::PeerNeedsAlerts => "the other device needs TerraLink 1.1.0 or later".into(),
        TerraLinkError::NoTrustedPeers => "trust someone first".into(),
    }
}

fn err(e: TerraLinkError) -> String {
    describe(e)
}

fn now_epoch() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---- Lifecycle ----

#[tauri::command]
pub fn start(app: AppHandle, name: String, beacon_secs: u32) -> Res<LocalIdentity> {
    if let Some(id) = core::local_identity() {
        return Ok(id);
    }
    let dir = system::data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let device = system::device_info();
    core::start_node(
        NodeConfig {
            display_name: name,
            storage_dir: dir.to_string_lossy().into_owned(),
            listen_port: crate::listen_port(),
            beacon_interval_secs: beacon_secs,
            enable_discovery: true,
            device_brand: device.brand,
            device_model: device.model,
            os_version: device.os_version,
            app_version: env!("CARGO_PKG_VERSION").into(),
        },
        Box::new(Bridge { app: app.clone() }),
    )
    .map_err(|e| format!("Could not start the radio node: {}", describe(e)))?;
    // Bluetooth beacon and LoRa radio, then the network, battery and sound (which also puts this
    // PC's address in the beacon) now that the core can take them.
    ble::start(&app);
    lora::start(&app);
    system::node_started(&app);
    core::local_identity().ok_or_else(|| "The radio node did not start".into())
}

#[tauri::command]
pub fn identity() -> Option<LocalIdentity> {
    core::local_identity()
}

#[tauri::command]
pub fn app_version() -> String {
    env!("CARGO_PKG_VERSION").into()
}

#[tauri::command]
pub fn set_display_name(name: String) -> Res<LocalIdentity> {
    core::set_display_name(name).map_err(err)?;
    core::local_identity().ok_or_else(|| err(TerraLinkError::NotRunning))
}

#[tauri::command]
pub fn set_beacon_interval(secs: u32) {
    core::set_beacon_interval(secs);
}

// ---- Peers ----

#[tauri::command]
pub fn list_peers() -> Vec<PeerInfo> {
    core::list_peers()
}

/// A known device with "last seen" worded by the core, as of now.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiKnownPeer {
    #[serde(flatten)]
    record: SavedPeerRecord,
    last_seen_label: String,
}

#[tauri::command]
pub fn known_peers() -> Vec<UiKnownPeer> {
    let now = now_epoch();
    core::get_known_peers()
        .into_iter()
        .map(|record| {
            let last_seen_label = core::relative_time(record.last_seen_epoch, now).unwrap_or_else(|| "a while ago".into());
            UiKnownPeer { record, last_seen_label }
        })
        .collect()
}

#[tauri::command]
pub fn register_peer(ip: String, port: u16) -> Res<()> {
    core::register_external_peer(ip, port).map_err(err)
}

#[tauri::command]
pub fn pin_site(ip: String, port: u16, label: String) -> Res<()> {
    core::add_pinned_site(ip, port, label).map_err(err)
}

#[tauri::command]
pub fn unpin_site(ip: String, port: u16) {
    core::remove_pinned_site(ip, port);
}

#[tauri::command]
pub fn pinned_sites() -> Vec<PinnedSite> {
    core::pinned_sites()
}

#[tauri::command]
pub fn peer_details(peer_id: String) -> Option<PeerDetails> {
    core::get_peer_details(peer_id)
}

#[tauri::command]
pub fn set_trusted(peer_id: String, trusted: bool) -> Res<()> {
    core::set_peer_trusted(peer_id, trusted).map_err(err)
}

#[tauri::command]
pub fn set_blocked(peer_id: String, blocked: bool) -> Res<()> {
    core::set_peer_blocked(peer_id, blocked).map_err(err)
}

#[tauri::command]
pub fn set_verified(peer_id: String, verified: bool) -> Res<()> {
    core::set_peer_verified(peer_id, verified).map_err(err)
}

#[tauri::command]
pub fn trusted_only() -> bool {
    core::get_trusted_only_mode()
}

#[tauri::command]
pub fn set_trusted_only(enabled: bool) -> bool {
    core::set_trusted_only_mode(enabled);
    core::get_trusted_only_mode()
}

/// Waits for the answer (up to about 10 s), off the main thread. Errors are short labels.
#[tauri::command]
pub async fn ping_peer(peer_id: String) -> Res<PingResult> {
    tauri::async_runtime::spawn_blocking(move || core::ping_peer(peer_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| match e {
            TerraLinkError::PeerNeedsUpdate => "Needs TerraLink 0.8.0 or later".into(),
            TerraLinkError::PeerNotFound => "Not reachable".into(),
            e => {
                let d = describe(e);
                let mut c = d.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or(d)
            }
        })
}

/// Profile icon: 0 = none, else 1 + icon * 16 + colour.
#[tauri::command]
pub fn avatar() -> u16 {
    core::get_avatar()
}

#[tauri::command]
pub fn set_avatar(avatar: u16) -> u16 {
    core::set_avatar(avatar);
    core::get_avatar()
}

#[tauri::command]
pub fn mailbox_usage() -> Option<MailboxUsage> {
    core::get_mailbox_usage()
}

#[tauri::command]
pub fn set_mailbox_enabled(enabled: bool) -> Option<MailboxUsage> {
    core::set_mailbox_enabled(enabled);
    core::get_mailbox_usage()
}

#[tauri::command]
pub fn read_receipts() -> bool {
    core::get_read_receipts()
}

#[tauri::command]
pub fn set_read_receipts(enabled: bool) -> bool {
    core::set_read_receipts(enabled);
    core::get_read_receipts()
}

// ---- Messages ----

#[tauri::command]
pub fn history(peer_id: Option<String>, limit: u32) -> Vec<UiMessage> {
    ui_messages(core::get_message_history(peer_id, limit))
}

#[tauri::command]
pub fn history_before(peer_id: Option<String>, before: String, limit: u32) -> Vec<UiMessage> {
    ui_messages(core::get_message_history_before(peer_id, before, limit))
}

#[tauri::command]
pub fn history_from(peer_id: Option<String>, message_id: String, limit: u32) -> Vec<UiMessage> {
    ui_messages(core::get_message_history_from(peer_id, message_id, limit))
}

#[tauri::command]
pub fn search(peer_id: Option<String>, query: String) -> Vec<UiMessage> {
    ui_messages(core::search_messages(peer_id, query, 200))
}

#[tauri::command]
pub fn unread_counts() -> Vec<UnreadCount> {
    core::get_unread_counts()
}

#[tauri::command]
pub fn mark_read(peer_id: Option<String>) {
    core::mark_read(peer_id);
}

#[derive(Deserialize)]
pub struct Fix {
    latitude: f64,
    longitude: f64,
    accuracy: Option<f64>,
}

/// Sends to a peer, or to the Emergency Channel when `peer_id` is null. A location is added as
/// the text's last line by the core.
#[tauri::command]
pub fn send(peer_id: Option<String>, text: String, location: Option<Fix>) -> Res<String> {
    let text = match location {
        Some(f) => core::with_location(text, f.latitude, f.longitude, f.accuracy).map_err(err)?,
        None => text.trim().to_string(),
    };
    match peer_id {
        Some(id) => core::send_direct_message(id, text),
        None => core::send_broadcast_message(text),
    }
    .map_err(err)
}

#[tauri::command]
pub fn retry(message_id: String) -> Res<()> {
    core::retry_message(message_id).map_err(err)
}

/// Deletes a message from this PC (an outgoing one still waiting is no longer sent).
#[tauri::command]
pub fn delete_message(message_id: String) -> bool {
    core::delete_message(message_id)
}

#[tauri::command]
pub fn delete_conversation(peer_id: String) {
    core::delete_conversation(peer_id);
}

#[tauri::command]
pub fn delete_group_history(group_id: String) {
    core::delete_group_history(group_id);
}

#[tauri::command]
pub fn delete_emergency_history() {
    core::delete_emergency_history();
}

#[tauri::command]
pub fn message_info(message_id: String) -> Option<MessageInfo> {
    core::get_message_info(message_id)
}

// ---- Voice messages ----

/// Opens the microphone and starts recording (up to 60 s; then "voice-limit" is emitted).
#[tauri::command]
pub async fn voice_start(app: AppHandle) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || voice::start(app)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn voice_cancel() {
    voice::cancel();
}

fn peer_label(peer_id: &str) -> String {
    core::list_peers()
        .into_iter()
        .find(|p| p.peer_id == peer_id)
        .map(|p| p.display_name)
        .or_else(|| core::get_known_peers().into_iter().find(|k| k.peer_id == peer_id).map(|k| k.display_name))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "The other device".into())
}

/// Stops recording and sends the clip to a peer or a group. Returns the message id, or None when
/// the clip was shorter than half a second (it is dropped). Errors are whole sentences.
#[tauri::command]
pub async fn voice_send(peer_id: Option<String>, group_id: Option<String>) -> Res<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let pcm = voice::stop().ok_or("The recording stopped before it could be sent")?;
        if pcm.len() < voice::MIN_SAMPLES {
            return Ok(None);
        }
        let sent = match (&group_id, &peer_id) {
            (Some(g), _) => core::send_group_voice_message(g.clone(), pcm),
            (None, Some(p)) => core::send_voice_message(p.clone(), pcm),
            (None, None) => return Err("Voice messages can't go to the Emergency Channel".into()),
        };
        sent.map(|m| Some(m.message_id)).map_err(|e| match (e, &peer_id) {
            (TerraLinkError::VoiceNeedsWifi, _) => "Voice messages need a Wi-Fi or Bluetooth route.".into(),
            (TerraLinkError::PeerNeedsUpdate, Some(p)) if group_id.is_none() => {
                format!("{} needs TerraLink 0.8.0 or later for voice messages.", peer_label(p))
            }
            (e, _) => format!("Voice message not sent: {}", describe(e)),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A voice message as a WAV (16 kHz mono, 16-bit), sent to the webview as raw bytes.
#[tauri::command]
pub async fn voice_clip(message_id: String) -> Res<tauri::ipc::Response> {
    let wav = tauri::async_runtime::spawn_blocking(move || core::get_voice_clip(message_id).map(|pcm| voice::wav(&pcm)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)?;
    Ok(tauri::ipc::Response::new(wav))
}

// ---- Groups ----

#[tauri::command]
pub fn list_groups() -> Vec<GroupInfo> {
    core::list_groups()
}

#[tauri::command]
pub fn get_group(group_id: String) -> Option<GroupInfo> {
    core::get_group(group_id)
}

/// Members must be trusted peers (the core refuses anyone else).
#[tauri::command]
pub fn create_group(name: String, member_ids: Vec<String>) -> Res<GroupInfo> {
    core::create_group(name.trim().to_string(), member_ids).map_err(err)
}

#[tauri::command]
pub fn add_group_members(group_id: String, member_ids: Vec<String>) -> Res<GroupInfo> {
    core::add_group_members(group_id, member_ids).map_err(err)
}

#[tauri::command]
pub fn remove_group_member(group_id: String, peer_id: String) -> Res<GroupInfo> {
    core::remove_group_member(group_id, peer_id).map_err(err)
}

#[tauri::command]
pub fn rename_group(group_id: String, name: String) -> Res<GroupInfo> {
    core::rename_group(group_id, name.trim().to_string()).map_err(err)
}

#[tauri::command]
pub fn leave_group(group_id: String) -> Res<()> {
    core::leave_group(group_id).map_err(err)
}

/// Leaves the group if still in it, then removes it and its messages from this PC.
#[tauri::command]
pub fn delete_group(group_id: String) -> Res<()> {
    core::delete_group(group_id).map_err(err)
}

/// Floods a message to the group (not confirmed). Returns its message id.
#[tauri::command]
pub fn send_group_message(group_id: String, text: String) -> Res<String> {
    core::send_group_message(group_id, text.trim().to_string()).map_err(err)
}

#[tauri::command]
pub fn group_history(group_id: String, limit: u32) -> Vec<UiMessage> {
    ui_messages(core::get_group_history(group_id, limit))
}

#[tauri::command]
pub fn group_history_before(group_id: String, before: String, limit: u32) -> Vec<UiMessage> {
    ui_messages(core::get_group_history_before(group_id, before, limit))
}

#[tauri::command]
pub fn mark_group_read(group_id: String) {
    core::mark_group_read(group_id);
}

// ---- Calls ----

#[tauri::command]
pub fn start_call(peer_id: String, mode: CallMode) -> Res<()> {
    core::start_call(peer_id, mode).map_err(err)
}

/// Calls the group's reachable members (up to 5); this PC hosts and mixes.
#[tauri::command]
pub fn start_group_call(group_id: String, mode: CallMode) -> Res<()> {
    core::start_group_call(group_id, mode).map_err(err)
}

#[tauri::command]
pub fn accept_call() -> Res<()> {
    core::accept_call().map_err(err)
}

#[tauri::command]
pub fn reject_call() {
    core::reject_call();
}

#[tauri::command]
pub fn end_call() {
    core::end_call();
}

#[tauri::command]
pub fn set_ptt(active: bool) {
    core::set_ptt_transmitting(active);
}

#[tauri::command]
pub fn set_muted(muted: bool) {
    core::set_mic_muted(muted);
}

#[tauri::command]
pub fn call_stats() -> Option<CallStats> {
    core::get_call_stats()
}

// ---- Labels, location, system ----

#[tauri::command]
pub fn relative_time(epoch: u64) -> Option<String> {
    core::relative_time(epoch, now_epoch())
}

/// "470 m SE of you" from a fix this PC already has (never asks for one).
#[tauri::command]
pub fn location_from_you(state: State<AppState>, location: SharedLocation) -> Option<String> {
    let me = state.location.recent()?;
    Some(core::location_from_you(me.latitude, me.longitude, location))
}

#[tauri::command]
pub async fn current_location(app: AppHandle) -> Result<location::FixResult, String> {
    let fix = location::current().await?;
    app.state::<AppState>().location.remember(fix);
    Ok(fix)
}

#[tauri::command]
pub fn connectivity() -> system::Connectivity {
    system::connectivity()
}

#[tauri::command]
pub fn accent_color() -> Option<String> {
    system::accent_color()
}

#[tauri::command]
pub fn notify_message(app: AppHandle, title: String, body: String, channel_key: String, emergency: bool) {
    toast::message(&app, &title, &core::location_preview(body), &channel_key, emergency);
}

#[tauri::command]
pub fn clear_notifications(app: AppHandle, channel_key: String) {
    toast::clear(&app, &channel_key);
}

/// Opens a link, a maps location or a Settings page with the default handler.
#[tauri::command]
pub fn open_url(url: String) -> Res<()> {
    let allowed = ["http://", "https://", "mailto:", "tel:", "bingmaps:", "ms-settings:", "geo:", "windowsdefender:"];
    if !allowed.iter().any(|p| url.starts_with(p)) {
        return Err("This link can't be opened".into());
    }
    system::open(&url).map_err(|e| format!("Couldn't open the link: {e}"))
}

// ---- Long range, diagnostics and setup (phase 2) ----

#[tauri::command]
pub fn diagnostics() -> Option<NodeDiagnostics> {
    core::get_diagnostics()
}

#[tauri::command]
pub fn radio_status() -> Vec<RadioStatus> {
    core::radio_status()
}

#[tauri::command]
pub fn lora_state() -> lora::LoraState {
    lora::state()
}

#[tauri::command]
pub fn lora_scan() {
    lora::scan()
}

#[tauri::command]
pub fn lora_connect(address: String, name: String) {
    lora::connect(address, name)
}

#[tauri::command]
pub fn lora_forget() {
    lora::forget()
}

/// The PIN the radio asked for (None = the user cancelled).
#[tauri::command]
pub fn lora_pin(pin: Option<String>) {
    lora::provide_pin(pin)
}

#[tauri::command]
pub fn bluetooth_state() -> ble::BluetoothState {
    ble::state()
}

/// Slow-ish (it walks the firewall rules), so off the main thread.
#[tauri::command]
pub async fn setup_status() -> Res<setup::SetupStatus> {
    tauri::async_runtime::spawn_blocking(setup::status).await.map_err(|e| e.to_string())
}

// ---- Updates ----

#[tauri::command]
pub async fn update_check() -> Res<Option<updater::Release>> {
    tauri::async_runtime::spawn_blocking(updater::check).await.map_err(|e| e.to_string())?
}

/// Whether `version` is newer than this app. The UI asks again for a cached release: its own
/// `newer` was worked out by whichever exe checked, maybe the one this update replaced.
#[tauri::command]
pub fn update_is_newer(version: String) -> bool {
    updater::compare(&version, env!("CARGO_PKG_VERSION")).is_gt()
}

/// The release's exe when it is already downloaded.
#[tauri::command]
pub fn update_downloaded(release: updater::Release) -> Option<updater::Downloaded> {
    updater::downloaded(&release)
}

#[tauri::command]
pub async fn update_download(app: AppHandle, release: updater::Release) -> Res<updater::Downloaded> {
    tauri::async_runtime::spawn_blocking(move || updater::download(&app, &release)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn update_cancel() {
    updater::cancel()
}

/// Swaps in the downloaded exe, starts it and quits.
#[tauri::command]
pub fn update_install(app: AppHandle, path: String) -> Res<()> {
    updater::install(&path)?;
    app.exit(0);
    Ok(())
}
