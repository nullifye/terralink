//! What the setup check shows: whether Windows lets TerraLink do each thing it needs, so the
//! UI can say what is ready and open the right Settings page for the rest.

use crate::{ble, system};
use serde::Serialize;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatus {
    pub network: system::Connectivity,
    pub bluetooth: ble::BluetoothState,
    /// "allowed", "blocked", "missing" (no rule yet), "off" (firewall off) or "unknown".
    pub firewall: String,
    pub microphone: bool,
    pub location: bool,
    pub notifications: bool,
}

pub fn status() -> SetupStatus {
    SetupStatus {
        network: system::connectivity(),
        bluetooth: ble::state(),
        firewall: imp::firewall(),
        microphone: imp::consent("microphone"),
        location: imp::consent("location"),
        notifications: imp::notifications(),
    }
}

pub fn location_allowed() -> bool {
    imp::consent("location")
}

#[cfg(not(windows))]
mod imp {
    pub fn firewall() -> String {
        "unknown".into()
    }
    pub fn consent(_what: &str) -> bool {
        true
    }
    pub fn notifications() -> bool {
        true
    }
}

#[cfg(windows)]
mod imp {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, INetFwRule, NetFwPolicy2, NET_FW_ACTION_ALLOW, NET_FW_ACTION_BLOCK, NET_FW_PROFILE2_PRIVATE,
        NET_FW_RULE_DIR_IN,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IDispatch, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::System::Ole::IEnumVARIANT;
    use windows::Win32::System::Variant::VARIANT;
    use windows::UI::Notifications::{NotificationSetting, ToastNotificationManager};
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    /// Looks for an inbound rule for this exe that covers Private networks.
    pub fn firewall() -> String {
        let Ok(exe) = std::env::current_exe() else { return "unknown".into() };
        let exe = exe.to_string_lossy().to_lowercase();
        let result = unsafe {
            (|| -> windows::core::Result<String> {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
                if !policy.get_FirewallEnabled(NET_FW_PROFILE2_PRIVATE)?.as_bool() {
                    return Ok("off".into());
                }
                let rules = policy.Rules()?;
                let items: IEnumVARIANT = rules._NewEnum()?.cast()?;
                let (mut allowed, mut blocked) = (false, false);
                loop {
                    let mut v = [VARIANT::default()];
                    let mut fetched = 0u32;
                    let _ = items.Next(&mut v, &mut fetched);
                    if fetched == 0 {
                        break;
                    }
                    let Ok(disp) = IDispatch::try_from(&v[0]) else { continue };
                    let Ok(rule) = disp.cast::<INetFwRule>() else { continue };
                    let app = rule.ApplicationName().map(|b| b.to_string().to_lowercase()).unwrap_or_default();
                    if app != exe
                        || rule.Direction()? != NET_FW_RULE_DIR_IN
                        || !rule.Enabled()?.as_bool()
                        || rule.Profiles()? & NET_FW_PROFILE2_PRIVATE.0 == 0
                    {
                        continue;
                    }
                    let action = rule.Action()?;
                    if action == NET_FW_ACTION_BLOCK {
                        blocked = true;
                    } else if action == NET_FW_ACTION_ALLOW {
                        allowed = true;
                    }
                }
                // Windows applies a block rule over an allow rule.
                Ok(if blocked { "blocked" } else if allowed { "allowed" } else { "missing" }.into())
            })()
        };
        result.unwrap_or_else(|_| "unknown".into())
    }

    /// Windows privacy switches for a capability ("microphone", "location"): the device-wide
    /// switch, the user's switch and "Let desktop apps access …". A missing value means allowed.
    pub fn consent(what: &str) -> bool {
        let path = format!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\{what}");
        let denied = |root: RegKey, sub: &str| {
            root.open_subkey(sub)
                .and_then(|k| k.get_value::<String, _>("Value"))
                .map(|v| v.eq_ignore_ascii_case("Deny"))
                .unwrap_or(false)
        };
        !(denied(RegKey::predef(HKEY_LOCAL_MACHINE), &path)
            || denied(RegKey::predef(HKEY_CURRENT_USER), &path)
            || denied(RegKey::predef(HKEY_CURRENT_USER), &format!("{path}\\NonPackaged")))
    }

    pub fn notifications() -> bool {
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(crate::toast::APP_ID))
            .and_then(|n| n.Setting())
            .map(|s| s == NotificationSetting::Enabled)
            .unwrap_or(true)
    }
}
