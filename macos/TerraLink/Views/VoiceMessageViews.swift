import SwiftUI

/// A message as one line of text for previews and notifications: "Voice message (0:12)" for a
/// voice message, the location line as "📍 Location".
func messagePreview(_ m: ChatMessage) -> String {
    if let v = m.voice { return "Voice message (\(VoiceClip.duration(v.durationMs)))" }
    return locationPreview(text: m.text)
}

/// Inside a voice message's bubble: play/pause, the waveform and the length (the time left while playing).
struct VoiceClipView: View {
    @ObservedObject var player: VoicePlayer
    let messageId: String
    let voice: VoiceInfo

    private var isCurrent: Bool { player.current == messageId }
    private var seconds: Double { Double(voice.durationMs) / 1000 }

    private var progress: Double {
        guard isCurrent, seconds > 0 else { return 0 }
        return min(1, player.position / seconds)
    }

    private var timeLabel: String {
        guard isCurrent else { return VoiceClip.duration(voice.durationMs) }
        return VoiceClip.time(Int(max(0, seconds - player.position).rounded(.up)))
    }

    var body: some View {
        HStack(spacing: 8) {
            Button { player.toggle(messageId) } label: {
                Group {
                    if player.loading == messageId {
                        ProgressView().controlSize(.small).frame(width: 24, height: 24)
                    } else {
                        Image(systemName: isCurrent && player.playing ? "pause.circle.fill" : "play.circle.fill")
                            .font(.system(size: 24))
                            .foregroundColor(.accentColor)
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(isCurrent && player.playing ? "Pause" : "Play")
            .accessibilityLabel(isCurrent && player.playing ? "Pause voice message" : "Play voice message")
            VoiceWaveform(bars: [UInt8](voice.waveform), progress: progress)
            Text(timeLabel)
                .font(.caption.monospacedDigit())
                .foregroundColor(.secondary)
                .frame(minWidth: 30, alignment: .trailing)
        }
        .padding(.vertical, 1)
    }
}

/// The 40 bars of a voice message: those before the playhead in the accent colour, the rest dimmed.
struct VoiceWaveform: View {
    let bars: [UInt8]
    let progress: Double

    private static let count = 40
    private static let height: CGFloat = 22

    var body: some View {
        let values = bars.isEmpty ? [UInt8](repeating: 0, count: Self.count) : bars
        let played = Int((progress * Double(values.count)).rounded(.up))
        HStack(alignment: .center, spacing: 2) {
            ForEach(values.indices, id: \.self) { i in
                Capsule()
                    .fill(i < played ? Color.accentColor : Color.secondary.opacity(0.4))
                    .frame(width: 2.5, height: max(3, CGFloat(values[i]) / 255 * Self.height))
            }
        }
        .frame(height: Self.height)
        .accessibilityHidden(true)
    }
}

/// Replaces the composer while recording: a red dot, the time, Cancel and Send.
struct RecordingBar: View {
    @ObservedObject var recorder: VoiceRecorder
    let tint: Color
    let onCancel: () -> Void
    let onSend: () -> Void
    @State private var pulse = false

    var body: some View {
        HStack(spacing: 10) {
            Button(action: onCancel) {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 20))
                    .foregroundColor(.secondary)
                    .frame(width: 24, height: bottomBarHeight - 16)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .keyboardShortcut(.cancelAction)
            .help("Cancel (Esc)")
            Circle()
                .fill(Color.red)
                .frame(width: 10, height: 10)
                .opacity(pulse ? 0.35 : 1)
                .animation(.easeInOut(duration: 0.8).repeatForever(autoreverses: true), value: pulse)
                .onAppear { pulse = true }
            Text(VoiceClip.time(Int(recorder.elapsed)))
                .font(.system(size: 14).monospacedDigit())
            Text("Recording… up to \(VoiceClip.time(Int(VoiceClip.maxSeconds)))")
                .font(.callout)
                .foregroundColor(.secondary)
                .lineLimit(1)
            Spacer()
            Button(action: onSend) {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.system(size: 24))
                    .foregroundColor(tint)
                    .frame(width: 28, height: bottomBarHeight - 16)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .keyboardShortcut(.defaultAction)
            .help("Send voice message (Return)")
        }
        .padding(.leading, 6)
        .padding(.trailing, 5)
        .frame(minHeight: bottomBarHeight - 16)
        .background(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .fill(Color(nsColor: .textBackgroundColor))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
        )
    }
}

/// For `.sheet(item:)`: the message whose info is shown.
struct MessageRef: Identifiable {
    let id: String
}

/// Message Info: when it was sent, received, delivered and read, and how it travelled.
/// Only the rows that have values.
struct MessageInfoView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let messageId: String
    @State private var info: MessageInfo?
    @State private var loaded = false

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Message Info").font(.headline)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
            .padding([.horizontal, .top], 14)
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if let i = info {
                        rows(i)
                    } else if loaded {
                        Text("No details for this message.")
                            .foregroundColor(.secondary)
                            .frame(maxWidth: .infinity)
                            .padding(.top, 30)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 20)
            }
        }
        .frame(width: 400, height: 420)
        .onAppear {
            info = model.messageInfo(messageId)
            loaded = true
        }
        // More members can confirm while it is open.
        .onChange(of: receipts) { _ in info = model.messageInfo(messageId) }
    }

    private var receipts: GroupReceipts? {
        for list in model.messages.values {
            if let m = list.first(where: { $0.messageId == messageId }) { return m.receipts }
        }
        return nil
    }

    @ViewBuilder
    private func rows(_ i: MessageInfo) -> some View {
        InfoSection("Times") {
            InfoRow("Sent", PeerTelemetry.dateTime(i.sentAt, seconds: true))
            if let t = i.receivedAt { InfoRow("Received", PeerTelemetry.dateTime(t, seconds: true)) }
            if let t = i.deliveredAt { InfoRow("Delivered", PeerTelemetry.dateTime(t, seconds: true)) }
            if let t = i.readAt { InfoRow("Read", PeerTelemetry.dateTime(t, seconds: true)) }
        }
        let route = routeRows(i)
        if !route.isEmpty {
            InfoSection("Route") {
                ForEach(route, id: \.0) { r in InfoRow(r.0, r.1) }
            }
        }
        if !i.members.isEmpty {
            InfoSection("Members") {
                ForEach(i.members, id: \.peerId) { m in InfoRow(m.displayName, Self.state(m)) }
            }
        }
    }

    /// What a member did with an own group message, and when.
    private static func state(_ m: MemberReceipt) -> String {
        if let t = m.readAt { return "Read \(PeerTelemetry.dateTime(t, seconds: true))" }
        if let t = m.deliveredAt { return "Delivered \(PeerTelemetry.dateTime(t, seconds: true))" }
        return m.needsUpdate ? "Needs TerraLink 1.3.0" : "Not confirmed yet"
    }

    private func routeRows(_ i: MessageInfo) -> [(String, String)] {
        var out: [(String, String)] = []
        if !i.isOutgoing {
            out.append(("Hops", i.hops <= 1 ? "Direct" : "\(i.hops)"))
        } else if i.hops > 0 {
            out.append(("Hops", "\(i.hops)"))
        }
        if let a = i.arrival, !a.isEmpty { out.append(("Arrived", a)) }
        if let s = i.signal, !s.isEmpty { out.append(("Signal", s)) }
        if i.isOutgoing && i.attempts > 0 { out.append(("Attempts", "\(i.attempts)")) }
        if i.fromMailbox { out.append(("Delivery", "Kept and handed over by another device")) }
        if i.mailboxHolders > 0 {
            out.append(("Held", i.mailboxHolders == 1 ? "Kept in 1 mailbox" : "Kept in \(i.mailboxHolders) mailboxes"))
        }
        return out
    }
}
