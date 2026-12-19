//! Windows toast notifications for messages, incoming calls, Ring and SOS, and Quick Share. A portable exe has no Start menu
//! shortcut, so TerraLink registers its app ID (name and icon) under HKCU at start; toasts then
//! show as "TerraLink". Clicking a message opens its conversation; a call toast rings with the
//! system call sound and has Answer and Decline.

use tauri::AppHandle;
use terralink_core::LoudAlert;

#[cfg_attr(not(windows), allow(dead_code))]
pub const APP_ID: &str = "my.rfhn.app.terralink";

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn set_app_id() {}
    pub fn register(_app: &AppHandle) {}
    pub fn message(_app: &AppHandle, _title: &str, _body: &str, _key: &str, _emergency: bool) {}
    pub fn incoming_call(_app: &AppHandle, _name: &str, _ptt: bool) {}
    pub fn clear_call(_app: &AppHandle) {}
    pub fn clear(_app: &AppHandle, _key: &str) {}
    pub fn alert(_app: &AppHandle, _alert: &LoudAlert) {}
    pub fn clear_alert(_app: &AppHandle, _peer_id: &str, _id: u32) {}
    pub fn quick_share(_app: &AppHandle, _title: &str, _body: &str, _request: Option<u64>) {}
    pub fn clear_quick_share(_app: &AppHandle) {}
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::alert::Action;
    use terralink_core::AlertKind;
    use std::sync::{Mutex, OnceLock};
    use tauri::Emitter;
    use windows::core::{Interface, HSTRING, IInspectable};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager};
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// Shown toasts, kept so their click handlers stay alive.
    static SHOWN: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());

    pub fn set_app_id() {
        // SAFETY: a constant string, before any window exists.
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID));
        }
    }

    pub fn register(app: &AppHandle) {
        let _ = APP.set(app.clone());
        let icon = crate::system::data_dir().join("TerraLink.png");
        let _ = std::fs::create_dir_all(crate::system::data_dir());
        let _ = std::fs::write(&icon, include_bytes!("../icons/128x128.png"));
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok((key, _)) = hkcu.create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}")) {
            let _ = key.set_value("DisplayName", &"TerraLink");
            let _ = key.set_value("IconUri", &icon.to_string_lossy().into_owned());
        }
    }

    fn escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
    }

    /// Toast tags are limited to 64 characters.
    fn tag(key: &str) -> String {
        key.chars().filter(|c| c.is_ascii_alphanumeric()).take(60).collect()
    }

    fn show(xml: &str, tag: &str, group: &str) -> windows::core::Result<()> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        toast.SetTag(&HSTRING::from(tag))?;
        toast.SetGroup(&HSTRING::from(group))?;
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(|_, args| {
            let arg = args
                .as_ref()
                .and_then(|a| a.cast::<ToastActivatedEventArgs>().ok())
                .and_then(|a| a.Arguments().ok())
                .map(|h| h.to_string())
                .unwrap_or_default();
            if let Some(app) = APP.get() {
                activated(app, &arg);
            }
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
        let mut shown = SHOWN.lock().unwrap();
        shown.push(toast);
        if shown.len() > 20 {
            shown.remove(0);
        }
        Ok(())
    }

    fn activated(app: &AppHandle, arg: &str) {
        match arg.split_once(':') {
            Some(("open", key)) => {
                crate::show_main(app);
                let _ = app.emit("open-channel", key.to_string());
            }
            Some(("call", action)) => {
                if action == "answer" {
                    crate::show_main(app);
                }
                let _ = app.emit("call-action", action.to_string());
            }
            Some(("alert", what)) => {
                let mut parts = what.splitn(3, ':');
                let (action, id, peer) = (parts.next(), parts.next().and_then(|i| i.parse().ok()), parts.next());
                if let (Some(action), Some(id), Some(peer)) = (action, id, peer) {
                    match action {
                        "stop" => return crate::alert::act(peer, id, Action::Close),
                        "silence" => crate::alert::act(peer, id, Action::Hush),
                        "onmyway" => {
                            crate::alert::act(peer, id, Action::OnMyWay);
                            let _ = app.emit("open-channel", peer.to_string());
                        }
                        _ => {}
                    }
                }
                crate::show_main(app);
            }
            Some(("quickshare", what)) => match what.split_once(':').and_then(|(a, id)| Some((a, id.parse::<u64>().ok()?))) {
                // Through the screen, which keeps track of the transfer. It needn't be showing.
                Some((action, id)) => {
                    let _ = app.emit("quick-share-answer", serde_json::json!({ "id": id, "accept": action == "accept" }));
                }
                None => {
                    crate::show_main(app);
                    let _ = app.emit("open-quick-share", ());
                }
            },
            _ => crate::show_main(app),
        }
    }

    pub fn message(_app: &AppHandle, title: &str, body: &str, key: &str, emergency: bool) {
        let scenario = if emergency { r#" scenario="urgent""# } else { "" };
        let xml = format!(
            r#"<toast launch="open:{k}"{scenario}><visual><binding template="ToastGeneric"><text>{t}</text><text>{b}</text></binding></visual></toast>"#,
            k = escape(key),
            t = escape(title),
            b = escape(body),
        );
        if show(&xml, &tag(key), "messages").is_err() && emergency {
            // Older Windows 11 builds refuse the "urgent" scenario: send it as a plain toast.
            let plain = xml.replace(scenario, "");
            let _ = show(&plain, &tag(key), "messages");
        }
    }

    pub fn incoming_call(_app: &AppHandle, name: &str, ptt: bool) {
        let kind = if ptt { "Walkie-talkie call" } else { "Voice call" };
        let xml = format!(
            r#"<toast launch="call:open" scenario="incomingCall"><visual><binding template="ToastGeneric"><text>{n}</text><text>Incoming {k}</text></binding></visual><actions><action content="Decline" arguments="call:decline" activationType="foreground"/><action content="Answer" arguments="call:answer" activationType="foreground"/></actions><audio src="ms-winsoundevent:Notification.Looping.Call" loop="true"/></toast>"#,
            n = escape(name),
            k = kind.to_lowercase(),
        );
        let _ = show(&xml, "call", "calls");
    }

    /// A Ring or an SOS. The "alarm" scenario stays on screen until it is answered and passes Do Not
    /// Disturb; the app makes the sound itself. With loud alerts off, it is like a message.
    pub fn alert(_app: &AppHandle, a: &LoudAlert) {
        let sos = a.kind == AlertKind::Sos;
        let arg = |action: &str| escape(&format!("alert:{action}:{}:{}", a.id, a.peer_id));
        let (title, body) = if sos {
            (format!("SOS from {}", a.name), "They need help. Click to see where they are.")
        } else {
            (format!("{} is ringing this device", a.name), "So that you or this device can be found.")
        };
        let button = |label: &str, action: &str| {
            format!(r#"<action content="{label}" arguments="{}" activationType="foreground"/>"#, arg(action))
        };
        let buttons = if sos { button("On my way", "onmyway") + &button("Silence", "silence") } else { button("Stop", "stop") };
        let (scenario, sound) = if a.loud { (r#" scenario="alarm""#, r#"<audio silent="true"/>"#) } else { ("", "") };
        let xml = format!(
            r#"<toast launch="{open}"{scenario}><visual><binding template="ToastGeneric"><text>{t}</text><text>{body}</text></binding></visual><actions>{buttons}</actions>{sound}</toast>"#,
            open = arg("open"),
            t = escape(&title),
        );
        let _ = show(&xml, &alert_tag(&a.peer_id, a.id), "alerts");
    }

    fn alert_tag(peer_id: &str, id: u32) -> String {
        tag(&format!("{id}x{peer_id}"))
    }

    pub fn clear_alert(_app: &AppHandle, peer_id: &str, id: u32) {
        remove(&alert_tag(peer_id, id), "alerts");
    }

    fn remove(tag: &str, group: &str) {
        if let Ok(h) = ToastNotificationManager::History() {
            let _ = h.RemoveGroupedTagWithId(&HSTRING::from(tag), &HSTRING::from(group), &HSTRING::from(APP_ID));
        }
    }

    pub fn clear_call(_app: &AppHandle) {
        remove("call", "calls");
    }

    pub fn clear(_app: &AppHandle, key: &str) {
        remove(&tag(key), "messages");
    }

    /// Someone wants to send files (`request` is its id), or how a transfer ended.
    pub fn quick_share(_app: &AppHandle, title: &str, body: &str, request: Option<u64>) {
        let actions = request.map_or_else(String::new, |id| {
            format!(
                r#"<actions><action content="Accept" arguments="quickshare:accept:{id}" activationType="foreground"/><action content="Decline" arguments="quickshare:decline:{id}" activationType="foreground"/></actions>"#
            )
        });
        let xml = format!(
            r#"<toast launch="quickshare:open"><visual><binding template="ToastGeneric"><text>{t}</text><text>{b}</text></binding></visual>{actions}</toast>"#,
            t = escape(title),
            b = escape(body),
        );
        let _ = show(&xml, "quickshare", "quickshare");
    }

    pub fn clear_quick_share(_app: &AppHandle) {
        remove("quickshare", "quickshare");
    }
}

pub use imp::*;
