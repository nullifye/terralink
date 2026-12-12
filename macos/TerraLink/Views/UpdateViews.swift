import AppKit
import SwiftUI

extension Updater.State {
    /// One-line description shared by Settings and the sheet.
    var statusText: String {
        switch self {
        case .idle: return "Not checked yet"
        case .checking: return "Checking…"
        case .upToDate: return "You're up to date"
        case .available(let r): return "Version \(r.version) is available"
        case .downloading(let r, let p): return "Downloading \(r.version)… \(Int(p * 100))%"
        case .downloaded(let r, _): return "Version \(r.version) is downloaded"
        case .failed(let message, _): return message
        }
    }
}

/// Adds the toolbar's update button only while there is something to show. Attached as a background
/// (`.background(UpdateToolbarHost())`) because conditional toolbar items need macOS 13; swapping this
/// background doesn't disturb the main view's state.
struct UpdateToolbarHost: View {
    @EnvironmentObject private var updater: Updater

    private var visible: Bool {
        let s = updater.state
        guard let r = s.release else { return false }
        return !(s == .available(r) && updater.dismissed == r.version)
    }

    var body: some View {
        if visible {
            Color.clear.toolbar {
                ToolbarItem { UpdateToolbarButton() }
            }
        } else {
            Color.clear
        }
    }
}

/// Standard toolbar button (same look as the other toolbar controls) tinted with the accent colour.
struct UpdateToolbarButton: View {
    @EnvironmentObject private var updater: Updater

    private var title: String {
        switch updater.state {
        case .downloading(_, let p): return "\(Int(p * 100))%"
        case .downloaded: return "Install Update"
        case .failed: return "Update Failed"
        default: return "Update"
        }
    }

    var body: some View {
        Button {
            updater.showSheet = true
        } label: {
            Label(title, systemImage: "arrow.down.circle")
                .labelStyle(.titleAndIcon)
                .monospacedDigit()
                .foregroundColor(.accentColor)
        }
        .help(updater.state.release.map { "TerraLink \($0.version) is available (you have \(updater.currentVersion))" } ?? "Software update")
    }
}

/// "Software Update" sheet: release notes, download progress and install steps.
struct UpdateSheet: View {
    @EnvironmentObject private var updater: Updater
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let s = updater.state
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 12) {
                Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 56, height: 56)
                VStack(alignment: .leading, spacing: 3) {
                    Text(s.release.map { "TerraLink \($0.version)" } ?? "Software Update").font(.title3.weight(.semibold))
                    Text(s.release != nil ? "You have \(updater.currentVersion)." : s.statusText)
                        .foregroundColor(.secondary)
                }
                Spacer()
                if case .checking = s { ProgressView().controlSize(.small) }
            }

            if let r = s.release, !r.notes.isEmpty {
                ScrollView {
                    Text(Self.markdown(r.notes)).font(.callout).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
                }
                .frame(maxHeight: 160)
                .padding(8)
                .background(RoundedRectangle(cornerRadius: 8).fill(Color(nsColor: .textBackgroundColor)))
            }

            switch s {
            case .downloading(_, let p):
                ProgressView(value: p) { Text(s.statusText).font(.caption).foregroundColor(.secondary) }
            case .downloaded(let r, let file):
                VStack(alignment: .leading, spacing: 6) {
                    Text("\(file.lastPathComponent) is in your Downloads folder. To install:").font(.callout)
                    Text("1. Click **Quit & Open Installer**. TerraLink quits, because macOS can't replace an app that's running.")
                    Text("2. In the installer window, drag **TerraLink** onto **Applications** and choose **Replace**.")
                    // One literal (no "+"), so SwiftUI renders the **bold** markdown.
                    Text("3. Open TerraLink \(r.version) from Applications. If macOS says it can't verify the app, open **System Settings › Privacy & Security** and click **Open Anyway**.")
                }
                .font(.callout)
                .fixedSize(horizontal: false, vertical: true)
            case .failed(let message, _):
                Label(message, systemImage: "exclamationmark.triangle.fill").foregroundColor(.orange)
            case .upToDate(let latest):
                Text("TerraLink \(updater.currentVersion) is the latest version\(latest != updater.currentVersion ? " (latest release: \(latest))" : "").")
                    .foregroundColor(.secondary)
            default:
                EmptyView()
            }

            HStack {
                if let r = s.release {
                    Link("Release page", destination: r.pageURL).font(.callout)
                }
                Spacer()
                buttons(s)
            }
        }
        .padding(20)
        .frame(width: 460)
    }

    /// Release notes as inline markdown (bold, links), keeping line breaks.
    static func markdown(_ notes: String) -> AttributedString {
        (try? AttributedString(markdown: notes, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)))
            ?? AttributedString(notes)
    }

    @ViewBuilder
    private func buttons(_ s: Updater.State) -> some View {
        switch s {
        case .available(let r):
            Button("Not Now") { updater.dismiss(r.version); dismiss() }
            Button("Download") { updater.startDownload() }.keyboardShortcut(.defaultAction)
        case .downloading:
            Button("Cancel Download") { updater.cancelDownload() }
            Button("Hide") { dismiss() }.keyboardShortcut(.defaultAction)
        case .downloaded:
            Button("Later") { dismiss() }.keyboardShortcut(.cancelAction)
            Button("Show in Finder") { updater.revealInFinder() }
            Button("Quit & Open Installer") {
                updater.openInstaller()
                // macOS won't quit while a sheet is open, so close it first, then quit.
                updater.showSheet = false
                dismiss()
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { NSApp.terminate(nil) }
            }
            .keyboardShortcut(.defaultAction)
        case .failed(_, let r):
            Button("Close") { dismiss() }
            if r != nil {
                Button("Retry Download") { updater.startDownload() }.keyboardShortcut(.defaultAction)
            } else {
                Button("Try Again") { updater.check() }.keyboardShortcut(.defaultAction)
            }
        case .checking:
            Button("Close") { dismiss() }
        default:
            Button("Check Again") { updater.check() }
            Button("OK") { dismiss() }.keyboardShortcut(.defaultAction)
        }
    }
}
