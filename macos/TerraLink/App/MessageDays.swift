import SwiftUI

/// Messages sent on one day, under one label.
struct MessageDay: Identifiable {
    let id: String
    let start: Date
    var messages: [ChatMessage]

    /// `list` split where the day changes, in its own order. A message held up for a moment around
    /// midnight can bring a day back, so ids count how often a day has come.
    static func split(_ list: [ChatMessage], calendar: Calendar = .current) -> [MessageDay] {
        var days: [MessageDay] = []
        var seen: [Date: Int] = [:]
        var from: TimeInterval = 0, to: TimeInterval = 0
        for m in list {
            let at = TimeInterval(m.timestampEpoch)
            if at < from || at >= to || days.isEmpty {
                let start = calendar.startOfDay(for: Date(timeIntervalSince1970: at))
                from = start.timeIntervalSince1970
                to = calendar.date(byAdding: .day, value: 1, to: start)
                    .map { calendar.startOfDay(for: $0).timeIntervalSince1970 } ?? from + 86400
                seen[start, default: 0] += 1
                days.append(MessageDay(id: "\(Int(from))-\(seen[start]!)", start: start, messages: []))
            }
            days[days.count - 1].messages.append(m)
        }
        return days
    }

    /// "Today", "Yesterday" or "29 December 2026", in English like the rest of the app.
    func label(today: Date, calendar: Calendar = .current) -> String {
        if calendar.isDate(start, inSameDayAs: today) { return "Today" }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: today), calendar.isDate(start, inSameDayAs: yesterday) {
            return "Yesterday"
        }
        return Self.date.string(from: start)
    }

    private static let date: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.calendar = Calendar(identifier: .gregorian)
        f.dateFormat = "d MMMM yyyy"
        return f
    }()
}

/// The label above a day's messages. It floats at the top while they scroll under it.
struct DayLabel: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundColor(.secondary)
            .padding(.horizontal, 10)
            .padding(.vertical, 3)
            .background(Color(NSColor.controlBackgroundColor), in: Capsule())
            .overlay(Capsule().strokeBorder(Color.primary.opacity(0.12)))
            .accessibilityAddTraits(.isHeader)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity)
            .allowsHitTesting(false)
    }
}
