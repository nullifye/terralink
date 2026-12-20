import Combine
import SwiftUI

/// Peer info sheet opened from the chat header (same cards as the Android sheet).
struct PeerInfoView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var center: AlertCenter
    @Environment(\.dismiss) private var dismiss
    let peerId: String
    /// Why the last Ring didn't go out.
    @State private var ringProblem: String?
    @State private var details: PeerDetails?
    @State private var now = Date()
    @State private var confirmBlock = false
    @State private var confirmDeleteChat = false
    @State private var pinging = false
    @State private var pingRows: [(String, String)] = []
    private let ticker = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

    private var peer: PeerInfo? { model.peers[peerId] }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
            .padding([.horizontal, .top], 14)
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    header
                    if let p = peer { liveSections(p) }
                    security
                    trust
                    history
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 20)
            }
        }
        .frame(width: 440, height: 640)
        .onAppear(perform: reload)
        .onChange(of: peer?.lastSeenEpoch) { _ in reload() }
        .onChange(of: model.messages[peerId]?.count) { _ in reload() }
        .onChange(of: model.knownPeer(peerId)?.isTrusted) { _ in reload() }
        .onChange(of: model.knownPeer(peerId)?.isBlocked) { _ in reload() }
        .alert("Block \(model.peerName(peerId))?", isPresented: $confirmBlock) {
            Button("Block", role: .destructive) { model.setBlocked(peerId, true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(blockExplanation)
        }
        .onReceive(ticker) { now = $0 }
    }

    private func reload() {
        details = model.peerDetails(peerId)
    }

    private var header: some View {
        VStack(spacing: 6) {
            ProfileAvatar(avatar: model.avatar(of: peerId), size: 60) {
                Image(systemName: "person.crop.circle.fill").font(.system(size: 64)).foregroundColor(.accentColor)
            }
            HStack(spacing: 6) {
                Text(model.peerName(peerId)).font(.title2.weight(.semibold)).lineLimit(1)
                if details?.verified == true {
                    Image(systemName: "checkmark.shield.fill").foregroundColor(.green).help("Verified")
                }
            }
            HStack(spacing: 8) {
                if let p = peer {
                    HopBadge(peer: p)
                    BatteryIndicator(peer: p)
                    SoundIndicator(peer: p)
                } else {
                    Text("Out of range")
                        .modifier(BadgeText())
                        .background(Color.secondary.opacity(0.2))
                        .foregroundColor(.secondary)
                        .clipShape(Capsule())
                }
            }
            Text(chunked(peerId, 8))
                .font(.system(.caption, design: .monospaced))
                .foregroundColor(.secondary)
                .textSelection(.enabled)
        }
        .frame(maxWidth: .infinity)
    }

    @ViewBuilder
    private func liveSections(_ p: PeerInfo) -> some View {
        InfoSection("Device") {
            InfoRow("Device", p.status.deviceName)
            InfoRow("System", p.osVersion.isEmpty ? "Unknown" : p.osVersion)
            InfoRow("TerraLink", p.appVersion.isEmpty ? "Older version" : p.appVersion)
            InfoRow("Battery", p.status.batteryLabel, color: PeerTelemetry.batteryColor(p.status.batteryLevel))
            InfoRow("Sound", p.status.soundLabel, color: p.status.isQuiet ? .orange : .secondary)
        }
        InfoSection("Proximity",
                    footer: "Estimated from Bluetooth signal strength. Walls, bodies and pockets can make a peer look farther away than it is.") {
            InfoRow("Distance", p.status.distanceLabel)
            InfoRow("Signal", p.status.signalLabel)
        }
        InfoSection("Network") {
            InfoRow("Route", p.status.routeLabel)
            InfoRow("Route quality", p.status.routeQuality)
            InfoRow("Their network", p.networkMode.isEmpty ? "Unknown" : p.networkMode)
            InfoRow("Latency", details?.rttMs.map { "~\(Int($0.rounded())) ms" } ?? "— (send a message or ping)")
            InfoRow("Relay reach", p.reachablePeers == 0 ? "—" : "\(p.directNeighbors) direct · reaches \(p.reachablePeers)")
            InfoRow("Beacon", p.status.beaconLabel)
            InfoRow("Last seen", PeerTelemetry.relativeTime(p.lastSeenEpoch, now: now))
            InfoRow("Nearby since", PeerTelemetry.relativeTime(p.firstSeenEpoch, now: now))
        }
        pingSection
        if let k = model.knownPeer(peerId), k.isTrusted, !k.isBlocked { ringSection }
    }

    /// Ping: a round trip through the mesh, with how it went there and back.
    private var pingSection: some View {
        InfoSection("Ping", footer: "Sends an encrypted ping and times the answer.") {
            ForEach(pingRows, id: \.0) { r in InfoRow(r.0, r.1) }
            HStack(spacing: 8) {
                if pinging {
                    ProgressView().controlSize(.small)
                    Text("Pinging…").foregroundColor(.secondary)
                } else {
                    Button(pingRows.isEmpty ? "Ping" : "Ping Again") {
                        pinging = true
                        model.ping(peerId) { rows in
                            pinging = false
                            pingRows = rows
                        }
                    }
                    .buttonStyle(.borderless)
                    .foregroundColor(.accentColor)
                }
                Spacer()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
    }

    /// Ring: makes a trusted person's device sound, and shows what became of it.
    private var ringSection: some View {
        let state = center.rings[peerId]
        let ringing = ringProblem == nil && (state == .waiting || state == .sounding)
        return InfoSection("Ring", footer: "Makes their device sound at full volume for up to a minute, even on silent, so that it or they can be found.") {
            if let text = ringProblem ?? state.map({ alertStateLabel(kind: .ring, state: $0) }) {
                Text(text).foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                Divider().padding(.leading, 12)
            }
            HStack {
                Button(ringing ? "Stop Ringing" : state == nil && ringProblem == nil ? "Ring" : "Ring Again") {
                    if ringing { center.stopRinging(peerId) } else { ringProblem = center.ring(peerId) }
                }
                .buttonStyle(.borderless)
                .foregroundColor(ringing ? .red : .accentColor)
                Spacer()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
    }

    private var security: some View {
        let sn = details?.safetyNumber
        return InfoSection("Security", footer: sn != nil
            ? "Compare this number with the one on \(model.peerName(peerId))'s screen, in person. If they match, your messages and calls are encrypted end to end with that device."
            : "Appears after the first encrypted message or emergency broadcast from this peer.") {
            VStack(spacing: 6) {
                Text("Safety number").font(.caption).foregroundColor(.secondary)
                if let sn {
                    let groups = sn.split(separator: " ").map(String.init)
                    VStack(spacing: 2) {
                        ForEach(0..<((groups.count + 2) / 3), id: \.self) { i in
                            Text(groups[(i * 3)..<min(groups.count, i * 3 + 3)].joined(separator: "   "))
                        }
                    }
                    .font(.system(size: 18, design: .monospaced))
                    .textSelection(.enabled)
                } else {
                    Text("Not available yet").foregroundColor(.secondary)
                }
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 10)
            if let d = details, sn != nil {
                Toggle("Mark as verified", isOn: Binding(
                    get: { d.verified },
                    set: { v in if model.setPeerVerified(peerId, v) { details?.verified = v } }
                ))
                .toggleStyle(.switch)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }
        }
    }

    private var trust: some View {
        let blocked = details?.blocked ?? model.knownPeer(peerId)?.isBlocked ?? false
        let trusted = details?.trusted ?? model.knownPeer(peerId)?.isTrusted ?? false
        return InfoSection("Trust", footer: blocked
            ? "Blocked: their messages, broadcasts and calls don't reach you. You still relay their traffic for others."
            : "Trusted peers skip spam limits, can reach you in Trusted Peers Only mode, and can make this device sound with Ring and SOS.") {
            if !blocked {
                Toggle(isOn: Binding(get: { trusted }, set: { model.setTrusted(peerId, $0); reload() })) {
                    Label("Trusted peer", systemImage: "checkmark.shield.fill")
                }
                .toggleStyle(.switch)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                Divider().padding(.leading, 12)
            }
            HStack {
                Button(blocked ? "Unblock" : "Block…", role: blocked ? nil : .destructive) {
                    if blocked { model.setBlocked(peerId, false); reload() } else { confirmBlock = true }
                }
                .buttonStyle(.borderless)
                .foregroundColor(blocked ? .accentColor : .red)
                Spacer()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
        }
    }

    private var history: some View {
        let any = details.map { $0.messagesSent + $0.messagesReceived + $0.calls > 0 } ?? false
        return InfoSection("History", footer: "Deleting the chat removes its messages and calls from this device only.") {
            InfoRow("First contact", details?.firstContactEpoch.map { PeerTelemetry.dateTime($0) } ?? "No messages yet")
            InfoRow("Messages", details.map { "\($0.messagesSent) sent · \($0.messagesReceived) received" } ?? "—")
            InfoRow("Calls", details.map { "\($0.calls)" } ?? "—")
            InfoRow("Encounters", details.map { $0.connectionCount == 0 ? "—" : "\($0.connectionCount)" } ?? "—")
            HStack {
                Button("Delete chat…", role: .destructive) { confirmDeleteChat = true }
                    .buttonStyle(.borderless)
                    .foregroundColor(any ? .red : .secondary)
                    .disabled(!any)
                Spacer()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .alert("Delete this chat?", isPresented: $confirmDeleteChat) {
                Button("Delete", role: .destructive) {
                    model.deleteChat(.peer(peerId))
                    reload()
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("All messages and calls in this chat are removed from this device only.")
            }
        }
    }

    private func chunked(_ s: String, _ n: Int) -> String {
        stride(from: 0, to: s.count, by: n).map { i -> String in
            let a = s.index(s.startIndex, offsetBy: i)
            let b = s.index(a, offsetBy: n, limitedBy: s.endIndex) ?? s.endIndex
            return String(s[a..<b])
        }.joined(separator: " ")
    }
}

/// Grouped, rounded card with a caption above and an optional footer (iOS Settings style).
struct InfoSection<Content: View>: View {
    let title: String
    var footer: String?
    @ViewBuilder let content: Content

    init(_ title: String, footer: String? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.footer = footer
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if !title.isEmpty {
                Text(title.uppercased()).font(.caption).foregroundColor(.secondary).padding(.leading, 12)
            }
            // Rows draw a divider under themselves; the last one's is cut off so it doesn't
            // double the card's bottom edge.
            VStack(spacing: 0) { content }
                .padding(.bottom, -1)
                .clipped()
                .background(RoundedRectangle(cornerRadius: 10).fill(Color(nsColor: .controlBackgroundColor)))
                .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.primary.opacity(0.08)))
            if let footer {
                Text(footer).font(.caption).foregroundColor(.secondary).padding(.horizontal, 12)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.top, 18)
    }
}

struct InfoRow: View {
    let label: String
    let value: String
    var color: Color = .secondary

    init(_ label: String, _ value: String, color: Color = .secondary) {
        self.label = label
        self.value = value
        self.color = color
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label)
            Spacer(minLength: 12)
            Text(value).foregroundColor(color).multilineTextAlignment(.trailing).textSelection(.enabled)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        Divider().padding(.leading, 12)
    }
}
