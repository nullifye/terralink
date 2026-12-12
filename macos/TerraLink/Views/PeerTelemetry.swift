import SwiftUI

/// Formatting for peer telemetry (same rules as the Android app).
enum PeerTelemetry {
    static func isDirect(_ p: PeerInfo) -> Bool { p.hopCount <= 1 }

    /// A direct neighbour reached over a Bluetooth link: messages work, voice doesn't.
    static func isBluetooth(_ p: PeerInfo) -> Bool { isDirect(p) && p.linkKind == .bluetooth }

    /// A direct neighbour reached over a LoRa radio.
    static func isLora(_ p: PeerInfo) -> Bool { isDirect(p) && p.linkKind == .lora }

    /// Voice needs a direct IP link (Wi-Fi, a hotspot or Wi-Fi Direct).
    static func canCall(_ p: PeerInfo) -> Bool { isDirect(p) && p.linkKind == .ip }

    static let voiceNeedsWifi = "Voice calls need Wi-Fi, a hotspot or Wi-Fi Direct"
    /// Colour of Bluetooth links.
    static let bluetoothColor = Color.indigo
    /// Colour of LoRa links: amber, darker in light mode so text stays readable.
    static let loraColor = Color(NSColor(name: nil) { a in
        a.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            ? NSColor.systemYellow
            : NSColor(srgbRed: 0.72, green: 0.53, blue: 0.04, alpha: 1)
    })

    /// Whole metres below 10 m, then rounded to 5 m. Nil without a reading.
    static func shortDistance(_ p: PeerInfo) -> String? {
        let m = p.estimatedMeters
        guard isDirect(p), m >= 0 else { return nil }
        if m < 1 { return "very close" }
        if m < 10 { return "~\(Int(m.rounded())) m" }
        return "~\(Int((m / 5).rounded()) * 5) m"
    }

    static func distanceLabel(_ p: PeerInfo) -> String {
        guard isDirect(p) else { return "\(p.hopCount) hops · " + (p.slowRoute ? "via LoRa" : "out of direct range") }
        switch shortDistance(p) {
        case nil:
            if isLora(p) { return "LoRa radio link" }
            return isBluetooth(p) ? "Bluetooth · no signal reading" : "Direct · no signal reading"
        case "very close": return "Very close (under 1 m)"
        case let d?: return d
        }
    }

    /// "realme · Android 16"; empty for peers on older app versions.
    static func deviceLabel(_ p: PeerInfo) -> String {
        [p.deviceBrand, p.osVersion].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    static func deviceName(_ p: PeerInfo) -> String {
        let s = [p.deviceBrand, p.deviceModel].filter { !$0.isEmpty }.joined(separator: " ")
        return s.isEmpty ? "Unknown" : s
    }

    /// "E2EE · realme (Android 16) · ~12 m (-68 dBm)"
    static func chatSubtitle(_ p: PeerInfo) -> String {
        var parts = ["End-to-end encrypted"]
        if !p.deviceBrand.isEmpty, !p.osVersion.isEmpty {
            parts.append("\(p.deviceBrand) (\(p.osVersion))")
        } else if !(p.deviceBrand + p.osVersion).isEmpty {
            parts.append(p.deviceBrand + p.osVersion)
        }
        if let d = shortDistance(p) { parts.append("\(d) (\(p.rssiDbm) dBm)") }
        return parts.joined(separator: " · ")
    }

    static func hasRssi(_ p: PeerInfo) -> Bool { isDirect(p) && p.rssiDbm > -127 }

    /// "Fair · Bluetooth −80 dBm": how well the peer is reached (its signal bars) and why.
    static func routeQuality(_ p: PeerInfo) -> String {
        let word = ["No route", "Weak", "Fair", "Strong"][Int(min(p.signalBars, 3))]
        let why: String
        if p.signalBars == 0 {
            return word
        } else if isLora(p) {
            why = "LoRa link"
        } else if p.slowRoute {
            why = "\(p.hopCount) hops, crosses LoRa"
        } else if !isDirect(p) {
            why = "\(p.hopCount) hops"
        } else if isBluetooth(p) {
            why = hasRssi(p) ? "Bluetooth \(p.rssiDbm) dBm" : "Bluetooth"
        } else {
            why = "Wi-Fi"
        }
        return "\(word) · \(why)"
    }

    static func signalQuality(_ rssi: Int16) -> String {
        if rssi >= -60 { return "Excellent" }
        if rssi >= -70 { return "Good" }
        if rssi >= -80 { return "Fair" }
        return "Weak"
    }

    static func batteryLabel(_ p: PeerInfo) -> String { batteryLabel(p.batteryPercent, charging: p.batteryCharging) }

    static func batteryLabel(_ percent: UInt8, charging: Bool) -> String {
        guard percent <= 100 else { return "Not reported" }
        return charging ? "\(percent)% · Charging" : "\(percent)%"
    }

    static func batteryColor(_ p: PeerInfo) -> Color { batteryColor(p.batteryPercent, charging: p.batteryCharging) }

    static func batteryColor(_ percent: UInt8, charging: Bool) -> Color {
        if charging { return .green }
        if percent <= 15 { return .red }
        if percent <= 30 { return .orange }
        return .secondary
    }

    /// "On · 60%", "Vibrate only", "Silent", "Do Not Disturb".
    static func soundLabel(_ p: PeerInfo) -> String { soundLabel(p.soundMode, volume: p.volumePercent) }

    static func soundLabel(_ mode: SoundMode, volume: UInt8) -> String {
        switch mode {
        case .sound:
            if volume > 100 { return "On" }
            if volume == 0 { return "Volume 0% · won't hear calls" }
            return "On · \(volume)%"
        case .vibrate: return "Vibrate only"
        case .silent: return "Silent"
        case .doNotDisturb: return "Do Not Disturb"
        case .unknown: return "Not reported"
        }
    }

    /// True when an incoming call or message will probably not be heard.
    static func isQuiet(_ p: PeerInfo) -> Bool { isQuiet(p.soundMode, volume: p.volumePercent) }

    static func isQuiet(_ mode: SoundMode, volume: UInt8) -> Bool {
        switch mode {
        case .vibrate, .silent, .doNotDisturb: return true
        case .sound: return volume == 0
        case .unknown: return false
        }
    }

    static func beaconLabel(_ secs: UInt32) -> String {
        switch secs {
        case 0: return "Unknown"
        case ...5: return "Emergency · every \(secs) s"
        case 30...: return "Eco · every \(secs) s"
        default: return "Every \(secs) s"
        }
    }

    static func relativeTime(_ epoch: UInt64, now: Date = Date()) -> String {
        guard epoch > 0 else { return "—" }
        let s = max(0, Int(now.timeIntervalSince1970) - Int(epoch))
        switch s {
        case ..<10: return "Just now"
        case ..<60: return "\(s) s ago"
        case ..<3600: return "\(s / 60) min ago"
        case ..<86_400: return "\(s / 3600) h ago"
        default: return dateTime(epoch)
        }
    }

    static func dateTime(_ epoch: UInt64) -> String {
        let f = DateFormatter()
        f.dateStyle = .medium
        f.timeStyle = .short
        return f.string(from: Date(timeIntervalSince1970: TimeInterval(epoch)))
    }
}

/// Shown only when the peer probably won't hear an alert (vibrate, silent, DND, volume 0). With
/// `showRinging`, a ringer that is on shows too (for known devices' last known state).
struct SoundIndicator: View {
    let mode: SoundMode
    let volume: UInt8
    var showRinging = false
    var onHighlight = false

    init(peer: PeerInfo, onHighlight: Bool = false) {
        self.init(mode: peer.soundMode, volume: peer.volumePercent, onHighlight: onHighlight)
    }

    init(mode: SoundMode, volume: UInt8, showRinging: Bool = false, onHighlight: Bool = false) {
        self.mode = mode
        self.volume = volume
        self.showRinging = showRinging
        self.onHighlight = onHighlight
    }

    var body: some View {
        let quiet = PeerTelemetry.isQuiet(mode, volume: volume)
        if quiet || (showRinging && mode == .sound) {
            let symbol: String = {
                switch mode {
                case .vibrate: return "iphone.radiowaves.left.and.right"
                case .doNotDisturb: return "moon.fill"
                case .sound where !quiet: return "speaker.wave.2.fill"
                default: return "speaker.slash.fill"
                }
            }()
            Image(systemName: symbol)
                .font(.caption2)
                .foregroundColor(onHighlight ? .primary : (quiet ? .orange : .secondary))
                .help(PeerTelemetry.soundLabel(mode, volume: volume))
        }
    }
}

/// Battery glyph + percentage; hidden when the peer does not report a battery.
struct BatteryIndicator: View {
    let percent: UInt8
    let charging: Bool
    var showText = true
    /// Plain style for rows drawn on a selection highlight.
    var onHighlight = false

    init(peer: PeerInfo, showText: Bool = true, onHighlight: Bool = false) {
        self.init(percent: peer.batteryPercent, charging: peer.batteryCharging, showText: showText, onHighlight: onHighlight)
    }

    init(percent: UInt8, charging: Bool, showText: Bool = true, onHighlight: Bool = false) {
        self.percent = percent
        self.charging = charging
        self.showText = showText
        self.onHighlight = onHighlight
    }

    var body: some View {
        if percent <= 100 {
            let pct = Int(percent)
            let symbol: String = {
                if charging { return "battery.100.bolt" }
                switch pct {
                case 88...: return "battery.100"
                case 63..<88: return "battery.75"
                case 38..<63: return "battery.50"
                case 13..<38: return "battery.25"
                default: return "battery.0"
                }
            }()
            let color = onHighlight ? Color.primary : PeerTelemetry.batteryColor(percent, charging: charging)
            HStack(spacing: 2) {
                Image(systemName: symbol)
                if showText { Text("\(pct)%") }
            }
            .font(.caption2)
            .foregroundColor(color)
            .help(PeerTelemetry.batteryLabel(percent, charging: charging))
        }
    }
}
