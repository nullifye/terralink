import AppKit
import Combine
import SwiftUI

/// Every peer's route, recently lost peers and why, and link trouble: for answering
/// "why can't X see Y". Refreshes every 2 s; "Copy Report" puts it all on the clipboard.
struct DiagnosticsView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var diag: NodeDiagnostics?
    @State private var copied = false
    private let refresh = Timer.publish(every: 2, on: .main, in: .common).autoconnect()

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Diagnostics").font(.title2.bold())
                Spacer()
                Button(copied ? "Copied" : "Copy Report") {
                    guard let d = diag else { return }
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(d.report, forType: .string)
                    copied = true
                }
                .disabled(diag == nil)
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding()
            Divider()
            if let d = diag {
                summary(d)
                Divider()
                List {
                    let present = d.peers.filter(\.present)
                    let gone = d.peers.filter { !$0.present }
                    Section("Nearby (\(present.count))") {
                        if present.isEmpty {
                            Text("No peers right now.").foregroundColor(.secondary)
                        }
                        ForEach(present, id: \.peerId) { PeerDiagnosticsRow(p: $0) }
                    }
                    if !gone.isEmpty {
                        Section("Recently lost") {
                            ForEach(gone, id: \.peerId) { PeerDiagnosticsRow(p: $0) }
                        }
                    }
                }
            } else {
                Spacer()
                Text("Start the radio to see diagnostics.").foregroundColor(.secondary)
                Spacer()
            }
        }
        .frame(width: 640, height: 540)
        .onAppear(perform: load)
        .onReceive(refresh) { _ in load() }
    }

    private func summary(_ d: NodeDiagnostics) -> some View {
        HStack(spacing: 16) {
            Label(d.networkMode.isEmpty ? "Unknown network" : d.networkMode, systemImage: "network")
            Label("Beacons every \(d.beaconIntervalSecs) s" + (d.fastBeacons ? " (fast for now)" : ""),
                  systemImage: "dot.radiowaves.left.and.right")
            Label("\(d.bluetoothLinks) Bluetooth links", systemImage: "link")
            Spacer()
        }
        .font(.callout)
        .foregroundColor(.secondary)
        .padding(.horizontal)
        .padding(.vertical, 8)
    }

    private func load() {
        diag = getDiagnostics()
    }
}

private struct PeerDiagnosticsRow: View {
    let p: PeerDiagnostics

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            SignalBars(bars: p.signalBars)
                .padding(.top, 3)
                .opacity(p.present ? 1 : 0.4)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(p.displayName).font(.headline)
                    Text(String(p.peerId.prefix(8)))
                        .font(.system(.caption, design: .monospaced))
                        .foregroundColor(.secondary)
                }
                if p.present {
                    Text(p.route)
                    Text(heard).font(.caption).foregroundColor(.secondary)
                    Text(counters)
                        .font(.caption)
                        .foregroundColor(hasTrouble ? .orange : .secondary)
                } else {
                    Text("Lost \(ago(p.heardSecsAgo)): \(p.note)")
                    if p.queuedMessages > 0 {
                        Text("\(p.queuedMessages) messages waiting for it").font(.caption).foregroundColor(.orange)
                    }
                }
            }
            .textSelection(.enabled)
        }
        .padding(.vertical, 3)
    }

    private var heard: String {
        var parts = ["heard \(ago(p.heardSecsAgo))"]
        if let s = p.ipHeardSecsAgo { parts.append("IP \(ago(s))") }
        if let s = p.loraHeardSecsAgo { parts.append("LoRa \(ago(s))") }
        if let ms = p.rttMs { parts.append("round trip \(Int(ms.rounded())) ms") }
        if p.rssiDbm > -127 { parts.append("\(p.rssiDbm) dBm") }
        return parts.joined(separator: " · ")
    }

    private var hasTrouble: Bool {
        p.queuedMessages > 0 || p.connectFailures > 0 || p.refused > 0 || p.bluetoothDrops > 0
    }

    private var counters: String {
        "queued \(p.queuedMessages) · link restarts \(p.linkRestarts) · failed connects \(p.connectFailures)"
            + " · refused \(p.refused) · Bluetooth drops \(p.bluetoothDrops)"
    }

    private func ago(_ s: UInt32) -> String {
        s < 60 ? "\(s) s ago" : s < 3600 ? "\(s / 60) min ago" : "\(s / 3600) h ago"
    }
}
