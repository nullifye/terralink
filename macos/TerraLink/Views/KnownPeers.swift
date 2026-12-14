import SwiftUI

/// Trust / block items for a peer's context menu (Nearby rows, Known Devices rows).
struct PeerTrustMenu: View {
    @EnvironmentObject private var model: AppModel
    let peerId: String

    var body: some View {
        let k = model.knownPeer(peerId)
        let trusted = k?.isTrusted ?? false
        let blocked = k?.isBlocked ?? false
        if !blocked {
            Button {
                model.setTrusted(peerId, !trusted)
            } label: {
                Label(trusted ? "Remove from Trusted" : "Trust Peer",
                      systemImage: trusted ? "shield.slash" : "checkmark.shield")
            }
        }
        if blocked {
            Button {
                model.setBlocked(peerId, false)
            } label: {
                Label("Unblock", systemImage: "hand.raised.slash")
            }
        } else {
            Button(role: .destructive) {
                model.blockCandidate = peerId
            } label: {
                Label("Block Spammer…", systemImage: "hand.raised.fill")
            }
        }
    }
}

/// Confirmation before blocking; driven by `AppModel.blockCandidate`.
struct BlockConfirmation: ViewModifier {
    @EnvironmentObject private var model: AppModel

    func body(content: Content) -> some View {
        content.alert(
            "Block \(model.blockCandidate.map(model.peerName) ?? "peer")?",
            isPresented: Binding(get: { model.blockCandidate != nil }, set: { if !$0 { model.blockCandidate = nil } }),
            presenting: model.blockCandidate
        ) { id in
            Button("Block", role: .destructive) { model.setBlocked(id, true) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text(blockExplanation)
        }
    }
}

let blockExplanation = "You won't see them or receive their messages, broadcasts or calls. "
    + "This Mac still relays their traffic for other people in the mesh."

/// "Request", "Trusted" and "Blocked" capsules.
struct TrustBadges: View {
    let record: SavedPeerRecord?
    var onHighlight = false

    var body: some View {
        if let k = record {
            HStack(spacing: 4) {
                if k.hasRequest && !k.isBlocked && !k.isTrusted { badge("Request", .accentColor) }
                // The same shield as a trusted peer in Nearby.
                if k.isTrusted {
                    Image(systemName: "checkmark.shield.fill")
                        .font(.caption)
                        .foregroundColor(onHighlight ? .primary : .green)
                        .help("Trusted peer")
                }
                if k.isBlocked { badge("Blocked", .red) }
            }
        }
    }

    private func badge(_ text: String, _ color: Color) -> some View {
        Text(text)
            .modifier(BadgeText())
            .background(onHighlight ? color : color.opacity(0.18))
            .foregroundColor(onHighlight ? .white : color)
            .clipShape(Capsule())
    }
}

/// Sidebar row for a peer seen before that is not nearby right now.
struct KnownPeerRow: View {
    @EnvironmentObject private var model: AppModel
    let record: SavedPeerRecord

    private var selected: Bool { model.selection == .peer(record.peerId) }

    var body: some View {
        HStack(spacing: 8) {
            // The last known profile icon, unless blocked.
            ProfileAvatar(avatar: record.isBlocked ? 0 : record.avatar, size: 18) {
                Image(systemName: record.isBlocked ? "hand.raised.fill" : "clock.arrow.circlepath")
                    .foregroundColor(selected ? .primary : (record.isBlocked ? .red : (record.isTrusted ? .green : .secondary)))
            }
            .frame(width: 18)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(record.displayName.isEmpty ? "Peer \(record.peerId.prefix(6))" : record.displayName)
                        .font(.headline)
                        .lineLimit(1)
                    TrustBadges(record: record, onHighlight: selected)
                }
                HStack(spacing: 6) {
                    Text(subtitle)
                        .font(.caption)
                        .foregroundColor(.secondary)
                        .lineLimit(1)
                    // Last known battery and ringer, as they were when the device was last heard.
                    BatteryIndicator(percent: record.batteryPercent, charging: record.batteryCharging, onHighlight: selected)
                    if record.soundMode != .unknown {
                        SoundIndicator(mode: record.soundMode, volume: record.volumePercent, showRinging: true, onHighlight: selected)
                    }
                }
            }
            Spacer()
            UnreadBadge(count: model.unread[record.peerId] ?? 0, inverted: selected)
        }
        .padding(.vertical, 3)
    }

    private var subtitle: String {
        let seen = PeerTelemetry.relativeTime(record.lastSeenEpoch, now: Date())
        let count = record.connectionCount > 1 ? " · \(record.connectionCount)×" : ""
        return "~\(seen.prefix(1).lowercased() + seen.dropFirst())\(count)"
    }
}

/// Banner under the chat header for message requests and blocked peers.
struct ChatTrustBanner: View {
    @EnvironmentObject private var model: AppModel
    let peerId: String

    var body: some View {
        if let k = model.knownPeer(peerId) {
            let name = model.peerName(peerId)
            if k.isBlocked {
                banner(icon: "hand.raised.fill", color: .red,
                       text: "You blocked \(name). Their messages and calls don't reach you; yours stay queued.") {
                    Button("Unblock") { model.setBlocked(peerId, false) }
                }
            } else if k.hasRequest && !k.isTrusted {
                banner(icon: "tray.and.arrow.down.fill", color: .accentColor,
                       text: "Message request: \(name) isn't one of your trusted peers. Their messages arrive silently.") {
                    Button("Trust") { model.setTrusted(peerId, true) }
                    Button("Block…", role: .destructive) { model.blockCandidate = peerId }
                }
            }
        }
    }

    private func banner<Actions: View>(icon: String, color: Color, text: String,
                                       @ViewBuilder actions: () -> Actions) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: icon).foregroundColor(color)
                Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                actions()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(color.opacity(0.08))
            Divider()
        }
    }
}
