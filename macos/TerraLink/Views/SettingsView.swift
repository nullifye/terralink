import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updater: Updater

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            sectionTitle("Discovery")
            row("Beacon interval") {
                Picker("Beacon interval", selection: $model.beaconMode) {
                    ForEach(BeaconMode.allCases) { Text($0.label).tag($0) }
                }
                .labelsHidden()
                .fixedSize()
            }
            note("Emergency mode finds peers fastest; Eco mode saves battery.")

            Divider().padding(.vertical, 4)

            sectionTitle("Privacy")
            row("Trusted Peers Only") {
                Toggle("", isOn: Binding(get: { model.trustedOnly }, set: { model.setTrustedOnly($0) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .disabled(!model.isRunning)
            }
            note("Strangers' messages arrive silently as requests and their calls are declined. Emergency broadcasts still reach you unless the sender is blocked.")

            Divider().padding(.vertical, 4)

            sectionTitle("Updates")
            row("Version") {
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
            row("Automatically") {
                Toggle("Check for updates daily", isOn: $updater.autoCheck).toggleStyle(.checkbox)
            }
            note("Updates come from github.com/\(Updater.repo) releases and need internet. Checking sends GitHub a plain request; nothing about you or your peers.")

            Divider().padding(.vertical, 4)

            sectionTitle("Identity")
            row("Display name") { RenameField() }
            note("Nearby devices see the new name within a few seconds.")
            row("Peer ID") { mono(model.identity?.peerId ?? "—") }
            row("Listen port") { mono("\(model.identity?.listenPort ?? AppModel.listenPort)") }
            row("Network") {
                Text([model.connectivity.mode, model.connectivity.address].compactMap { $0 }.joined(separator: " · "))
                    .textSelection(.enabled)
            }
        }
        .padding(24)
        .frame(width: 540, alignment: .leading)
        .background(NoInitialFocus())
    }

    private static let labelWidth: CGFloat = 120

    private func sectionTitle(_ title: String) -> some View {
        Text(title).font(.headline)
    }

    /// Two-column settings row: right-aligned label, control on the right.
    private func row<Content: View>(_ label: String, @ViewBuilder content: () -> Content) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(label + ":")
                .foregroundColor(.secondary)
                .frame(width: Self.labelWidth, alignment: .trailing)
            content()
            Spacer(minLength: 0)
        }
    }

    /// Caption aligned with the control column.
    private func note(_ text: String) -> some View {
        Text(text)
            .font(.caption)
            .foregroundColor(.secondary)
            .padding(.leading, Self.labelWidth + 12)
            .padding(.top, -8)
    }

    private func mono(_ value: String) -> some View {
        Text(value)
            .font(.system(.body, design: .monospaced))
            .lineLimit(1)
            .truncationMode(.middle)
            .textSelection(.enabled)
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
