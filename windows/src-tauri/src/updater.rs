//! Updates from GitHub Releases, as on the Mac and Android: one plain HTTPS request for the
//! latest release, nothing about the user or their peers. The exe is portable, so it can update
//! itself: the new exe is downloaded next to the running one, and on restart the running exe is
//! renamed to `.old` (Windows allows that), the new one takes its name and starts, and the old
//! one is deleted on the next start. Where the folder isn't writable (Program Files), the new
//! exe goes to Downloads instead and the user swaps it by hand.

use serde::Serialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

pub const REPO: &str = "nullifye/terralink";
const ASSET_SUFFIX: &str = "-windows-x64.exe";

#[derive(Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page_url: String,
    pub url: String,
    pub name: String,
    pub size: u64,
    /// Newer than this app.
    #[serde(default)]
    pub newer: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Downloaded {
    pub path: String,
    /// Next to the running exe, so "Restart to update" can swap it in.
    pub installable: bool,
}

static CANCEL: AtomicBool = AtomicBool::new(false);

fn agent() -> Result<ureq::Agent, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    Ok(ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent("TerraLink-Windows")
        .build())
}

fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(403 | 429, _) => "GitHub is rate-limiting update checks; try again later".into(),
        ureq::Error::Status(code, _) => format!("GitHub returned HTTP {code}"),
        ureq::Error::Transport(t) => match t.kind() {
            ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed => {
                "No internet connection. Updates need internet; messaging doesn't.".into()
            }
            ureq::ErrorKind::Io => "GitHub didn't answer in time".into(),
            _ => t.to_string(),
        },
    }
}

/// Dotted numeric versions ("0.4.10" > "0.4.9"); missing parts count as 0.
pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split(['.', '-', '+'])
            .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0))
            .collect()
    };
    let (x, y) = (parts(a), parts(b));
    for i in 0..x.len().max(y.len()) {
        let (l, r) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if l != r {
            return l.cmp(&r);
        }
    }
    std::cmp::Ordering::Equal
}

pub fn parse(json: &serde_json::Value) -> Option<Release> {
    let tag = json["tag_name"].as_str()?;
    let version = tag.trim_start_matches('v').to_string();
    let asset = json["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(ASSET_SUFFIX)))?;
    if version.is_empty() {
        return None;
    }
    Some(Release {
        notes: json["body"].as_str().unwrap_or("").trim().to_string(),
        page_url: json["html_url"].as_str().unwrap_or("").to_string(),
        url: asset["browser_download_url"].as_str()?.to_string(),
        name: asset["name"].as_str()?.to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        newer: compare(&version, env!("CARGO_PKG_VERSION")).is_gt(),
        version,
    })
}

/// The latest release with a Windows exe (None when there is none yet).
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    match agent()?.get(&url).set("Accept", "application/vnd.github+json").call() {
        Ok(r) => {
            let json: serde_json::Value = r.into_json().map_err(|e| e.to_string())?;
            Ok(parse(&json))
        }
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(e) => Err(describe(e)),
    }
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| e.to_string())
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".terralink-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

fn downloads_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Downloads")
}

/// Where a release's exe is saved: next to this exe when that folder is writable.
fn target(release: &Release) -> Result<(PathBuf, bool), String> {
    let exe = current_exe()?;
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    Ok(if writable(&dir) { (dir.join(&release.name), true) } else { (downloads_dir().join(&release.name), false) })
}

/// The release's exe, when it is already downloaded in full.
pub fn downloaded(release: &Release) -> Option<Downloaded> {
    let (path, installable) = target(release).ok()?;
    let size = std::fs::metadata(&path).ok()?.len();
    (release.size == 0 || size == release.size)
        .then(|| Downloaded { path: path.to_string_lossy().into_owned(), installable })
}

/// Downloads the release's exe, emitting "update-progress" (0–1) as it goes.
pub fn download(app: &AppHandle, release: &Release) -> Result<Downloaded, String> {
    CANCEL.store(false, Ordering::SeqCst);
    let (path, installable) = target(release)?;
    let part = path.with_extension("part");
    let response = agent()?.get(&release.url).call().map_err(describe)?;
    let total = response.header("Content-Length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(release.size);
    let mut reader = response.into_reader();
    let mut file = std::fs::File::create(&part).map_err(|e| format!("Could not save the update: {e}"))?;
    let (mut done, mut last) = (0u64, -1i64);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if CANCEL.load(Ordering::SeqCst) {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err("Download cancelled".into());
        }
        let n = reader.read(&mut buf).map_err(|_| "Download failed: the connection dropped".to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Could not save the update: {e}"))?;
        done += n as u64;
        if let Some(pct) = (done * 100).checked_div(total).map(|p| p as i64) {
            if pct != last {
                last = pct;
                let _ = app.emit("update-progress", done as f64 / total as f64);
            }
        }
    }
    drop(file);
    if release.size > 0 && done != release.size {
        let _ = std::fs::remove_file(&part);
        return Err("Download was incomplete".into());
    }
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&part, &path).map_err(|e| format!("Could not save the update: {e}"))?;
    Ok(Downloaded { path: path.to_string_lossy().into_owned(), installable })
}

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// Swaps the downloaded exe in and starts it; the caller then quits.
pub fn install(path: &str) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err("Updates install only in the release build".into());
    }
    let exe = current_exe()?;
    let new = PathBuf::from(path);
    if new.parent() != exe.parent() {
        return Err("The update is in Downloads: replace TerraLink.exe with it by hand".into());
    }
    let old = exe.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("Could not replace TerraLink: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("Could not replace TerraLink: {e}"));
    }
    std::process::Command::new(&exe)
        .arg("--updated")
        .arg(std::process::id().to_string())
        .spawn()
        .map_err(|e| format!("Could not start the new TerraLink: {e}"))?;
    Ok(())
}

/// At startup: after an update, wait for the old process to quit (so the single-instance check
/// doesn't hand over to it), then delete the old exe.
pub fn after_update() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pid) = args.iter().position(|a| a == "--updated").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok()) {
        wait_for_exit(pid);
    }
    if let Ok(exe) = current_exe() {
        let old = exe.with_extension("exe.old");
        if old.exists() {
            let _ = std::fs::remove_file(old);
        }
    }
}

#[cfg(windows)]
fn wait_for_exit(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 10_000);
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
fn wait_for_exit(_pid: u32) {
    std::thread::sleep(Duration::from_secs(1));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::*;

    #[test]
    fn versions() {
        assert_eq!(compare("0.5.10", "0.5.9"), Greater);
        assert_eq!(compare("v0.5.4", "0.5.4"), Equal);
        assert_eq!(compare("0.5", "0.5.1"), Less);
    }

    #[test]
    fn picks_the_windows_asset() {
        let json = serde_json::json!({
            "tag_name": "v0.5.5",
            "body": "What's new",
            "html_url": "https://github.com/nullifye/terralink/releases/tag/v0.5.5",
            "assets": [
                { "name": "TerraLink-0.5.5-macOS.dmg", "browser_download_url": "https://x/dmg", "size": 10 },
                { "name": "TerraLink-0.5.5-windows-x64.exe", "browser_download_url": "https://x/exe", "size": 20 }
            ]
        });
        let r = parse(&json).unwrap();
        assert_eq!(r.version, "0.5.5");
        assert_eq!(r.url, "https://x/exe");
        assert_eq!(r.size, 20);
        let none = serde_json::json!({ "tag_name": "v0.5.3", "assets": [] });
        assert_eq!(parse(&none), None);
    }
}
