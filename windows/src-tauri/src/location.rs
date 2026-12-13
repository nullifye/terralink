//! The PC's position for "Share my location", from Windows location services (GPS hardware where
//! present, otherwise Wi-Fi positioning). Asked for only when someone taps the pin.

use serde::Serialize;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FixResult {
    pub latitude: f64,
    pub longitude: f64,
    pub accuracy: Option<f64>,
}

/// The last fix, for "1.2 km NE of you" (used while it is under 10 minutes old).
#[derive(Default)]
pub struct Cache(Mutex<Option<(FixResult, Instant)>>);

impl Cache {
    pub fn remember(&self, fix: FixResult) {
        *self.0.lock().unwrap() = Some((fix, Instant::now()));
    }

    pub fn recent(&self) -> Option<FixResult> {
        let g = self.0.lock().unwrap();
        g.as_ref().filter(|(_, at)| at.elapsed() <= Duration::from_secs(600)).map(|(f, _)| *f)
    }
}

/// Errors are one word the UI words: "denied" (location is off for desktop apps or this app),
/// "unavailable" (no fix in time).
pub async fn current() -> Result<FixResult, String> {
    tauri::async_runtime::spawn_blocking(fix_now).await.map_err(|_| "unavailable".to_string())?
}

#[cfg(windows)]
fn fix_now() -> Result<FixResult, String> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};
    use windows::Foundation::TimeSpan;

    let access = Geolocator::RequestAccessAsync().and_then(|op| op.get()).map_err(|_| "denied".to_string())?;
    if access != GeolocationAccessStatus::Allowed {
        return Err("denied".into());
    }
    let locator = Geolocator::new().map_err(|_| "unavailable".to_string())?;
    // TimeSpan counts 100 ns units: accept a fix up to 2 minutes old, wait up to 30 seconds.
    let max_age = TimeSpan { Duration: 2 * 60 * 10_000_000 };
    let timeout = TimeSpan { Duration: 30 * 10_000_000 };
    let pos = locator
        .GetGeopositionAsyncWithAgeAndTimeout(max_age, timeout)
        .and_then(|op| op.get())
        .map_err(|e| if e.code().0 as u32 == 0x8007_0005 { "denied".to_string() } else { "unavailable".to_string() })?;
    let coord = pos.Coordinate().map_err(|_| "unavailable".to_string())?;
    let p = coord.Point().and_then(|p| p.Position()).map_err(|_| "unavailable".to_string())?;
    let accuracy = coord.Accuracy().ok().filter(|a| a.is_finite() && *a >= 0.0);
    Ok(FixResult { latitude: p.Latitude, longitude: p.Longitude, accuracy })
}

#[cfg(not(windows))]
fn fix_now() -> Result<FixResult, String> {
    Err("unavailable".into())
}
