// TerraLink for Windows: a Tauri shell around the shared Rust core. The core does the mesh,
// crypto, storage and calls; this crate supplies the window, call audio and voice-message
// recording, system status (network, battery, sound), notifications, location, the Bluetooth
// beacon, LoRa radios, Ring and SOS, Quick Share and updates. It also runs on macOS for development, where the Windows-only services are stubs.
#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

mod alert;
mod audio;
// The beacon codec is used only by the Windows beacon (and the tests) elsewhere.
#[cfg_attr(not(windows), allow(dead_code))]
mod ble;
#[cfg_attr(not(windows), allow(dead_code))]
mod ble_links;
mod commands;
mod events;
mod location;
mod login;
mod lora;
mod quick_share;
#[cfg(windows)]
mod quick_share_ble;
#[cfg_attr(not(windows), allow(dead_code))]
mod quick_share_near;
#[cfg(windows)]
mod quick_share_wifi;
mod setup;
mod system;
mod toast;
mod updater;
mod voice;

use std::sync::Mutex;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, RunEvent, WindowEvent,
};

/// The port TerraLink listens on (the same on every platform). `TERRALINK_PORT` overrides it, so a
/// development copy can run next to the Mac app on one machine.
pub fn listen_port() -> u16 {
    std::env::var("TERRALINK_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(45001)
}

/// State shared by commands and core callbacks.
#[derive(Default)]
pub struct AppState {
    pub audio: Mutex<audio::Audio>,
    pub location: location::Cache,
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open TerraLink", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("TerraLink")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn main() {
    // Not `args()`, which stops the app at a file name that isn't valid Unicode.
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    if args.iter().any(|a| a == "--version") {
        println!("TerraLink {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    updater::after_update();
    login::refresh();
    // Started at login: TerraLink waits in the tray.
    let background = args.iter().any(|a| a == login::BACKGROUND);
    toast::set_app_id();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some(share) = app.try_state::<quick_share::QuickShare>() {
                share.take_args(app, &args);
            }
            show_main(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            commands::start,
            login::login_get,
            login::login_set,
            commands::identity,
            commands::list_peers,
            commands::known_peers,
            commands::set_display_name,
            commands::set_beacon_interval,
            commands::register_peer,
            commands::pin_site,
            commands::unpin_site,
            commands::pinned_sites,
            commands::history,
            commands::history_before,
            commands::history_from,
            commands::search,
            commands::unread_counts,
            commands::mark_read,
            commands::send,
            commands::retry,
            commands::set_trusted,
            commands::set_blocked,
            commands::set_verified,
            commands::trusted_only,
            commands::set_trusted_only,
            commands::read_receipts,
            commands::set_read_receipts,
            commands::peer_details,
            commands::list_groups,
            commands::get_group,
            commands::create_group,
            commands::add_group_members,
            commands::remove_group_member,
            commands::rename_group,
            commands::leave_group,
            commands::delete_group,
            commands::send_group_message,
            commands::group_history,
            commands::group_history_before,
            commands::mark_group_read,
            commands::start_call,
            commands::start_group_call,
            commands::accept_call,
            commands::reject_call,
            commands::end_call,
            commands::set_ptt,
            commands::set_muted,
            commands::call_stats,
            commands::voice_start,
            commands::voice_cancel,
            commands::voice_send,
            commands::voice_clip,
            commands::delete_message,
            commands::delete_conversation,
            commands::delete_group_history,
            commands::delete_emergency_history,
            commands::message_info,
            commands::ping_peer,
            commands::mailbox_usage,
            commands::set_mailbox_enabled,
            commands::avatar,
            commands::set_avatar,
            commands::relative_time,
            commands::location_from_you,
            commands::current_location,
            commands::connectivity,
            commands::accent_color,
            commands::notify_message,
            commands::clear_notifications,
            commands::app_version,
            commands::open_url,
            commands::diagnostics,
            commands::radio_status,
            commands::lora_state,
            commands::lora_scan,
            commands::lora_connect,
            commands::lora_forget,
            commands::lora_pin,
            commands::bluetooth_state,
            commands::setup_status,
            commands::update_check,
            commands::update_is_newer,
            commands::update_downloaded,
            commands::update_download,
            commands::update_cancel,
            commands::update_install,
            alert::active_sos,
            alert::send_sos,
            alert::send_sos_location,
            alert::end_sos,
            alert::location_allowed,
            alert::ring_peer,
            alert::stop_ring,
            alert::shown_alerts,
            alert::answer_alert,
            alert::loud_alerts,
            alert::set_loud_alerts,
            quick_share::quick_share_default_name,
            quick_share::quick_share_receive,
            quick_share::quick_share_hide,
            quick_share::quick_share_stop,
            quick_share::quick_share_answer,
            quick_share::quick_share_cancel,
            quick_share::quick_share_pick,
            quick_share::quick_share_describe,
            quick_share::quick_share_clipboard,
            quick_share::quick_share_about,
            quick_share::quick_share_shared,
            quick_share::quick_share_look,
            quick_share::quick_share_look_away,
            quick_share::quick_share_code,
            quick_share::quick_share_wifi_need,
            quick_share::quick_share_send,
            quick_share::quick_share_show,
            quick_share::quick_share_open,
            quick_share::quick_share_awake,
            quick_share::quick_share_notify,
            quick_share::quick_share_clear_notification,
        ])
        .setup(move |app| {
            toast::register(app.handle());
            let share = quick_share::QuickShare::new(app.handle().clone());
            share.take_args(app.handle(), &args);
            app.manage(share);
            quick_share::add_to_send_menu();
            quick_share::forget_pictures();
            tray(app)?;
            // The window starts hidden (tauri.conf.json), so a start at login shows nothing.
            if !background {
                show_main(app.handle());
            }
            alert::start(app.handle().clone());
            system::start(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps TerraLink running in the tray, so messages still arrive.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("TerraLink could not start");
    app.run(|app, event| {
        if let RunEvent::Exit = event {
            alert::stop();
            app.state::<AppState>().audio.lock().unwrap().stop();
            voice::cancel();
            app.state::<quick_share::QuickShare>().stop();
            lora::stop();
            // It says goodbye on the Bluetooth links, so they go after it.
            terralink_core::stop_node();
            ble::stop();
        }
    });
}
