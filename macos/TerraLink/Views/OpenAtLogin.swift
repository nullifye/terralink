import AppKit
import ServiceManagement
import SwiftUI

/// "Open at login": macOS 13's login items keep the setting, so it's read from them each time.
struct OpenAtLoginRows: View {
    @State private var on = false
    @State private var needsApproval = false
    @State private var error: String?

    var body: some View {
        rows
            .onAppear(perform: read)
            // Back from System Settings, where it may have been allowed or removed.
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in read() }
    }

    @ViewBuilder
    private var rows: some View {
        settingsRow("Open at Login") {
            Toggle("Open at login", isOn: Binding(get: { on }, set: set))
                .labelsHidden()
                .toggleStyle(.switch)
                .disabled(!Self.supported)
        }
        if !Self.supported {
            settingsNote("Needs macOS 13 or later.")
        } else if needsApproval {
            settingsNote("Allow TerraLink in System Settings › General › Login Items.")
            if #available(macOS 13.0, *) {
                Button("Open Login Items") { SMAppService.openSystemSettingsLoginItems() }
                    .padding(.leading, settingsLabelWidth + 12)
            }
        } else {
            settingsNote(error ?? "Starts TerraLink when you log in to this Mac, so messages arrive without opening it.")
        }
    }

    static var supported: Bool {
        if #available(macOS 13.0, *) { return true }
        return false
    }

    private func read() {
        guard #available(macOS 13.0, *) else { return }
        let status = SMAppService.mainApp.status
        on = status == .enabled || status == .requiresApproval
        needsApproval = status == .requiresApproval
    }

    private func set(_ value: Bool) {
        guard #available(macOS 13.0, *) else { return }
        do {
            if value { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
            error = nil
        } catch {
            self.error = "Couldn't change the login items: \(error.localizedDescription)"
        }
        read()
    }
}

