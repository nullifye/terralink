//! "Open at login": the user's own Run value in the registry starts TerraLink with Windows, in
//! the tray, without its window. The value itself is the setting. The exe is portable and an
//! update can put it elsewhere, so at every start the value is pointed at the running exe.

use std::path::Path;

/// The value's name under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
#[cfg_attr(not(windows), allow(dead_code))]
const NAME: &str = "TerraLink";
/// Started this way, TerraLink stays in the tray.
pub const BACKGROUND: &str = "--background";

/// What Windows runs at login.
#[cfg_attr(not(windows), allow(dead_code))]
fn command_line(exe: &Path) -> String {
    format!("\"{}\" {BACKGROUND}", exe.display())
}

#[cfg(windows)]
mod imp {
    use super::*;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn key(write: bool) -> std::io::Result<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN, if write { KEY_READ | KEY_SET_VALUE } else { KEY_READ })
    }

    pub fn enabled() -> bool {
        key(false).and_then(|k| k.get_value::<String, _>(NAME)).is_ok()
    }

    pub fn set(on: bool) -> Result<(), String> {
        let k = key(true).map_err(|e| format!("Couldn't change the login items: {e}"))?;
        if on {
            let exe = std::env::current_exe().map_err(|e| format!("Couldn't find TerraLink's exe: {e}"))?;
            k.set_value(NAME, &command_line(&exe)).map_err(|e| format!("Couldn't add TerraLink to the login items: {e}"))
        } else {
            match k.delete_value(NAME) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Couldn't remove TerraLink from the login items: {e}")),
                _ => Ok(()),
            }
        }
    }

    pub fn refresh() {
        let Ok(exe) = std::env::current_exe() else { return };
        let want = command_line(&exe);
        if let Ok(k) = key(true) {
            if k.get_value::<String, _>(NAME).is_ok_and(|now| now != want) {
                let _ = k.set_value(NAME, &want);
            }
        }
    }
}

/// Elsewhere (development on a Mac) the setting only lives while the app runs.
#[cfg(not(windows))]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ON: AtomicBool = AtomicBool::new(false);
    pub fn enabled() -> bool {
        ON.load(Ordering::Relaxed)
    }
    pub fn set(on: bool) -> Result<(), String> {
        ON.store(on, Ordering::Relaxed);
        Ok(())
    }
    pub fn refresh() {}
}

/// Points the Run value at this exe, if the setting is on.
pub fn refresh() {
    imp::refresh()
}

#[tauri::command]
pub fn login_get() -> bool {
    imp::enabled()
}

#[tauri::command]
pub fn login_set(on: bool) -> Result<bool, String> {
    imp::set(on)?;
    Ok(imp::enabled())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exe_is_quoted_and_starts_in_the_tray() {
        let exe = Path::new(r"C:\Users\Aisyah\Downloads\TerraLink 1.3.2.exe");
        assert_eq!(command_line(exe), format!("\"{}\" --background", exe.display()));
    }
}
