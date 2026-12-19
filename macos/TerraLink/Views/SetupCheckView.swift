import AppKit
import AVFoundation
import Combine
import CoreBluetooth
import SwiftUI
import UserNotifications

/// What TerraLink needs on this Mac, what is ready, and a button to fix each thing that isn't.
/// Shown the first time the radio starts, and from Help › Setup Check….
struct SetupCheckView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var center: AlertCenter
    @Environment(\.dismiss) private var dismiss
    @State private var notifications: UNAuthorizationStatus = .notDetermined
    @State private var microphone = AVCaptureDevice.authorizationStatus(for: .audio)
    @State private var bluetoothAccess = CBManager.authorization
    private let refresh = Timer.publish(every: 2, on: .main, in: .common).autoconnect()

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Setup Check").font(.title2.bold())
            Text(allReady ? "Everything TerraLink needs is ready." : "TerraLink works now; these make it work better.")
                .foregroundColor(.secondary)
            VStack(spacing: 0) {
                CheckRow(
                    state: model.connectivity.address != nil ? .ready : .missing(optional: true),
                    title: "Network",
                    detail: model.connectivity.address.map { "\(model.connectivity.mode) · \($0)" }
                        ?? "No Wi-Fi or LAN: messages and calls go over Bluetooth only, to devices nearby.",
                    fix: ("Open Network Settings", { open("com.apple.wifi-settings-extension", fallback: "com.apple.preference.network") })
                )
                Divider()
                CheckRow(
                    state: bluetoothReady ? .ready : .missing(optional: false),
                    title: "Bluetooth",
                    detail: bluetoothDetail,
                    fix: bluetoothReady ? nil : (bluetoothAccess == .allowedAlways ? "Open Bluetooth Settings" : "Allow Bluetooth", {
                        if bluetoothAccess == .allowedAlways {
                            open("com.apple.BluetoothSettings", fallback: "com.apple.preferences.Bluetooth")
                        } else {
                            open("com.apple.preference.security?Privacy_Bluetooth")
                        }
                    })
                )
                Divider()
                CheckRow(
                    state: microphone == .authorized ? .ready : .missing(optional: true),
                    title: "Microphone",
                    detail: microphone == .authorized ? "Voice calls and walkie-talkie work."
                        : "Needed only for voice calls and walkie-talkie.",
                    fix: microphone == .authorized ? nil : ("Allow Microphone", allowMicrophone)
                )
                Divider()
                CheckRow(
                    state: notificationsReady ? .ready : .missing(optional: false),
                    title: "Notifications",
                    detail: notificationsReady ? "Messages and calls alert you when TerraLink is in the background."
                        : "Without them you miss messages and calls while TerraLink is in the background.",
                    fix: notificationsReady ? nil : ("Allow Notifications", allowNotifications)
                )
                Divider()
                CheckRow(
                    state: center.loud ? .ready : .missing(optional: true),
                    title: "Loud alerts",
                    detail: center.loud ? "People you trust can make this Mac sound, even when it is muted. Not while it is asleep."
                        : "Off: Ring and SOS from people you trust arrive as ordinary notifications.",
                    fix: center.loud ? nil : ("Turn On", { center.setLoud(true) })
                )
            }
            .background(Color.secondary.opacity(0.08))
            .cornerRadius(10)
            HStack {
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 520)
        .onAppear(perform: check)
        .onReceive(refresh) { _ in check() }
    }

    private var bluetoothReady: Bool { bluetoothAccess == .allowedAlways && model.bluetoothOn }

    private var bluetoothDetail: String {
        switch bluetoothAccess {
        case .allowedAlways:
            return model.bluetoothOn ? "Finds nearby devices and carries messages without Wi-Fi."
                : "Bluetooth is off: nearby devices without Wi-Fi can't reach this Mac."
        case .notDetermined:
            return "TerraLink will ask to use Bluetooth."
        default:
            return "TerraLink isn't allowed to use Bluetooth."
        }
    }

    private var notificationsReady: Bool { notifications == .authorized || notifications == .provisional }

    private var allReady: Bool {
        model.connectivity.address != nil && bluetoothReady && microphone == .authorized && notificationsReady
    }

    private func check() {
        microphone = AVCaptureDevice.authorizationStatus(for: .audio)
        bluetoothAccess = CBManager.authorization
        UNUserNotificationCenter.current().getNotificationSettings { s in
            DispatchQueue.main.async { notifications = s.authorizationStatus }
        }
    }

    private func allowMicrophone() {
        if microphone == .notDetermined {
            AVCaptureDevice.requestAccess(for: .audio) { _ in DispatchQueue.main.async(execute: check) }
        } else {
            open("com.apple.preference.security?Privacy_Microphone")
        }
    }

    private func allowNotifications() {
        if notifications == .notDetermined {
            UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in
                DispatchQueue.main.async(execute: check)
            }
        } else {
            open("com.apple.preference.notifications")
        }
    }

    /// Opens a System Settings pane, or `fallback` where that pane doesn't exist (older macOS).
    private func open(_ pane: String, fallback: String? = nil) {
        let url = { (p: String) in URL(string: "x-apple.systempreferences:\(p)") }
        if let u = url(pane), NSWorkspace.shared.open(u) { return }
        if let f = fallback, let u = url(f) { NSWorkspace.shared.open(u) }
    }
}

private enum CheckState {
    case ready
    /// Optional: TerraLink works without it, with less.
    case missing(optional: Bool)
}

private struct CheckRow: View {
    let state: CheckState
    let title: String
    let detail: String
    let fix: (String, () -> Void)?

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            icon.font(.title3).frame(width: 22)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.headline)
                Text(detail).font(.callout).foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
            if case .missing = state, let (label, action) = fix {
                Button(label, action: action)
            }
        }
        .padding(12)
    }

    @ViewBuilder
    private var icon: some View {
        switch state {
        case .ready:
            Image(systemName: "checkmark.circle.fill").foregroundColor(.green)
        case .missing(let optional):
            Image(systemName: optional ? "minus.circle.fill" : "exclamationmark.circle.fill")
                .foregroundColor(optional ? .secondary : .orange)
        }
    }
}
