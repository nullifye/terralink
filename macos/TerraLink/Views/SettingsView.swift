import SwiftUI

struct SettingsView: View {
    var body: some View {
        TabView {
            GeneralSettings()
                .tabItem { Label("General", systemImage: "gearshape") }
            LongRangeSettings()
                .tabItem { Label("Long Range", systemImage: "antenna.radiowaves.left.and.right") }
        }
    }
}

// MARK: - Shared layout

let settingsLabelWidth: CGFloat = 120

func settingsTitle(_ title: String) -> some View {
    Text(title).font(.headline)
}

/// Two-column settings row: right-aligned label, control on the right.
func settingsRow<Content: View>(_ label: String, @ViewBuilder content: () -> Content) -> some View {
    HStack(alignment: .firstTextBaseline, spacing: 12) {
        // An empty label leaves the column blank, for a follow-on row such as a button.
        Text(label.isEmpty ? "" : label + ":")
            .foregroundColor(.secondary)
            .frame(width: settingsLabelWidth, alignment: .trailing)
        // A Spacer inside the content pushes what follows it to the trailing edge.
        HStack(alignment: .firstTextBaseline, spacing: 12) { content() }
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Caption aligned with the control column.
func settingsNote(_ text: String) -> some View {
    Text(text)
        .font(.caption)
        .foregroundColor(.secondary)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.leading, settingsLabelWidth + 12)
        .padding(.top, -8)
}

func settingsMono(_ value: String) -> some View {
    Text(value)
        .font(.system(.body, design: .monospaced))
        .lineLimit(1)
        .truncationMode(.middle)
        .textSelection(.enabled)
}

struct GeneralSettings: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updater: Updater

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            settingsTitle("Discovery")
            settingsRow("Beacon interval") {
                Picker("Beacon interval", selection: $model.beaconMode) {
                    ForEach(BeaconMode.allCases) { Text($0.label).tag($0) }
                }
                .labelsHidden()
                .fixedSize()
            }
            settingsNote("Emergency mode finds peers fastest; Eco mode saves battery.")

            Divider().padding(.vertical, 4)

            settingsTitle("Privacy")
            settingsRow("Trusted Peers Only") {
                Toggle("", isOn: Binding(get: { model.trustedOnly }, set: { model.setTrustedOnly($0) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .disabled(!model.isRunning)
            }
            settingsNote("Strangers' messages arrive silently as requests and their calls are declined. Emergency broadcasts still reach you unless the sender is blocked.")
            settingsRow("Read Receipts") {
                Toggle("", isOn: Binding(get: { model.readReceipts }, set: { model.setReadReceipts($0) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .disabled(!model.isRunning)
            }
            settingsNote("Tells the sender when you have read their direct message (blue ticks). Works with TerraLink 0.5.3 or later.")

            Divider().padding(.vertical, 4)

            settingsTitle("Updates")
            settingsRow("Version") {
                Text(updater.currentVersion).font(.system(.body, design: .monospaced))
                Text(updater.state.statusText).foregroundColor(.secondary).lineLimit(1)
                Spacer(minLength: 8)
                if updater.state.release != nil {
                    Button("Update…") { updater.showSheet = true }
                } else {
                    Button("Check Now") { updater.check() }
                        .disabled(updater.state == .checking)
                }
            }
            settingsRow("Automatically") {
                Toggle("Check for updates daily", isOn: $updater.autoCheck).toggleStyle(.checkbox)
            }
            settingsNote("Updates come from github.com/\(Updater.repo) releases and need internet. Checking sends GitHub a plain request; nothing about you or your peers.")

            Divider().padding(.vertical, 4)

            settingsTitle("Identity")
            settingsRow("Display name") { RenameField() }
            settingsNote("Nearby devices see the new name within a few seconds.")
            settingsRow("Peer ID") { settingsMono(model.identity?.peerId ?? "—") }
            settingsRow("Listen port") { settingsMono("\(model.identity?.listenPort ?? AppModel.listenPort)") }
            settingsRow("Network") {
                Text([model.connectivity.mode, model.connectivity.address].compactMap { $0 }.joined(separator: " · "))
                    .textSelection(.enabled)
            }
        }
        .padding(24)
        .frame(width: 540, alignment: .leading)
        .background(NoInitialFocus())
    }
}

/// AppKit gives a newly shown window's focus to its first key view. With Full Keyboard Access
/// off, the display-name field is the only one in Settings, so the window would open with the
/// cursor in it. This clears focus each time the window opens; Tab or a click still focuses it.
private struct NoInitialFocus: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView { Probe() }
    func updateNSView(_ nsView: NSView, context: Context) {}

    final class Probe: NSView {
        private var observers: [NSObjectProtocol] = []
        private var reopening = false

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            observers.forEach(NotificationCenter.default.removeObserver)
            observers = []
            guard let window = window else { return }
            clearFocus(in: window)
            let center = NotificationCenter.default
            observers.append(center.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) { [weak self] _ in
                self?.reopening = true
            })
            // Only on reopening: switching back from another app mid-edit keeps the cursor.
            observers.append(center.addObserver(forName: NSWindow.didBecomeKeyNotification, object: window, queue: .main) { [weak self, weak window] _ in
                guard let self = self, let window = window, self.reopening else { return }
                self.reopening = false
                self.clearFocus(in: window)
            })
        }

        private func clearFocus(in window: NSWindow) {
            DispatchQueue.main.async { [weak window] in window?.makeFirstResponder(nil) }
        }

        deinit { observers.forEach(NotificationCenter.default.removeObserver) }
    }
}

/// Inline name editor: Return or Save applies, Esc reverts.
struct RenameField: View {
    @EnvironmentObject private var model: AppModel
    @State private var draft = ""
    var onDone: (() -> Void)?

    private var current: String { model.identity?.displayName ?? model.displayName }
    private var canSave: Bool {
        let t = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        return !t.isEmpty && t != current
    }

    var body: some View {
        HStack {
            TextField("Display name", text: $draft)
                .labelsHidden()
                .textFieldStyle(.roundedBorder)
                .frame(minWidth: 180)
                .onSubmit(save)
                .onExitCommand { draft = current; onDone?() }
            Button("Save", action: save)
                .disabled(!canSave)
        }
        .onAppear { draft = current }
        .onChange(of: current) { draft = $0 }
    }

    private func save() {
        guard canSave else { return }
        if model.rename(draft) { onDone?() }
    }
}
