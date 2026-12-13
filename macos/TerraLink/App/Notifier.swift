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
        ])
        center.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
    }

    // MARK: - Posting

    func showMessage(_ m: ChatMessage, channelKey: String) {
        let content = UNMutableNotificationContent()
        let emergency = m.recipientId == nil
        content.title = emergency ? "Emergency · \(m.senderName)" : m.senderName
        if let call = m.call {
            content.body = "Missed \(call.mode == .pushToTalk ? "walkie-talkie" : "voice") call"
        } else {
            // The location line shows as "📍 Location"; the message itself keeps the coordinates.
            content.body = locationPreview(text: m.text)
        }
        content.sound = .default
        content.threadIdentifier = channelKey
        content.userInfo = [ID.channelKey: channelKey]
        // Replying is only possible in direct conversations.
        if !emergency && m.call == nil { content.categoryIdentifier = ID.messageCategory }
        center.add(UNNotificationRequest(identifier: m.messageId, content: content, trigger: nil))
    }

    /// Shows the floating incoming-call panel (system notifications cannot have red/green buttons).
    func showIncomingCall(from name: String, mode: CallMode) {
        callPanel.show(
            name: name, mode: mode,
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
        let channel = response.notification.request.content.userInfo[ID.channelKey] as? String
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
                model.selection = channel == Channel.emergency.key ? .emergency : .peer(channel)
            }
        }
    }
}
