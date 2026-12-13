import AppKit
import SwiftUI

/// PRD §5.4 — Active call / walkie-talkie screen.
struct CallView: View {
    @EnvironmentObject private var model: AppModel
    @State private var keyMonitor: Any?
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        if let call = model.call {
            content(call)
                .padding(28)
                .frame(width: 400)
                .onAppear { installKeyMonitor() }
                .onDisappear { removeKeyMonitor() }
        }
    }

    @ViewBuilder
    private func content(_ call: ActiveCall) -> some View {
        let isPtt = call.mode == .pushToTalk
        let tint: Color = model.remoteTalking ? .green : .accentColor
        VStack(spacing: 12) {
            Circle()
                .fill(tint.opacity(0.16))
                .frame(width: 88, height: 88)
                .overlay {
                    if call.groupId != nil {
                        GroupFigure(color: tint).frame(width: 88, height: 88)
                    } else {
                        PersonFigure(color: tint).frame(width: 88, height: 88)
                    }
                }
            VStack(spacing: 4) {
                Text(title(call)).font(.title2.bold()).lineLimit(1)
                Text(stateText(call)).foregroundColor(.secondary)
            }

            if call.groupId != nil && !participants.isEmpty {
                participantList
            }

            if call.state == .connected {
                statsGrid.padding(.top, 4)
                if isPtt {
                    Text(pttHint)
                        .font(.caption)
                        .foregroundColor(model.remoteTalking ? .green : .secondary)
                }
            }

            // iOS-style round call controls.
            HStack(spacing: 40) {
                switch call.state {
                case .ringingIncoming:
                    CallCircleButton(symbol: "phone.down.fill", label: "Decline", fill: .red) { model.declineIncoming() }
                        .keyboardShortcut(.cancelAction)
                    CallCircleButton(symbol: isPtt ? "antenna.radiowaves.left.and.right" : "phone.fill", label: "Accept", fill: .green) {
                        model.acceptIncoming()
                    }
                    .keyboardShortcut(.defaultAction)
                case .connected:
                    CallCircleButton(
                        symbol: model.muted ? "mic.slash.fill" : "mic.fill",
                        label: model.muted ? "Muted" : "Mute",
                        fill: model.muted ? .primary : Color.secondary.opacity(0.18),
                        iconColor: model.muted ? (scheme == .dark ? .black : .white) : .primary
                    ) { model.muted.toggle() }
                    CallCircleButton(symbol: "phone.down.fill", label: "End", fill: .red) { model.hangUp() }
                        .keyboardShortcut(.cancelAction)
                default:
                    CallCircleButton(symbol: "phone.down.fill", label: "Cancel", fill: .red) { model.hangUp() }
                        .keyboardShortcut(.cancelAction)
                }
            }
            .padding(.top, 10)

            if call.state == .connected && isPtt {
                pttControl.padding(.top, 8)
            }
        }
    }

    private var pttHint: String {
        // Several can hold the button at once in a group; name the first who started.
        if let id = talkers.first { return "\(model.peerName(id)) is talking…" }
        if model.pttActive { return "Transmitting…" }
        return "Hold the button below or the Space bar to talk"
    }

    /// Others talking now, in participant order (a 1:1 call has only the other device).
    private var talkers: [String] {
        let order = participants
        return model.talking.sorted { (order.firstIndex(of: $0) ?? .max, $0) < (order.firstIndex(of: $1) ?? .max, $1) }
    }

    /// Who is in the group call: from the core's callback, else from the latest stats.
    private var participants: [String] {
        model.callParticipants.isEmpty ? (model.stats?.participants ?? []) : model.callParticipants
    }

    /// The group's name for a group call ("<group> · <host>" while it rings here), else the peer's.
    private func title(_ call: ActiveCall) -> String {
        guard let gid = call.groupId else { return model.peerName(call.peerId) }
        return call.state == .ringingIncoming ? model.callerTitle(call) : model.groupName(gid)
    }

    /// The group call's participants, the host first, with who is talking.
    private var participantList: some View {
        let me = model.identity?.peerId
        let host = participants.first
        return VStack(spacing: 0) {
            ForEach(participants, id: \.self) { id in
                let speaking = id == me ? model.pttActive : model.talking.contains(id)
                HStack(spacing: 8) {
                    Image(systemName: speaking ? "waveform" : "person.fill")
                        .foregroundColor(speaking ? .green : .secondary)
                        .frame(width: 18)
                    Text(model.personName(id)).fontWeight(speaking ? .semibold : .regular).lineLimit(1)
                    if id == host {
                        Text("Host")
                            .modifier(BadgeText())
                            .background(Color.secondary.opacity(0.18))
                            .foregroundColor(.secondary)
                            .clipShape(Capsule())
                    }
                    Spacer()
                    if speaking {
                        Text("Talking").font(.caption).foregroundColor(.green)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .accessibilityElement(children: .combine)
            }
        }
        .padding(.vertical, 4)
        .background(Color.secondary.opacity(0.1))
        .cornerRadius(8)
    }

    private func stateText(_ call: ActiveCall) -> String {
        let kind = call.groupId != nil
            ? (call.mode == .pushToTalk ? "Group walkie-talkie" : "Group call")
            : (call.mode == .pushToTalk ? "Walkie-talkie" : "Voice call")
        switch call.state {
        case .ringingIncoming: return "Incoming \(kind.lowercased())…"
        case .ringingOutgoing: return "Connecting… (\(kind.lowercased()))"
        case .ringingRemote: return "Ringing… (\(kind.lowercased()))"
        case .connected: return "\(kind) · \(format(model.stats?.durationSecs ?? 0))"
        case .ended, .rejected: return "Call ended"
        }
    }

    private var statsGrid: some View {
        let s = model.stats
        return VStack(spacing: 6) {
            HStack(spacing: 22) {
                stat("Duration", format(s?.durationSecs ?? 0))
                stat("Packet loss", String(format: "%.1f %%", s?.packetLossPct ?? 0))
                stat("Bitrate", String(format: "%.1f kbps", s?.bitrateKbps ?? 0))
                stat("Buffer", "\(s?.bufferMs ?? 0) ms")
            }
            .padding(10)
            .background(Color.secondary.opacity(0.1))
            .cornerRadius(8)
            if let t = s?.transport, !t.isEmpty {
                Text(t == "Reconnecting" ? "Reconnecting…" : "Via \(t)")
                    .font(.caption).foregroundColor(.secondary)
            }
        }
    }

    private func stat(_ title: String, _ value: String) -> some View {
        VStack(spacing: 2) {
            Text(value).font(.callout.monospacedDigit().weight(.semibold))
            Text(title).font(.caption2).foregroundColor(.secondary)
        }
    }

    /// Bottom-row push-to-talk bar (same placement as the Android app).
    private var pttControl: some View {
        HStack(spacing: 10) {
            Image(systemName: model.pttActive ? "waveform" : "mic.fill")
            Text(model.pttActive ? "TRANSMITTING" : "Hold to Talk")
        }
        .font(.system(size: 17, weight: .semibold))
        .foregroundColor(.white)
        .frame(maxWidth: .infinity)
        .frame(height: 56)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(model.pttActive ? Color.red : Color.accentColor))
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { _ in model.setPtt(true) }
                .onEnded { _ in model.setPtt(false) }
        )
    }

    private func format(_ secs: UInt32) -> String {
        "\(pad2(secs / 60)):\(pad2(secs % 60))"
    }

    private func installKeyMonitor() {
        guard keyMonitor == nil else { return }
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { event in
            guard event.keyCode == 49, model.call?.mode == .pushToTalk, model.call?.state == .connected else {
                return event
            }
            if event.type == .keyDown {
                if !event.isARepeat { model.setPtt(true) }
            } else {
                model.setPtt(false)
            }
            return nil
        }
    }

    private func removeKeyMonitor() {
        if let m = keyMonitor {
            NSEvent.removeMonitor(m)
            keyMonitor = nil
        }
        model.setPtt(false)
    }
}

/// iOS-style round call button: filled circle with a white glyph and a caption underneath.
struct CallCircleButton: View {
    let symbol: String
    let label: String
    let fill: Color
    var iconColor: Color = .white
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: 6) {
                Image(systemName: symbol)
                    .font(.system(size: 24, weight: .medium))
                    .foregroundColor(iconColor)
                    .frame(width: 64, height: 64)
                    .background(Circle().fill(fill))
                Text(label)
                    .font(.caption)
                    .foregroundColor(.secondary)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

func pad2<T: BinaryInteger>(_ v: T) -> String {
    v < 10 ? "0\(v)" : "\(v)"
}
