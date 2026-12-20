import SwiftUI

/// Platform bits of peer telemetry. The rules and labels themselves (route kind, can call,
/// distance, battery, sound …) come from the core in `PeerInfo.status`, shared with Android.
enum PeerTelemetry {
    /// Colour of Bluetooth links.
    static let bluetoothColor = Color.indigo
    /// Colour of LoRa links: amber, darker in light mode so text stays readable.
    static let loraColor = Color(NSColor(name: nil) { a in
        a.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            ? NSColor.systemYellow
            : NSColor(srgbRed: 0.72, green: 0.53, blue: 0.04, alpha: 1)
    })

    /// Colour of a route: Wi-Fi green, Bluetooth indigo, LoRa amber, mesh relay orange.
    static func routeColor(_ route: RouteKind) -> Color {
        switch route {
        case .wifi: return .green
        case .bluetooth: return bluetoothColor
        case .lora, .meshLora: return loraColor
        case .mesh: return .orange
        }
    }

    static func batteryColor(_ level: BatteryLevel) -> Color {
        switch level {
        case .charging: return .green
        case .critical: return .red
        case .low: return .orange
        case .normal, .unknown: return .secondary
        }
    }

    /// "E2EE · realme (Android 16) · ~12 m (-68 dBm)", with the detail from the core.
    static func chatSubtitle(_ p: PeerInfo) -> String {
        (["End-to-end encrypted", p.status.chatDetail]).filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// "Just now", "5 min ago" … from the core; older than a day, the date.
    static func relativeTime(_ epoch: UInt64, now: Date = Date()) -> String {
        TerraLink.relativeTime(epoch: epoch, nowEpoch: UInt64(max(0, now.timeIntervalSince1970))) ?? dateTime(epoch)
    }

    static func dateTime(_ epoch: UInt64, seconds: Bool = false) -> String {
        dateTime(Date(timeIntervalSince1970: TimeInterval(epoch)), seconds: seconds)
    }

    /// "20/12/2026, 9:05 PM": DD/MM/YYYY in any language, with the time as this Mac shows it.
    static func dateTime(_ date: Date, seconds: Bool = false) -> String {
        "\(day.string(from: date)), \(DateFormatter.localizedString(from: date, dateStyle: .none, timeStyle: seconds ? .medium : .short))"
    }

    private static let day: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.calendar = Calendar(identifier: .gregorian)
        f.dateFormat = "dd/MM/yyyy"
        return f
    }()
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
        let quiet = soundIsQuiet(mode: mode, volume: volume)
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
                .help(soundLabel(mode: mode, volume: volume))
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
            let color = onHighlight ? Color.primary : PeerTelemetry.batteryColor(batteryLevel(percent: percent, charging: charging))
            HStack(spacing: 2) {
                Image(systemName: symbol)
                if showText { Text("\(pct)%") }
            }
            .font(.caption2)
            .foregroundColor(color)
            .help(batteryLabel(percent: percent, charging: charging))
        }
    }
}
