import AppKit
import SwiftUI

@main
struct TerraLinkApp: App {
    @StateObject private var model = AppModel()

    var body: some Scene {
        WindowGroup("TerraLink") {
            RootView()
                .environmentObject(model)
                .frame(minWidth: 780, minHeight: 520)
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
                    model.shutdown()
                }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    model.appBecameActive()
                }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didResignActiveNotification)) { _ in
                    model.appResignedActive()
                }
        }
        // The title is drawn in the toolbar (with its superscript version) instead.
        .windowToolbarStyle(.unified(showsTitle: false))
        .commands {
            CommandGroup(replacing: .newItem) {}
        }

        Settings {
            SettingsView()
                .environmentObject(model)
        }
    }
}

struct RootView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        Group {
            if model.isRunning {
                MainView()
            } else {
                OnboardingView()
            }
        }
        .sheet(isPresented: Binding(
            get: { model.call != nil },
            set: { _ in }
        )) {
            CallView()
                .environmentObject(model)
        }
        .onAppear { model.autoStartIfConfigured() }
    }
}
