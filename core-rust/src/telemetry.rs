//! Peer telemetry maths: RSSI smoothing, RSSI→distance, RTT smoothing and safety numbers.
//!
//! Everything here is allocation-free except `safety_number`, which builds one short string
//! on demand when the user opens a peer's info screen.

use blake2::{Blake2s256, Digest};

/// Sentinel for "no RSSI reading".
pub const RSSI_UNKNOWN: i16 = -127;

/// Exponential Moving Average (EMA) smoothing factor (0.0 - 1.0).
/// 0.3 dampens sudden multipath spikes while staying responsive to movement.
const EMA_ALPHA: f32 = 0.30;

/// Reference RSSI at 1 metre for typical smartphone BLE radios (calibrate per device pair).
pub const TX_POWER_1M_DBM: f32 = -59.0;

/// Environmental path-loss exponent (2.0 = open air, 2.7 = mixed indoor/outdoor).
pub const PATH_LOSS_EXPONENT: f32 = 2.7;

const RTT_ALPHA: f32 = 0.3;
const SAFETY_CONTEXT: &[u8] = b"TL-safety-v1";

fn is_valid(dbm: i16) -> bool {
    dbm > RSSI_UNKNOWN && dbm < 0
}

/// EMA-smooths a new RSSI sample against the previous smoothed value.
pub fn smooth_rssi(prev_dbm: i16, new_dbm: i16) -> i16 {
    if !is_valid(new_dbm) {
        return prev_dbm;
    }
    if !is_valid(prev_dbm) {
        return new_dbm.clamp(-120, -10);
    }
    let smoothed = EMA_ALPHA * f32::from(new_dbm) + (1.0 - EMA_ALPHA) * f32::from(prev_dbm);
    smoothed.round().clamp(-120.0, -10.0) as i16
}

/// Log-distance path loss: d = 10 ^ ((TxPower - RSSI) / (10 * N)).
/// Returns -1.0 when unknown; otherwise clamped to 0.5–250 m, one decimal.
pub fn rssi_to_meters(rssi_dbm: i16) -> f32 {
    if !is_valid(rssi_dbm) {
        return -1.0;
    }
    let exponent = (TX_POWER_1M_DBM - f32::from(rssi_dbm)) / (10.0 * PATH_LOSS_EXPONENT);
    let meters = 10.0_f32.powf(exponent);
    (meters.clamp(0.5, 250.0) * 10.0).round() / 10.0
}

/// Coarse distance bucket used to decide whether a UI update is worthwhile
/// (mirrors the display rounding: <1 m, whole metres under 10 m, then 5 m steps).
pub fn distance_bucket(meters: f32) -> i32 {
    if meters < 0.0 {
        -1
    } else if meters < 1.0 {
        0
    } else if meters < 10.0 {
        meters.round() as i32
    } else {
        10 + (meters / 5.0).round() as i32
    }
}

/// EMA for round-trip times in milliseconds.
pub fn smooth_rtt(prev_ms: Option<f32>, sample_ms: f32) -> f32 {
    match prev_ms {
        Some(p) if p > 0.0 => RTT_ALPHA * sample_ms + (1.0 - RTT_ALPHA) * p,
        _ => sample_ms,
    }
}

/// 30-digit safety number (6 groups of 5) shared by both peers: BLAKE2s over the two
/// Ed25519 identity keys in sorted order, so A↔B and B↔A produce the same digits.
pub fn safety_number(a: &[u8; 32], b: &[u8; 32]) -> String {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let mut h = Blake2s256::new();
    h.update(SAFETY_CONTEXT);
    h.update(lo);
    h.update(hi);
    let digest = h.finalize();
    let mut out = String::with_capacity(35);
    for (i, chunk) in digest.chunks(5).take(6).enumerate() {
        // 5 bytes → 40-bit integer → 5 decimal digits.
        let v = chunk.iter().fold(0u64, |acc, &x| (acc << 8) | u64::from(x)) % 100_000;
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{v:05}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_first_sample_and_convergence() {
        assert_eq!(smooth_rssi(RSSI_UNKNOWN, -70), -70);
        let mut v = -70;
        for _ in 0..30 {
            v = smooth_rssi(v, -50);
        }
        assert!((-51..=-50).contains(&v), "{v}");
        // A single spike moves the estimate only partway.
        assert_eq!(smooth_rssi(-70, -40), -61);
        // Invalid samples keep the previous value.
        assert_eq!(smooth_rssi(-70, 0), -70);
        assert_eq!(smooth_rssi(-70, RSSI_UNKNOWN), -70);
    }

    #[test]
    fn distance_is_monotonic_and_clamped() {
        assert_eq!(rssi_to_meters(RSSI_UNKNOWN), -1.0);
        assert_eq!(rssi_to_meters(0), -1.0);
        assert!((rssi_to_meters(-59) - 1.0).abs() < 0.05);
        let mut last = 0.0;
        for dbm in (-110..=-30).rev() {
            let m = rssi_to_meters(dbm);
            assert!(m >= last, "{dbm}: {m} < {last}");
            last = m;
        }
        assert_eq!(rssi_to_meters(-20), 0.5);
        assert!(rssi_to_meters(-120) > 150.0); // weakest valid reading → far
    }

    #[test]
    fn buckets_follow_display_rounding() {
        assert_eq!(distance_bucket(-1.0), -1);
        assert_eq!(distance_bucket(0.6), 0);
        assert_eq!(distance_bucket(3.4), 3);
        assert_eq!(distance_bucket(3.6), 4);
        assert_eq!(distance_bucket(14.0), distance_bucket(16.0)); // both "~15 m"
        assert_ne!(distance_bucket(15.0), distance_bucket(20.0));
    }

    #[test]
    fn rtt_ema() {
        assert_eq!(smooth_rtt(None, 40.0), 40.0);
        assert!((smooth_rtt(Some(40.0), 80.0) - 52.0).abs() < 0.01);
    }

    #[test]
    fn safety_number_is_symmetric_and_stable() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        let ab = safety_number(&a, &b);
        assert_eq!(ab, safety_number(&b, &a));
        assert_eq!(ab, safety_number(&a, &b));
        assert_eq!(ab.len(), 35);
        assert_eq!(ab.split(' ').count(), 6);
        assert!(ab.split(' ').all(|g| g.len() == 5 && g.bytes().all(|c| c.is_ascii_digit())));
        assert_ne!(ab, safety_number(&a, &[3u8; 32]));
    }
}
