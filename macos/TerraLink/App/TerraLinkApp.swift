import AppKit
import SwiftUI

@main
struct TerraLinkApp: App {
    @StateObject private var model = AppModel()
    @StateObject private var updater = Updater()
    @StateObject private var quickShare = QuickShareModel()

    var body: some Scene {
        WindowGroup("TerraLink") {
            RootView()
                .environmentObject(model)
                .environmentObject(updater)
                .environmentObject(quickShare)
                .environmentObject(model.alerts)
                .frame(minWidth: 780, minHeight: 520)
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
                    model.shutdown()
                    quickShare.shutdown()
                }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    model.appBecameActive()
                    updater.checkIfDue()
                }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didResignActiveNotification)) { _ in
                    model.appResignedActive()
                }
        }
        // The title is drawn in the toolbar (with its superscript version) instead.
        .windowToolbarStyle(.unified(showsTitle: false))
        .commands {
            // View › Toggle Sidebar (⌃⌘S).
            SidebarCommands()
            CommandGroup(replacing: .newItem) {}
            CommandGroup(after: .appInfo) {
                Button("Check for Updates…") {
                    updater.check()
                    updater.showSheet = true
                }
            }
            CommandGroup(after: .help) {
                Button("Setup Check…") { model.showSetupCheck = true }
                    .disabled(!model.isRunning)
                Button("Diagnostics…") { model.showDiagnostics = true }
                    .keyboardShortcut("d", modifiers: [.command, .option])
                    .disabled(!model.isRunning)
            }
        }

        Settings {
            SettingsView()
                .environmentObject(model)
                .environmentObject(model.alerts)
                .environmentObject(updater)
        }
    }
}

struct RootView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updater: Updater
    @EnvironmentObject private var quickShare: QuickShareModel

    var body: some View {
        Group {
            if model.isRunning {
                MainView()
            } else {
                OnboardingView()
            }
        }
        // In a background so it doesn't clash with the call sheet below (one .sheet per view on macOS 12).
        .background(EmptyView().sheet(isPresented: $updater.showSheet) {
            UpdateSheet().environmentObject(updater)
        })
        .background(EmptyView().sheet(isPresented: $model.showDiagnostics) {
            DiagnosticsView().environmentObject(model)
        })
        .background(EmptyView().sheet(isPresented: $model.showSetupCheck) {
            SetupCheckView().environmentObject(model).environmentObject(model.alerts)
        })
        .sheet(isPresented: Binding(
            get: { model.call != nil },
            set: { _ in }
        )) {
            CallView()
                .environmentObject(model)
        }
        .onAppear {
            quickShare.setUp()
            model.autoStartIfConfigured()
            updater.checkIfDue()
        }
    }
}
