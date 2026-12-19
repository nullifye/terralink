//! A shared location travels as the last line of a message's text:
//!
//! ```text
//! Need water, two injured
//! 📍 3.07381, 101.51833 ±12 m
//! ```
//!
//! Keeping it in the text means it is covered by the Emergency Broadcast signature, needs no
//! protocol change, and older builds show it as a readable line.

use crate::TerraLinkError;

const PIN: &str = "📍";
/// What an Emergency message says when only a location was shared.
const LOCATION_ONLY: &str = "Sharing my location";
const MAX_ACCURACY_M: u32 = 99_999;
const EARTH_RADIUS_M: f64 = 6_371_008.8;

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct SharedLocation {
    pub latitude: f64,
    pub longitude: f64,
    /// Horizontal accuracy (radius), when the device reported one.
    pub accuracy_m: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct LocatedText {
    /// The message without its location line.
    pub body: String,
    pub location: Option<SharedLocation>,
}

pub(crate) fn valid(lat: f64, lon: f64) -> bool {
    lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)
}

/// The text with a location line appended (an empty text becomes "Sharing my location").
pub fn with_location(
    text: String,
    latitude: f64,
    longitude: f64,
    accuracy_m: Option<f64>,
) -> Result<String, TerraLinkError> {
    if !valid(latitude, longitude) {
        return Err(TerraLinkError::InvalidInput);
    }
    let body = text.trim();
    let body = if body.is_empty() { LOCATION_ONLY } else { body };
    let mut line = format!("{PIN} {latitude:.5}, {longitude:.5}");
    if let Some(a) = accuracy_m.filter(|a| a.is_finite() && *a >= 0.0) {
        line.push_str(&format!(" ±{} m", (a.round() as u64).min(MAX_ACCURACY_M as u64)));
    }
    Ok(format!("{body}\n{line}"))
}

fn parse_line(line: &str) -> Option<SharedLocation> {
    let rest = line.trim().strip_prefix(PIN)?.trim();
    let (coords, accuracy) = match rest.split_once('±') {
        Some((c, a)) => (c, Some(a)),
        None => (rest, None),
    };
    let (lat, lon) = coords.split_once(',')?;
    let (latitude, longitude) = (lat.trim().parse::<f64>().ok()?, lon.trim().parse::<f64>().ok()?);
    if !valid(latitude, longitude) {
        return None;
    }
    let accuracy_m = match accuracy {
        Some(a) => Some(a.trim().strip_suffix('m')?.trim().parse::<u32>().ok()?.min(MAX_ACCURACY_M)),
        None => None,
    };
    Some(SharedLocation { latitude, longitude, accuracy_m })
}

/// Splits a message into its body and the location on its last line, if any. A line that does
/// not parse stays in the body as ordinary text.
pub fn split_location(text: String) -> LocatedText {
    let trimmed = text.trim_end();
    let (body, last) = match trimmed.rsplit_once('\n') {
        Some((b, l)) => (b.trim_end(), l),
        None => ("", trimmed),
    };
    match parse_line(last) {
        Some(location) => LocatedText { body: body.to_string(), location: Some(location) },
        None => LocatedText { body: text, location: None },
    }
}

/// Great-circle distance in metres and initial bearing in degrees (0 = north).
fn distance_bearing(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> (f64, f64) {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    let d = 2.0 * EARTH_RADIUS_M * h.sqrt().min(1.0).asin();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    (d, (y.atan2(x).to_degrees() + 360.0) % 360.0)
}

/// "350 m NE of you", "4.2 km S of you", or "Right here" when within the fix's accuracy.
pub fn location_from_you(my_latitude: f64, my_longitude: f64, location: SharedLocation) -> String {
    let (d, bearing) = distance_bearing(my_latitude, my_longitude, location.latitude, location.longitude);
    let near = (location.accuracy_m.unwrap_or(0) as f64).max(25.0);
    if d <= near {
        return "Right here".into();
    }
    const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    let point = POINTS[((bearing / 45.0).round() as usize) % 8];
    let dist = if d < 1000.0 {
        format!("{} m", ((d / 10.0).round() * 10.0) as u64)
    } else if d < 10_000.0 {
        format!("{:.1} km", d / 1000.0)
    } else {
        format!("{} km", (d / 1000.0).round() as u64)
    };
    format!("{dist} {point} of you")
}

/// A message's text for notifications and previews: the location line becomes "📍 Location".
pub fn location_preview(text: String) -> String {
    let split = split_location(text.clone());
    match split.location {
        None => text,
        Some(_) if split.body.is_empty() => format!("{PIN} Location"),
        Some(_) => format!("{} · {PIN} Location", split.body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(latitude: f64, longitude: f64, accuracy_m: Option<u32>) -> SharedLocation {
        SharedLocation { latitude, longitude, accuracy_m }
    }

    #[test]
    fn round_trip() {
        let t = with_location("Need water\n".into(), 3.0738123, 101.5183349, Some(12.4)).unwrap();
        assert_eq!(t, "Need water\n📍 3.07381, 101.51833 ±12 m");
        let s = split_location(t);
        assert_eq!(s.body, "Need water");
        assert_eq!(s.location, Some(loc(3.07381, 101.51833, Some(12))));
    }

    #[test]
    fn without_accuracy_negative_and_empty_body() {
        let t = with_location("  ".into(), -33.85678, -151.21529, None).unwrap();
        assert_eq!(t, "Sharing my location\n📍 -33.85678, -151.21529");
        let s = split_location(t);
        assert_eq!(s.body, "Sharing my location");
        assert_eq!(s.location, Some(loc(-33.85678, -151.21529, None)));
        // A bare location line has an empty body.
        assert_eq!(split_location("📍 1, 2".into()).body, "");
        // Huge accuracy values are capped.
        assert!(with_location("x".into(), 0.0, 0.0, Some(1e9)).unwrap().ends_with("±99999 m"));
    }

    #[test]
    fn rejects_bad_values() {
        assert!(with_location("x".into(), 91.0, 0.0, None).is_err());
        assert!(with_location("x".into(), 0.0, -181.0, None).is_err());
        assert!(with_location("x".into(), f64::NAN, 0.0, None).is_err());
        for t in [
            "hi\n📍 95, 10",
            "hi\n📍 abc, 10",
            "hi\n📍 10",
            "hi\n📍 1, 2 ±x m",
            "hi\n📍 1, 2 ±5",
            "hi\nat 📍 1, 2",
            "📍 1, 2\nthen I moved",
        ] {
            let s = split_location(t.into());
            assert_eq!((s.body.as_str(), s.location), (t, None), "{t}");
        }
    }

    #[test]
    fn distance_and_direction() {
        let here = (3.0, 101.0);
        // 0.01° of latitude ≈ 1.1 km.
        assert_eq!(location_from_you(here.0, here.1, loc(3.01, 101.0, None)), "1.1 km N of you");
        assert_eq!(location_from_you(here.0, here.1, loc(2.997, 101.003, None)), "470 m SE of you");
        assert_eq!(location_from_you(here.0, here.1, loc(3.0, 100.8, None)), "22 km W of you");
        assert_eq!(location_from_you(here.0, here.1, loc(3.0001, 101.0, None)), "Right here");
        // Within the shared fix's accuracy counts as here too.
        assert_eq!(location_from_you(here.0, here.1, loc(3.001, 101.0, Some(200))), "Right here");
    }

    #[test]
    fn preview() {
        assert_eq!(location_preview("Need water\n📍 1, 2 ±5 m".into()), "Need water · 📍 Location");
        assert_eq!(location_preview("📍 1, 2".into()), "📍 Location");
        assert_eq!(location_preview("plain".into()), "plain");
    }
}
