import Combine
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
    @EnvironmentObject private var center: AlertCenter
    @EnvironmentObject private var updater: Updater

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                settingsTitle("Identity")
                settingsRow("Display name") { RenameField() }
                settingsNote("Nearby devices see the new name within a few seconds.")
                settingsRow("Profile icon") { ProfileIconPicker() }
                settingsRow("Peer ID") { settingsMono(model.identity?.peerId ?? "—") }
                settingsRow("Listen port") { settingsMono("\(model.identity?.listenPort ?? AppModel.listenPort)") }
                settingsRow("Network") {
                    Text([model.connectivity.mode, model.connectivity.address].compactMap { $0 }.joined(separator: " · "))
                        .textSelection(.enabled)
                }

                Divider().padding(.vertical, 4)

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
                settingsNote("Tells the sender when you have read their message, in direct chats and groups. Groups need TerraLink 1.3.0 or later.")
                settingsRow("Loud Alerts") {
                    Toggle("Loud alerts from trusted people", isOn: Binding(get: { center.loud }, set: { center.setLoud($0) }))
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .disabled(!model.isRunning)
                }
                settingsNote("Loud alerts from trusted people: Ring and SOS sound at full volume, even on silent. When off, they arrive as ordinary notifications.")
                settingsRow("Mailbox") {
                    Toggle("Hold messages for others", isOn: Binding(
                        get: { model.mailbox?.enabled ?? true },
                        set: { model.setMailbox($0) }
                    ))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .disabled(!model.isRunning)
                }
                settingsNote("Holds messages for people who are away. When this device can reach someone whose messages are waiting for a person who is away, it keeps those messages sealed (up to 8 MB, for 7 days) and hands them over when that person is back. It also carries messages of groups it isn't in, for a day. It can't read any of them.")
                if let usage = mailboxUsage {
                    settingsNote(usage)
                }

                Divider().padding(.vertical, 4)

                settingsTitle("Startup")
                OpenAtLoginRows()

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
                settingsRow("Check Daily") {
                    Toggle("Check for updates daily", isOn: $updater.autoCheck)
                        .labelsHidden()
                        .toggleStyle(.switch)
                }
                settingsNote("Updates come from github.com/\(Updater.repo) releases and need internet. Checking sends GitHub a plain request; nothing about you or your peers.")
            }
            .padding(24)
            .frame(width: 540, alignment: .leading)
        }
        // A fixed height: the settings scroll instead of running off the screen.
        .frame(width: 540, height: 620)
        .background(NoInitialFocus())
        .onAppear { model.refreshMailbox() }
        .onReceive(mailboxTimer) { _ in model.refreshMailbox() }
    }

    private let mailboxTimer = Timer.publish(every: 5, on: .main, in: .common).autoconnect()

    /// "Holding 3 messages for 2 people (12 KB)", while any are held.
    private var mailboxUsage: String? {
        guard let m = model.mailbox, m.messages > 0 else { return nil }
        let messages = m.messages == 1 ? "1 message" : "\(m.messages) messages"
        let people = m.recipients == 1 ? "1 person" : "\(m.recipients) people"
        let kb = max(1, (m.bytes + 1023) / 1024)
        return "Holding \(messages) for \(people) (\(kb) KB)"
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
