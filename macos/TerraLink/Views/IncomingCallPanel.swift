import AppKit
import SwiftUI

/// A borderless panel in the top-right corner that floats over every Space (including full-screen
/// apps) without stealing focus. macOS system notifications cannot show coloured buttons.
@MainActor
final class FloatingPanel {
    private var panel: NSPanel?
    /// Room left above it, for another panel.
    private let below: CGFloat

    init(below: CGFloat = 0) { self.below = below }

    /// Shows `view`, or puts it in the place of what is showing. Without a height it is as tall as it needs.
    func show<V: View>(_ view: V, width: CGFloat, height: CGFloat? = nil) {
        let host = FirstClickHostingView(rootView: view)
        let size = NSSize(width: width, height: height ?? host.fittingSize.height)
        host.frame = NSRect(origin: .zero, size: size)
        let isNew = panel == nil
        let panel = self.panel ?? make(size)
        panel.contentView = host
        let top = NSPoint(x: panel.frame.minX, y: panel.frame.maxY)
        panel.setContentSize(size)
        if isNew {
            if let area = (NSScreen.main ?? NSScreen.screens.first)?.visibleFrame {
                panel.setFrameOrigin(NSPoint(x: area.maxX - size.width - 12, y: area.maxY - size.height - 10 - below))
            }
            panel.alphaValue = 0
            panel.orderFrontRegardless()
            NSAnimationContext.runAnimationGroup { ctx in
                ctx.duration = 0.2
                panel.animator().alphaValue = 1
            }
        } else {
            panel.setFrameTopLeftPoint(top)  // where it was, also after being moved
        }
        self.panel = panel
    }

    private func make(_ size: NSSize) -> NSPanel {
        let panel = KeyablePanel(
            contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.isFloatingPanel = true
        panel.level = .statusBar
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        panel.hidesOnDeactivate = false
        panel.isMovableByWindowBackground = true
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = true
        return panel
    }

    func hide() {
        panel?.orderOut(nil)
        panel = nil
    }
}

/// The incoming-call banner, styled like Android's call notification: caller avatar, name, and round
/// red Decline / green Answer buttons.
@MainActor
final class IncomingCallPanel {
    private let panel = FloatingPanel()

    func show(name: String, mode: CallMode, group: Bool, onDecline: @escaping () -> Void, onAnswer: @escaping () -> Void) {
        panel.hide()
        panel.show(IncomingCallBanner(name: name, mode: mode, group: group, onDecline: onDecline, onAnswer: onAnswer), width: 380, height: 88)
    }

    func hide() { panel.hide() }
}

/// Borderless panels refuse key status by default; allow it so buttons respond on the first click.
private final class KeyablePanel: NSPanel {
    override var canBecomeKey: Bool { true }
}

/// Lets the very first click on a background (non-key) window press the button.
private final class FirstClickHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

private struct IncomingCallBanner: View {
    /// The caller's name, or "<group> · <host>" for a group call.
    let name: String
    let mode: CallMode
    let group: Bool
    let onDecline: () -> Void
    let onAnswer: () -> Void

    private var ptt: Bool { mode == .pushToTalk }

    var body: some View {
        HStack(spacing: 12) {
            ZStack(alignment: .bottomTrailing) {
                Circle()
                    .fill(Color.gray.opacity(0.55))
                    .frame(width: 46, height: 46)
                    .overlay {
                        if group {
                            GroupFigure(color: .white).frame(width: 46, height: 46)
                        } else {
                            Text(String(name.prefix(1)).uppercased())
                                .font(.system(size: 20, weight: .semibold))
                                .foregroundColor(.white)
                        }
                    }
                Image(nsImage: NSApp.applicationIconImage)
                    .resizable()
                    .frame(width: 18, height: 18)
                    .offset(x: 3, y: 3)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(name).font(.system(size: 15, weight: .semibold)).lineLimit(1)
                Text("Incoming \(group ? "group " : "")\(ptt ? "walkie-talkie" : "voice") call")
                    .font(.system(size: 13))
                    .foregroundColor(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            RoundCallButton(symbol: "phone.down.fill", color: .red, help: "Decline", action: onDecline)
            RoundCallButton(
                symbol: ptt ? "antenna.radiowaves.left.and.right" : "phone.fill",
                color: .green, help: "Answer", action: onAnswer
            )
        }
        .padding(.horizontal, 16)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5)
        )
    }
}

private struct RoundCallButton: View {
    let symbol: String
    let color: Color
    let help: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 17, weight: .semibold))
                .foregroundColor(.white)
                .frame(width: 44, height: 44)
                .background(Circle().fill(color))
        }
        .buttonStyle(.plain)
        .help(help)
        .accessibilityLabel(help)
    }
}
