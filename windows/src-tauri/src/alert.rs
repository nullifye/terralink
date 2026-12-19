//! Ring and SOS. The core decides who may make this PC sound and tells the other side what
//! happened; this plays the sound at full volume, puts the volume back, and tells the UI and the
//! notification what to show. One thread owns it all, so it works with the window in the tray.

use crate::{toast, AppState};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use terralink_core::{self as core, AlertKind, AlertState, LoudAlert, SharedLocation};

/// Loudness of the tone for someone who is in a call.
const HINT_GAIN: f32 = 0.12;
const HINT: Duration = Duration::from_millis(1500);

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    /// Stop the sound; the alert stays on screen to act on.
    Hush,
    /// Stop the sound and take the alert off the screen.
    Close,
    OnMyWay,
}

enum Cmd {
    Incoming(LoudAlert),
    Act(String, u32, Action),
    CallConnected,
    Quit(Sender<()>),
}

/// What the UI shows.
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    /// Not yet answered here, the most urgent first.
    alerts: Vec<LoudAlert>,
    /// The id of the one this PC sounds for now.
    sounding: Option<u32>,
}

static TX: OnceLock<Sender<Cmd>> = OnceLock::new();
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
static IN_CALL: AtomicBool = AtomicBool::new(false);

fn send(cmd: Cmd) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(cmd);
    }
}

pub fn start(app: AppHandle) {
    let (tx, rx) = channel();
    if TX.set(tx).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("terralink-alerts".into())
        .spawn(move || Center { app, alerts: Vec::new(), sounding: None, until: None, handled: HashSet::new() }.run(rx))
        .expect("alert thread");
}

pub fn incoming(alert: LoudAlert) {
    send(Cmd::Incoming(alert));
}

pub fn call_changed(active: bool, connected: bool) {
    IN_CALL.store(active, Ordering::Relaxed);
    if connected {
        send(Cmd::CallConnected);
    }
}

/// From a notification's button.
pub fn act(peer_id: &str, id: u32, action: Action) {
    send(Cmd::Act(peer_id.into(), id, action));
}

/// The app is closing: the volume goes back first.
pub fn stop() {
    let (done, wait) = channel();
    send(Cmd::Quit(done));
    let _ = wait.recv_timeout(Duration::from_secs(2));
}

struct Center {
    app: AppHandle,
    alerts: Vec<LoudAlert>,
    sounding: Option<(String, u32)>,
    /// When the sound (or the short tone in a call) ends.
    until: Option<Instant>,
    /// Answered here: a newer location doesn't bring it back.
    handled: HashSet<(String, u32)>,
}

fn key(a: &LoudAlert) -> (String, u32) {
    (a.peer_id.clone(), a.id)
}

impl Center {
    fn run(mut self, rx: Receiver<Cmd>) {
        volume::init();
        // The app ended while an alert sounded.
        restore_volume();
        loop {
            let wait = self.until.map_or(Duration::from_secs(3600), |t| t.saturating_duration_since(Instant::now()));
            match rx.recv_timeout(wait) {
                Ok(Cmd::Incoming(a)) if a.active => self.show(a),
                Ok(Cmd::Incoming(a)) => self.remove(&key(&a)),
                Ok(Cmd::Act(peer, id, action)) => self.act((peer, id), action),
                Ok(Cmd::CallConnected) => self.end_sound(AlertState::Finished),
                Ok(Cmd::Quit(done)) => {
                    self.quiet();
                    let _ = done.send(());
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.until.is_some_and(|t| Instant::now() >= t) {
                        self.end_sound(AlertState::Finished);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.publish();
        }
    }

    fn publish(&self) {
        let now = Shown { alerts: self.alerts.clone(), sounding: self.sounding.as_ref().map(|s| s.1) };
        *SHOWN.lock().unwrap() = Some(now.clone());
        let _ = self.app.emit("alerts", now);
    }

    fn show(&mut self, a: LoudAlert) {
        let k = key(&a);
        if self.handled.contains(&k) {
            return;
        }
        if let Some(old) = self.alerts.iter_mut().find(|x| key(x) == k) {
            *old = a; // a newer location
            return;
        }
        let state = if a.loud { self.sound(&a) } else { AlertState::OnScreen };
        core::answer_alert(a.peer_id.clone(), a.id, state);
        toast::alert(&self.app, &a);
        self.alerts.push(a);
        self.alerts.sort_by_key(|a| a.kind != AlertKind::Sos);
    }

    fn sound(&mut self, a: &LoudAlert) -> AlertState {
        let app = self.app.clone();
        let audio = app.state::<AppState>();
        if IN_CALL.load(Ordering::Relaxed) {
            let _ = audio.audio.lock().unwrap().alert(core::alert_sound(a.kind), HINT_GAIN);
            self.until = Some(Instant::now() + HINT);
            return AlertState::OnScreen;
        }
        // A ring never takes over from an SOS.
        let sos_now = self.sounding.as_ref().is_some_and(|s| self.alerts.iter().any(|x| key(x) == *s && x.kind == AlertKind::Sos));
        if sos_now && a.kind == AlertKind::Ring {
            return AlertState::OnScreen;
        }
        self.end_sound(AlertState::Finished);
        raise_volume();
        if audio.audio.lock().unwrap().alert(core::alert_sound(a.kind), 1.0).is_err() {
            self.quiet();
            return AlertState::OnScreen;
        }
        self.sounding = Some(key(a));
        self.until = Some(Instant::now() + Duration::from_secs(a.sound_secs.into()));
        AlertState::Sounding
    }

    fn quiet(&mut self) {
        self.until = None;
        self.sounding = None;
        self.app.state::<AppState>().audio.lock().unwrap().alert_stop();
        restore_volume();
    }

    fn end_sound(&mut self, state: AlertState) {
        let was = self.sounding.clone();
        if was.is_some() || self.until.is_some() {
            self.quiet();
        }
        if let Some((peer, id)) = was {
            core::answer_alert(peer, id, state);
        }
    }

    fn act(&mut self, k: (String, u32), action: Action) {
        if !self.alerts.iter().any(|a| key(a) == k) {
            return;
        }
        match action {
            Action::Hush => {
                if self.sounding.as_ref() == Some(&k) {
                    self.end_sound(AlertState::Silenced);
                }
                toast::clear_alert(&self.app, &k.0, k.1);
            }
            Action::Close => {
                core::answer_alert(k.0.clone(), k.1, AlertState::Silenced);
                self.remove(&k);
            }
            Action::OnMyWay => {
                core::answer_alert(k.0.clone(), k.1, AlertState::OnMyWay);
                self.remove(&k);
            }
        }
    }

    fn remove(&mut self, k: &(String, u32)) {
        if self.sounding.as_ref() == Some(k) {
            self.quiet();
        }
        self.handled.insert(k.clone());
        self.alerts.retain(|a| key(a) != *k);
        toast::clear_alert(&self.app, &k.0, k.1);
    }
}

// ---- Volume ----

/// The speaker as it was before an alert, on disk so that a crash can't leave the PC at full volume.
#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Before {
    device: String,
    level: f32,
    muted: bool,
}

fn before_file() -> PathBuf {
    crate::system::data_dir().join("alert-volume.json")
}

fn raise_volume() {
    let Some((before, on_the_ear)) = volume::read() else { return };
    let saved = serde_json::to_vec(&before).is_ok_and(|d| std::fs::write(before_file(), d).is_ok());
    if saved {
        // Half for headphones, to protect hearing.
        volume::set(&Before { level: if on_the_ear { 0.5 } else { 1.0 }, muted: false, device: before.device });
    }
}

fn restore_volume() {
    let Some(before) = std::fs::read(before_file()).ok().and_then(|d| serde_json::from_slice::<Before>(&d).ok()) else { return };
    // Unplugged meanwhile: kept, and put back the next time.
    if volume::set(&before) {
        let _ = std::fs::remove_file(before_file());
    }
}

#[cfg(not(windows))]
mod volume {
    use super::Before;
    pub fn init() {}
    pub fn read() -> Option<(Before, bool)> {
        None
    }
    pub fn set(_to: &Before) -> bool {
        false
    }
}

#[cfg(windows)]
mod volume {
    use super::Before;
    use windows::core::{Result, HSTRING};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eConsole, eRender, Headphones, Headset, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

    pub fn init() {
        // SAFETY: called once at the start of the alert thread, which makes every other call here.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn devices() -> Result<IMMDeviceEnumerator> {
        // SAFETY: COM runs on this thread.
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
    }

    fn on_the_ear(dev: &IMMDevice) -> Result<bool> {
        // SAFETY: plain COM calls; the value is released on drop.
        let factor = unsafe { dev.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_AudioEndpoint_FormFactor)? };
        let factor = u32::try_from(&factor)? as i32;
        Ok(factor == Headphones.0 || factor == Headset.0)
    }

    /// The speaker in use, and whether it is headphones.
    pub fn read() -> Option<(Before, bool)> {
        let read = || -> Result<(Before, bool)> {
            // SAFETY: COM runs on this thread; the id is freed after it is copied.
            unsafe {
                let dev = devices()?.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let id = dev.GetId()?;
                let device = id.to_string().unwrap_or_default();
                CoTaskMemFree(Some(id.0 as *const _));
                let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
                let before = Before { device, level: vol.GetMasterVolumeLevelScalar()?, muted: vol.GetMute()?.as_bool() };
                Ok((before, on_the_ear(&dev).unwrap_or(false)))
            }
        };
        read().ok()
    }

    /// False when that speaker isn't there.
    pub fn set(to: &Before) -> bool {
        let set = || -> Result<()> {
            // SAFETY: COM runs on this thread.
            unsafe {
                let vol: IAudioEndpointVolume = devices()?.GetDevice(&HSTRING::from(to.device.as_str()))?.Activate(CLSCTX_ALL, None)?;
                vol.SetMasterVolumeLevelScalar(to.level.clamp(0.0, 1.0), std::ptr::null())?;
                vol.SetMute(to.muted, std::ptr::null())
            }
        };
        set().is_ok()
    }
}

// ---- This PC's own SOS ----

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Person {
    peer_id: String,
    name: String,
    state: AlertState,
    label: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Sos {
    started_epoch: u64,
    location: Option<SharedLocation>,
    people: Vec<Person>,
}

/// Also keeps the PC awake while an SOS is active: asleep, it couldn't alert people who come into range.
#[tauri::command]
pub fn active_sos() -> Option<Sos> {
    static AWAKE: Mutex<bool> = Mutex::new(false);
    let sos = core::active_sos();
    let mut awake = AWAKE.lock().unwrap();
    if *awake != sos.is_some() {
        *awake = sos.is_some();
        crate::quick_share::stay_awake(*awake);
    }
    sos.map(|s| Sos {
        started_epoch: s.started_epoch,
        location: s.location,
        people: s
            .people
            .into_iter()
            .map(|p| Person { label: core::alert_state_label(AlertKind::Sos, p.state), peer_id: p.peer_id, name: p.name, state: p.state })
            .collect(),
    })
}

/// Goes out at once. False: no location went along, so one should follow.
#[tauri::command]
pub fn send_sos(state: State<AppState>) -> Result<bool, String> {
    let location = state.location.fresh().map(|f| f.shared());
    core::send_sos(location).map_err(crate::commands::describe)?;
    Ok(location.is_some())
}

/// Looks for this PC's location and sends it. The error is one word, as for `current_location`.
#[tauri::command]
pub async fn send_sos_location(app: AppHandle) -> Result<(), String> {
    let fix = crate::location::current().await?;
    app.state::<AppState>().location.remember(fix);
    core::set_sos_location(fix.shared());
    Ok(())
}

#[tauri::command]
pub fn end_sos() {
    core::end_sos();
}

#[tauri::command]
pub async fn location_allowed() -> bool {
    tauri::async_runtime::spawn_blocking(crate::setup::location_allowed).await.unwrap_or(false)
}

// ---- Ring and the rest ----

#[tauri::command]
pub fn ring_peer(peer_id: String) -> Result<(), String> {
    use terralink_core::TerraLinkError as E;
    core::ring_peer(peer_id).map_err(|e| match e {
        E::PeerNeedsAlerts => "Needs TerraLink 1.1.0 or later".into(),
        E::PeerNotFound => "Not reachable".into(),
        e => format!("Failed: {}", crate::commands::describe(e)),
    })
}

#[tauri::command]
pub fn stop_ring(peer_id: String) {
    core::stop_ring(peer_id);
}

#[tauri::command]
pub fn shown_alerts() -> Shown {
    SHOWN.lock().unwrap().clone().unwrap_or_default()
}

#[tauri::command]
pub fn answer_alert(peer_id: String, id: u32, action: Action) {
    act(&peer_id, id, action);
}

#[tauri::command]
pub fn loud_alerts() -> bool {
    core::get_loud_alerts()
}

#[tauri::command]
pub fn set_loud_alerts(enabled: bool) -> bool {
    core::set_loud_alerts(enabled);
    core::get_loud_alerts()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_volume_reads_back() {
        let b = Before { device: "{0.0.0.00000000}.{speaker}".into(), level: 0.37, muted: true };
        assert_eq!(serde_json::from_slice::<Before>(&serde_json::to_vec(&b).unwrap()).unwrap(), b);
    }

    #[test]
    fn the_ui_names_the_actions() {
        for (name, action) in [("hush", Action::Hush), ("close", Action::Close), ("onMyWay", Action::OnMyWay)] {
            assert_eq!(serde_json::from_value::<Action>(name.into()).unwrap(), action);
        }
    }
}
