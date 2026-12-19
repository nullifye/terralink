import SwiftUI

/// Sends an SOS to everyone trusted, then shows how each of them stands until "I'm safe": the same
/// steps and words as in the Android and Windows apps.
struct SosView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var center: AlertCenter
    @State private var problem: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text("SOS").font(.title.bold())
                if let s = center.sos { active(s) } else { idle }
                if let problem {
                    Text(problem).foregroundColor(.red).frame(maxWidth: .infinity).padding(.top, 10)
                }
                InfoSection("Your location") { LocationRow(hasLocation: center.sos?.location != nil) }
                people
                Text("TerraLink reaches only TerraLink devices around you. It doesn't replace the emergency services.")
                    .font(.caption).foregroundColor(.orange).padding(.horizontal, 12).padding(.top, 12)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(24)
            .frame(maxWidth: 560)
            .frame(maxWidth: .infinity)
        }
    }

    private var trusted: [SavedPeerRecord] { model.groupCandidates }

    private var idle: some View {
        VStack(spacing: 0) {
            Text("Makes the devices of everyone you trust sound a siren, even on silent, and sends them a message with your location.")
                .foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 6)
            HoldButton(enabled: !trusted.isEmpty) { problem = center.send() }.padding(.top, 22)
        }
    }

    private func active(_ s: ActiveSos) -> some View {
        VStack(spacing: 6) {
            Text("SOS is active").font(.title2.bold()).foregroundColor(.red)
            Text("Since \(PeerTelemetry.dateTime(s.startedEpoch)). It ends when you click I'm safe, or after 2 hours.")
                .foregroundColor(.secondary).multilineTextAlignment(.center)
            Button { center.safe() } label: {
                Text("I'm safe").font(.title3.weight(.semibold)).foregroundColor(.white)
                    .frame(maxWidth: 320).padding(.vertical, 12)
                    .background(Color.green, in: RoundedRectangle(cornerRadius: 11))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.top, 12)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 14)
    }

    private var people: some View {
        InfoSection(center.sos != nil ? "Alerted" : "Who will be alerted (\(trusted.count))",
                    footer: "People out of range are alerted if they come into range while the SOS is active. "
                        + "A device sounds only if its owner trusts you too; everyone gets the message.") {
            if let s = center.sos {
                ForEach(s.people, id: \.peerId) { p in
                    InfoRow(p.name, alertStateLabel(kind: .sos, state: p.state), color: Self.color(p.state))
                }
                if s.people.isEmpty { InfoRow("Nobody yet", "") }
            } else {
                ForEach(trusted, id: \.peerId) { k in
                    let near = model.peers[k.peerId] != nil
                    InfoRow(model.peerName(k.peerId), near ? "In range" : "Out of range", color: near ? .green : .secondary)
                }
                if trusted.isEmpty {
                    Text("You don't trust anyone yet. Open someone's info page and switch on Trusted peer.")
                        .foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                }
            }
        }
    }

    private static func color(_ s: AlertState) -> Color {
        switch s {
        case .onMyWay: return .green
        case .sounding: return .accentColor
        case .totalSilence, .noAnswer: return .orange
        default: return .secondary
        }
    }
}

/// Whether a location goes along, and a way to allow it or to try again.
private struct LocationRow: View {
    @EnvironmentObject private var center: AlertCenter
    let hasLocation: Bool

    private var active: Bool { center.sos != nil }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "mappin.circle.fill").foregroundColor(center.access == .allowed ? .red : .secondary)
            Text(text).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            if !hasLocation {
                if center.access != .allowed {
                    Button("Allow") { center.allowLocation() }
                } else if active && center.locating != .searching {
                    Button("Try Again") { center.findLocation() }
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
    }

    private var text: String {
        if hasLocation { return "Sent to the people below" }
        if center.access != .allowed { return "Not allowed for TerraLink: the SOS goes out without it" }
        if center.locating == .searching { return "Getting your location… It follows by itself." }
        if active { return "Not found. A Mac usually needs Wi-Fi and the internet for this." }
        return "Goes along with the SOS"
    }
}

/// Drawn, because macOS 12 may not have an SOS symbol.
struct SosMark: View {
    let side: CGFloat
    var color: Color = .red

    var body: some View {
        Text("SOS").font(.system(size: side * 0.3, weight: .heavy)).foregroundColor(.white)
            .frame(width: side, height: side).background(color, in: Circle()).accessibilityHidden(true)
    }
}

/// Held for three seconds, so that it can't go off by accident.
private struct HoldButton: View {
    let enabled: Bool
    let onHeld: () -> Void
    @State private var part = 0.0
    @State private var pressed = false
    @State private var run: Task<Void, Never>?

    private var color: Color { enabled ? .red : .secondary }

    var body: some View {
        VStack(spacing: 12) {
            ZStack {
                Circle().stroke(color.opacity(0.25), lineWidth: 9)
                Circle().trim(from: 0, to: part).stroke(color, style: StrokeStyle(lineWidth: 9, lineCap: .round))
                    .rotationEffect(.degrees(-90))
                SosMark(side: 128, color: color)
            }
            .frame(width: 160, height: 160)
            .contentShape(Circle())
            .gesture(DragGesture(minimumDistance: 0).onChanged { _ in press() }.onEnded { _ in release() })
            .onDisappear(perform: release)
            .accessibilityElement()
            .accessibilityLabel("Send SOS")
            .accessibilityAddTraits(.isButton)
            // Deliberate with VoiceOver, which can't hold.
            .accessibilityAction { if enabled { onHeld() } }
            Text(pressed ? "Keep holding…" : "Hold for 3 seconds to send").foregroundColor(.secondary)
        }
        .frame(maxWidth: .infinity)
    }

    private func press() {
        guard enabled, !pressed else { return }
        pressed = true
        withAnimation(.linear(duration: 3)) { part = 1 }
        run = Task { @MainActor in
            try? await Task.sleep(nanoseconds: 3_000_000_000)
            if !Task.isCancelled { onHeld() }
        }
    }

    private func release() {
        run?.cancel()
        run = nil
        pressed = false
        withAnimation(.easeOut(duration: 0.15)) { part = 0 }
    }
}

/// A Ring or an SOS from someone trusted, floating over every app.
struct AlertPanelView: View {
    let alert: LoudAlert
    let sounding: Bool
    let inCall: Bool
    let more: Int
    let center: AlertCenter

    private var sos: Bool { alert.kind == .sos }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                if sos {
                    SosMark(side: 46)
                } else {
                    Image(systemName: "bell.fill").font(.system(size: 20, weight: .bold)).foregroundColor(.white)
                        .frame(width: 46, height: 46).background(Color.accentColor, in: Circle())
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.system(size: 16, weight: .semibold)).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                    TimelineView(.periodic(from: .now, by: 5)) { t in
                        Text("\(sos ? "They need help" : "So that you or this device can be found") · \(PeerTelemetry.relativeTime(alert.startedEpoch, now: t.date))")
                            .font(.system(size: 13)).foregroundColor(.secondary).lineLimit(2)
                    }
                }
                Spacer(minLength: 0)
            }
            if sos {
                if let l = alert.location {
                    LocationCard(location: l, label: alert.name)
                } else {
                    Text("No location yet. It shows here when it arrives.").font(.callout).foregroundColor(.secondary)
                }
            }
            if more > 0 {
                Text("\(more) more alert\(more == 1 ? "" : "s") waiting").font(.caption).foregroundColor(.secondary)
            }
            HStack(spacing: 8) {
                if sos {
                    button("On my way", .green) { center.onMyWay(alert) }
                    if !inCall { button("Call", .accentColor) { center.call(alert) } }
                    // Quiet first, with the alert still there to act on; then it goes away.
                    if sounding { button("Silence", .red) { center.hush() } } else { button("Close", .gray) { center.close(alert) } }
                } else {
                    button(sounding ? "Stop" : "Close", sounding ? .red : .gray) { center.close(alert) }
                }
            }
        }
        .padding(16)
        .frame(width: 400)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(sos ? Color.red : Color.primary.opacity(0.08), lineWidth: sos ? 2 : 0.5))
    }

    private var title: String {
        sos ? "SOS from \(alert.name)" : sounding ? "\(alert.name) is ringing this device" : "\(alert.name) rang this device"
    }

    private func button(_ label: String, _ color: Color, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(label).font(.system(size: 14, weight: .semibold)).foregroundColor(.white)
                .frame(maxWidth: .infinity).padding(.vertical, 9)
                .background(color, in: RoundedRectangle(cornerRadius: 10))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
