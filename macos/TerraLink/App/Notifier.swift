import AppKit
import Foundation
import UserNotifications

/// macOS notification centre integration: message / missed-call banners with inline reply,
/// an Android-style incoming-call panel with Decline / Answer, and a ringtone while a call is ringing.
@MainActor
final class Notifier: NSObject, UNUserNotificationCenterDelegate {
    private enum ID {
        static let messageCategory = "message"
        static let reply = "reply"
        static let channelKey = "channel"
    }

    weak var model: AppModel?
    /// Quick Share's notifications are its own business: the chosen action and their user info go there.
    static var onQuickShare: ((String, [AnyHashable: Any]) -> Void)?
    nonisolated static let quickShareKey = "quickShare"
    private let center = UNUserNotificationCenter.current()
    private var ringTimer: Timer?
    private let ringSound = NSSound(named: "Submarine") ?? NSSound(named: "Glass")
    private let callPanel = IncomingCallPanel()

    func setUp() {
        center.delegate = self
        let reply = UNTextInputNotificationAction(
            identifier: ID.reply, title: "Reply", options: [],
            textInputButtonTitle: "Send", textInputPlaceholder: "Message"
        )
        center.setNotificationCategories([
            UNNotificationCategory(identifier: ID.messageCategory, actions: [reply], intentIdentifiers: []),
            UNNotificationCategory(identifier: QuickShareModel.notificationCategory, actions: [
                // Not by someone else, on a locked Mac.
                UNNotificationAction(identifier: QuickShareModel.acceptAction, title: "Accept", options: [.authenticationRequired]),
                UNNotificationAction(identifier: QuickShareModel.declineAction, title: "Decline", options: []),
            ], intentIdentifiers: []),
        ])
        center.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
    }

    // MARK: - Posting

    /// `groupName` is set for a group message: it becomes the title, and the sender leads the body.
    func showMessage(_ m: ChatMessage, channelKey: String, groupName: String?) {
        let content = UNMutableNotificationContent()
        // Group messages have no recipient either, so they are told apart by their group.
        let emergency = groupName == nil && m.recipientId == nil
        // An emergency carried here later says when it was sent.
        let sent = Date(timeIntervalSince1970: TimeInterval(m.timestampEpoch))
        let late = Date().timeIntervalSince(sent) > 600 ? " at " + DateFormatter.localizedString(from: sent, dateStyle: .none, timeStyle: .short) : ""
        content.title = groupName ?? (emergency ? "Emergency\(late) · \(m.senderName)" : m.senderName)
        if let call = m.call {
            let kind = call.mode == .pushToTalk ? "walkie-talkie" : "voice"
            content.body = groupName != nil ? "Missed group \(kind) call from \(m.senderName)" : "Missed \(kind) call"
        } else {
            // The location line shows as "📍 Location"; the message itself keeps the coordinates.
            // A voice message shows as "Voice message (0:12)".
            let text = messagePreview(m)
            content.body = groupName != nil ? "\(m.senderName): \(text)" : text
        }
        content.sound = .default
        content.threadIdentifier = channelKey
        content.userInfo = [ID.channelKey: channelKey]
        // Replying is possible in direct and group conversations.
        if !emergency && m.call == nil { content.categoryIdentifier = ID.messageCategory }
        center.add(UNNotificationRequest(identifier: m.messageId, content: content, trigger: nil))
    }

    func showAlert(_ a: LoudAlert) {
        let content = UNMutableNotificationContent()
        content.title = a.kind == .sos ? "SOS from \(a.name)" : "\(a.name) is ringing this device"
        content.body = a.kind == .sos ? "They need help. Click to see where they are." : "So that you or this device can be found."
        content.sound = .default
        content.userInfo = [ID.channelKey: a.peerId]
        center.add(UNNotificationRequest(identifier: Self.alertId(a), content: content, trigger: nil))
    }

    func clearAlert(_ a: LoudAlert) {
        center.removeDeliveredNotifications(withIdentifiers: [Self.alertId(a)])
    }

    private static func alertId(_ a: LoudAlert) -> String { "alert-\(a.peerId)-\(a.id)" }

    /// Shows the floating incoming-call panel (system notifications cannot have red/green buttons).
    /// For a group call `name` is "<group> · <host>".
    func showIncomingCall(from name: String, mode: CallMode, group: Bool) {
        callPanel.show(
            name: name, mode: mode, group: group,
            onDecline: { [weak self] in
                self?.callPanel.hide()
                self?.model?.declineIncoming()
            },
            onAnswer: { [weak self] in
                self?.callPanel.hide()
                NSApp.activate(ignoringOtherApps: true)
                NSApp.windows.first { !($0 is NSPanel) }?.makeKeyAndOrderFront(nil)
                self?.model?.acceptIncoming()
            }
        )
    }

    func cancelIncomingCall() {
        callPanel.hide()
    }

    /// Removes delivered banners for a conversation once the user opens it.
    func clear(channelKey: String) {
        center.getDeliveredNotifications { notes in
            let ids = notes.filter { $0.request.content.threadIdentifier == channelKey }.map(\.request.identifier)
            if !ids.isEmpty {
                UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ids)
            }
        }
    }

    // MARK: - Ringtone

    func startRinging() {
        guard ringTimer == nil else { return }
        ring()
        ringTimer = Timer.scheduledTimer(withTimeInterval: 2.5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.ring() }
        }
    }

    func stopRinging() {
        ringTimer?.invalidate()
        ringTimer = nil
        ringSound?.stop()
    }

    private func ring() {
        ringSound?.stop()
        ringSound?.play()
    }

    // MARK: - UNUserNotificationCenterDelegate

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        // Only posted while the app is in the background; show them even if it activated meanwhile.
        completionHandler([.banner, .list, .sound])
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let action = response.actionIdentifier
        let info = response.notification.request.content.userInfo
        if info[Self.quickShareKey] != nil {
            Task { @MainActor in
                if action != UNNotificationDismissActionIdentifier { Self.onQuickShare?(action, info) }
                completionHandler()
            }
            return
        }
        let channel = info[ID.channelKey] as? String
        let replyText = (response as? UNTextInputNotificationResponse)?.userText
        Task { @MainActor in
            self.handle(action: action, channel: channel, replyText: replyText)
            completionHandler()
        }
    }

    private func handle(action: String, channel: String?, replyText: String?) {
        guard let model else { return }
        switch action {
        case ID.reply:
            if let channel, let text = replyText {
                model.reply(to: channel, text: text)
            }
        case UNNotificationDismissActionIdentifier:
            break
        default:
            NSApp.activate(ignoringOtherApps: true)
            if let channel {
                model.selection = Channel(key: channel)
            }
        }
    }
}
