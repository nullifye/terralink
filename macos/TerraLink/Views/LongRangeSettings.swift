import Combine
import SwiftUI

/// Settings → Long Range: a Meshtastic LoRa radio, and pinned sites across long-range Wi-Fi links.
struct LongRangeSettings: View {
    @EnvironmentObject private var model: AppModel
    @State private var addingSite = false
    private let refresh = Timer.publish(every: 2, on: .main, in: .common).autoconnect()

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            settingsTitle("LoRa radio")
            LoraRadioRows(lora: model.lora, status: model.radios.first, running: model.isRunning)
            settingsNote("A LoRa board running the open Meshtastic firmware reaches 2–10 km per hop. Give every radio the same private channel (its own key) in the Meshtastic app first. LoRa carries short, encrypted text only, slowly: voice needs Wi-Fi or Bluetooth.")

            Divider().padding(.vertical, 4)

            settingsTitle("Pinned sites")
            if model.pinned.isEmpty {
                settingsRow("Sites") { Text("None").foregroundColor(.secondary) }
            }
            ForEach(model.pinned, id: \.self) { site in
                settingsRow(site.label.isEmpty ? "Site" : site.label) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: "\(site.address):\(site.port)").font(.system(.body, design: .monospaced))
                        PinStatus(site: site)
                    }
                    Spacer(minLength: 8)
                    Button("Remove") { model.unpinSite(site) }
                }
            }
            settingsRow("") {
                Button("Pin a Site…") { addingSite = true }.disabled(!model.isRunning)
            }
            settingsNote("TerraLink keeps re-dialling pinned addresses. Use it for an always-on device at another site that a routed point-to-point Wi-Fi link reaches; pin each other on both sides. Bridged links need nothing.")
        }
        .padding(24)
        .frame(width: 540, alignment: .leading)
        .onAppear { model.refreshLongRange() }
        .onReceive(refresh) { _ in model.refreshLongRange() }
        .sheet(isPresented: $addingSite) { PinSiteSheet().environmentObject(model) }
    }
}

/// A coloured dot and word for a pinned site; the device's name only when it differs from the label.
private struct PinStatus: View {
    let site: PinnedSite

    var body: some View {
        let color: Color = site.connected ? .green : .orange
        let text: String = {
            if !site.connected { return "Not answering" }
            if !site.peerName.isEmpty, site.peerName != site.label { return "Connected to \(site.peerName)" }
            return "Connected"
        }()
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(text).font(.caption).foregroundColor(color).lineLimit(1)
        }
    }
}

private struct LoraRadioRows: View {
    @ObservedObject var lora: LoraRadio
    let status: RadioStatus?
    let running: Bool

    private var line: String {
        switch lora.phase {
        case .none: return lora.detail.isEmpty ? "Not connected" : lora.detail
        case .connecting: return lora.detail.isEmpty ? "Connecting…" : lora.detail
        case .waiting: return lora.detail.isEmpty ? "Reconnecting…" : lora.detail
        case .connected:
            guard let s = status, s.ready else { return "Connected · setting up" }
            let n = Int(s.loraPeers)
            return "Connected · \(n) TerraLink \(n == 1 ? "peer" : "peers") via LoRa"
                + (s.queued > 0 ? " · \(s.queued) waiting for airtime" : "")
        }
    }

    var body: some View {
        if !running {
            settingsRow("Radio") { Text("Start TerraLink to use a LoRa radio").foregroundColor(.secondary) }
        } else if lora.phase == .none {
            settingsRow("Radio") {
                Text(line).foregroundColor(lora.detail.isEmpty ? .secondary : .orange).lineLimit(2)
            }
            ForEach(lora.found) { f in
                settingsRow("") {
                    Image(systemName: "antenna.radiowaves.left.and.right").foregroundColor(PeerTelemetry.loraColor)
                    Text(f.name).lineLimit(1)
                    Text("\(f.rssi) dBm").foregroundColor(.secondary)
                    Spacer(minLength: 8)
                    Button("Connect") { lora.connect(f) }
                }
            }
            settingsRow("") {
                Button(lora.scanning ? "Looking…" : "Find Radios") { lora.scan() }.disabled(lora.scanning)
            }
        } else {
            settingsRow("Radio") {
                Image(systemName: "antenna.radiowaves.left.and.right")
                    .foregroundColor(status?.ready == true ? PeerTelemetry.loraColor : .secondary)
                VStack(alignment: .leading, spacing: 2) {
                    Text(lora.name.isEmpty ? "LoRa radio" : lora.name)
                    Text(line).font(.caption).foregroundColor(.secondary).lineLimit(2)
                }
                Spacer(minLength: 8)
                Button("Forget") { lora.forget() }
            }
        }
    }
}

private struct PinSiteSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var ip = ""
    @State private var port = String(AppModel.listenPort)
    @State private var label = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Pin a site").font(.headline)
            Text("TerraLink keeps this address connected.")
                .font(.caption)
                .foregroundColor(.secondary)
            HStack {
                TextField("10.20.0.5", text: $ip).textFieldStyle(.roundedBorder)
                TextField("Port", text: $port).textFieldStyle(.roundedBorder).frame(width: 80)
            }
            TextField("Name (Hill clinic)", text: $label).textFieldStyle(.roundedBorder)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Pin") {
                    let ok = model.pinSite(ip: ip.trimmingCharacters(in: .whitespaces),
                                           port: UInt16(port) ?? AppModel.listenPort,
                                           label: label.trimmingCharacters(in: .whitespaces))
                    if ok { dismiss() }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(ip.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 360)
    }
}
