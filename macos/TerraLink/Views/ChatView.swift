import SwiftUI

/// PRD §5.3 — minimalist message list with sender, timestamp and delivery/hop status.
struct ChatView: View {
    @EnvironmentObject private var model: AppModel
    let channel: Channel
    @State private var draft = ""
    @State private var showInfo = false

    private var messages: [ChatMessage] { model.messages[channel.key] ?? [] }

    private var peer: PeerInfo? {
        if case .peer(let id) = channel { return model.peers[id] }
        return nil
    }

    private var peerName: String {
        if case .peer(let id) = channel { return model.peerName(id) }
        return "Peer"
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let p = peer, p.slowRoute { LoraBanner() } else if let p = peer, PeerTelemetry.isBluetooth(p) { BluetoothBanner() }
            if case .peer(let id) = channel { ChatTrustBanner(peerId: id) }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(messages, id: \.messageId) { msg in
                            Group {
                                if let record = msg.call {
                                    CallNotice(message: msg, record: record, peerName: peerName)
                                } else {
                                    MessageBubble(message: msg, showSender: channel == .emergency || !msg.isOutgoing)
                                }
                            }
                            .id(msg.messageId)
                        }
                    }
                    .padding(14)
                }
                .onChange(of: messages.count) { _ in
                    if let last = messages.last {
                        withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo(last.messageId, anchor: .bottom) }
                    }
                }
                .onAppear {
                    if let last = messages.last { proxy.scrollTo(last.messageId, anchor: .bottom) }
                }
            }
            Divider()
            Composer(
                text: $draft,
                placeholder: channel == .emergency ? "Broadcast to everyone in range" : "Message",
                tint: channel == .emergency ? .red : .accentColor,
                onSend: send
            )
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(minHeight: bottomBarHeight)
        }
    }

    @ViewBuilder
    private var header: some View {
        HStack(spacing: 10) {
            switch channel {
            case .emergency:
                Image(systemName: "exclamationmark.triangle.fill").foregroundColor(.red).font(.title2)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Community Emergency Channel").font(.headline)
                    Text("Signed broadcast relayed up to 5 hops to every reachable node")
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
                Spacer()
            case .peer(let id):
                Button { showInfo = true } label: {
                    HStack(spacing: 10) {
                        Image(systemName: "person.crop.circle.fill").font(.title2).foregroundColor(.accentColor)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(model.peerName(id)).font(.headline)
                                if let p = peer {
                                    HopBadge(peer: p)
                                    BatteryIndicator(peer: p)
                                    SoundIndicator(peer: p)
                                }
                            }
                            Text(peer.map(PeerTelemetry.chatSubtitle) ?? "Out of range — messages are queued and delivered when a route appears")
                                .font(.caption)
                                .foregroundColor(.secondary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Peer info")
                .sheet(isPresented: $showInfo) {
                    PeerInfoView(peerId: id).environmentObject(model)
                }
                Spacer()
                if let p = peer, PeerTelemetry.isDirect(p) {
                    let help = PeerTelemetry.canCall(p) ? "" : PeerTelemetry.voiceNeedsWifi
                    Button { model.placeCall(to: id, mode: .fullDuplex) } label: {
                        Label("Call", systemImage: "phone.fill")
                    }
                    .disabled(model.call != nil || !PeerTelemetry.canCall(p))
                    .help(help)
                    Button { model.placeCall(to: id, mode: .pushToTalk) } label: {
                        Label("PTT", systemImage: "dot.radiowaves.left.and.right")
                    }
                    .disabled(model.call != nil || !PeerTelemetry.canCall(p))
                    .help(help)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
    }

    private func send() {
        guard !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        model.send(draft)
        draft = ""
    }
}

struct MessageBubble: View {
    @EnvironmentObject private var model: AppModel
    let message: ChatMessage
    let showSender: Bool

    static let timeFormat: DateFormatter = {
        let f = DateFormatter()
        f.dateStyle = .none
        f.timeStyle = .short
        return f
    }()

    private var time: String {
        Self.timeFormat.string(from: Date(timeIntervalSince1970: TimeInterval(message.timestampEpoch)))
    }

    var body: some View {
        VStack(alignment: message.isOutgoing ? .trailing : .leading, spacing: 3) {
            HStack(spacing: 4) {
                if showSender {
                    Text(message.isOutgoing ? "You" : message.senderName).fontWeight(.semibold)
                    Text("·")
                }
                Text(time)
                if !message.isOutgoing {
                    Text("·")
                    Text(message.hops <= 1 ? "Direct" : "\(message.hops) hops")
                }
                if message.isOutgoing {
                    StatusMark(status: message.status)
                }
            }
            .font(.caption2)
            .foregroundColor(.secondary)
            let linked = MessageLinks.detect(message.text)
            bubbleText(linked)
                .padding(.horizontal, 11)
                .padding(.vertical, 7)
                .background(message.isOutgoing ? Color.accentColor.opacity(0.22) : Color.secondary.opacity(0.14))
                .cornerRadius(10)
                .contextMenu {
                    // A failed direct message goes back in the queue with a fresh set of attempts.
                    if message.isOutgoing && message.status == .failed && message.recipientId != nil {
                        Button {
                            model.retry(message.messageId)
                        } label: {
                            Label("Retry", systemImage: "arrow.clockwise")
                        }
                    }
                    Button {
                        MessageLinks.copy(message.text)
                    } label: {
                        Label("Copy", systemImage: "doc.on.doc")
                    }
                    // One entry per link (up to 3), e.g. "Copy Phone Number (+60 12-345 6789)".
                    ForEach(linked.links.prefix(3), id: \.url) { link in
                        Button {
                            MessageLinks.copy(link.value)
                        } label: {
                            Label("\(link.kind.copyLabel) (\(link.value))", systemImage: link.kind.symbol)
                        }
                    }
                }
        }
        .frame(maxWidth: .infinity, alignment: message.isOutgoing ? .trailing : .leading)
    }
}

extension MessageBubble {
    /// Links open on click. Selectable text can swallow link clicks on macOS, so messages with links rely
    /// on the context menu for copying instead.
    @ViewBuilder
    func bubbleText(_ linked: MessageLinks.Result) -> some View {
        if linked.links.isEmpty {
            Text(message.text).textSelection(.enabled)
        } else {
            Text(linked.text)
        }
    }
}

/// Centered system-style row for a call event (completed, declined, missed …).
struct CallNotice: View {
    let message: ChatMessage
    let record: CallRecord
    let peerName: String

    private var ptt: Bool { record.mode == .pushToTalk }
    private var kind: String { ptt ? "walkie-talkie call" : "voice call" }

    private var content: (icon: String, text: String, alert: Bool) {
        let out = message.isOutgoing
        switch record.outcome {
        case .completed:
            let icon = ptt ? "antenna.radiowaves.left.and.right" : (out ? "phone.arrow.up.right.fill" : "phone.arrow.down.left.fill")
            return (icon, "\(ptt ? "Walkie-talkie" : "Voice call") · \(Self.duration(record.durationSecs))", false)
        case .declined:
            return ("phone.down.fill", out ? "\(peerName) declined your \(kind)" : "You declined a \(kind)", out)
        case .missed:
            return ("phone.down.circle.fill", "Missed \(kind)", true)
        case .noAnswer:
            return ("phone.arrow.up.right", "\(peerName) didn't answer", true)
        case .cancelled:
            return ("phone.down.fill", "Cancelled \(kind)", false)
        case .failed:
            return ("exclamationmark.triangle.fill", "\(ptt ? "Walkie-talkie call" : "Voice call") failed", true)
        }
    }

    static func duration(_ s: UInt32) -> String {
        s >= 3600 ? "\(s / 3600):\(pad2(s / 60 % 60)):\(pad2(s % 60))" : "\(pad2(s / 60)):\(pad2(s % 60))"
    }

    var body: some View {
        let c = content
        HStack(spacing: 6) {
            Image(systemName: c.icon).foregroundColor(c.alert ? .red : .secondary)
            Text(c.text).fontWeight(.medium).foregroundColor(c.alert ? .red : .primary)
            Text(MessageBubble.timeFormat.string(from: Date(timeIntervalSince1970: TimeInterval(message.timestampEpoch))))
                .foregroundColor(.secondary)
        }
        .font(.caption)
        .padding(.horizontal, 12)
        .padding(.vertical, 5)
        .background(Capsule().fill(Color.secondary.opacity(0.12)))
        .frame(maxWidth: .infinity)
        .padding(.vertical, 2)
    }
}

struct StatusMark: View {
    let status: DeliveryStatus

    var body: some View {
        switch status {
        case .pending:
            Image(systemName: "clock").help("Queued — waiting for a route")
        case .sent:
            TickShape.single.fill(Color.secondary).frame(width: 13, height: 13).help("Sent into the mesh")
        case .delivered:
            TickShape.double.fill(Color.green).frame(width: 13, height: 13).help("Delivered")
        case .failed:
            Image(systemName: "exclamationmark.triangle.fill").foregroundColor(.red).help("Not delivered")
        }
    }
}

/// Material "done" / "done_all" glyphs (24×24 grid), so ticks match the Android app.
struct TickShape: Shape {
    let polygons: [[CGPoint]]

    static let single = TickShape(polygons: [
        [.init(x: 9, y: 16.17), .init(x: 4.83, y: 12), .init(x: 3.41, y: 13.41), .init(x: 9, y: 19),
         .init(x: 21, y: 7), .init(x: 19.59, y: 5.59)],
    ])

    static let double = TickShape(polygons: [
        [.init(x: 18, y: 7), .init(x: 16.59, y: 5.59), .init(x: 10.25, y: 11.93), .init(x: 11.66, y: 13.34)],
        [.init(x: 22.24, y: 5.59), .init(x: 11.66, y: 16.17), .init(x: 7.48, y: 12), .init(x: 6.07, y: 13.41),
         .init(x: 11.66, y: 19), .init(x: 23.66, y: 7)],
        [.init(x: 0.41, y: 13.41), .init(x: 6, y: 19), .init(x: 7.41, y: 17.59), .init(x: 1.83, y: 12)],
    ])

    func path(in rect: CGRect) -> Path {
        let k = min(rect.width, rect.height) / 24
        var path = Path()
        for poly in polygons {
            path.addLines(poly.map { CGPoint(x: rect.minX + $0.x * k, y: rect.minY + $0.y * k) })
            path.closeSubpath()
        }
        return path
    }
}

/// Height of the bottom bars (chat composer and sidebar footer), so their dividers line up.
let bottomBarHeight: CGFloat = 52

/// iOS Messages-style composer: rounded field that grows with the text (1–6 lines, then scrolls),
/// send button pinned inside it at the bottom-right. Return sends; Shift/Option-Return adds a line.
struct Composer: View {
    @Binding var text: String
    let placeholder: String
    let tint: Color
    let onSend: () -> Void
    @State private var editorHeight: CGFloat = 17

    private var canSend: Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        HStack(alignment: .bottom, spacing: 6) {
            ZStack(alignment: .topLeading) {
                if text.isEmpty {
                    Text(placeholder)
                        .font(.system(size: 14))
                        .foregroundColor(.secondary)
                        .allowsHitTesting(false)
                }
                GrowingTextView(text: $text, height: $editorHeight, onSubmit: onSend)
                    .frame(height: editorHeight)
            }
            .padding(.vertical, (bottomBarHeight - 16 - 17) / 2)
            Button(action: onSend) {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.system(size: 24))
                    .foregroundColor(canSend ? tint : Color.secondary.opacity(0.35))
                    // One-line-tall slot: centred when the box is one line, then stays on the last line.
                    .frame(width: 28, height: bottomBarHeight - 16)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
            .help("Send (Return) · new line (Shift-Return)")
        }
        .padding(.leading, 12)
        .padding(.trailing, 5)
        .frame(minHeight: bottomBarHeight - 16)
        .background(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .fill(Color(nsColor: .textBackgroundColor))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1)
        )
    }
}

/// Plain-text NSTextView that reports its content height (clamped to `maxLines`).
struct GrowingTextView: NSViewRepresentable {
    @Binding var text: String
    @Binding var height: CGFloat
    var font: NSFont = .systemFont(ofSize: 14)
    var maxLines: Int = 6
    var onSubmit: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        let tv = scroll.documentView as! NSTextView
        tv.delegate = context.coordinator
        tv.font = font
        tv.textColor = .labelColor
        tv.drawsBackground = false
        tv.isRichText = false
        tv.allowsUndo = true
        tv.importsGraphics = false
        tv.isAutomaticQuoteSubstitutionEnabled = false
        tv.isAutomaticDashSubstitutionEnabled = false
        tv.textContainerInset = .zero
        tv.textContainer?.lineFragmentPadding = 0
        tv.string = text
        DispatchQueue.main.async {
            tv.window?.makeFirstResponder(tv)
            context.coordinator.recalc(tv)
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let tv = scroll.documentView as? NSTextView else { return }
        if tv.string != text {
            tv.string = text
            DispatchQueue.main.async { context.coordinator.recalc(tv) }
        }
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: GrowingTextView

        init(_ parent: GrowingTextView) { self.parent = parent }

        func textDidChange(_ note: Notification) {
            guard let tv = note.object as? NSTextView else { return }
            parent.text = tv.string
            recalc(tv)
        }

        func textView(_ tv: NSTextView, doCommandBy selector: Selector) -> Bool {
            guard selector == #selector(NSResponder.insertNewline(_:)) else { return false }
            let flags = NSApp.currentEvent?.modifierFlags ?? []
            if flags.contains(.shift) || flags.contains(.option) {
                tv.insertNewlineIgnoringFieldEditor(nil)
            } else {
                parent.onSubmit()
            }
            return true
        }

        func recalc(_ tv: NSTextView) {
            guard let lm = tv.layoutManager, let tc = tv.textContainer else { return }
            lm.ensureLayout(for: tc)
            let line = lm.defaultLineHeight(for: parent.font)
            let used = lm.usedRect(for: tc).height
            let h = min(max(used, line), line * CGFloat(parent.maxLines)).rounded(.up)
            if abs(parent.height - h) > 0.5 {
                parent.height = h
            }
            tv.scrollRangeToVisible(tv.selectedRange())
        }
    }
}

/// Shown in a chat whose peer is reached over a Bluetooth link.
struct LoraBanner: View {
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "antenna.radiowaves.left.and.right").foregroundColor(PeerTelemetry.loraColor)
            Text("LoRa link: text only, and messages can take a minute. Keep them short.")
                .font(.callout)
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(PeerTelemetry.loraColor.opacity(0.14))
    }
}

struct BluetoothBanner: View {
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "dot.radiowaves.left.and.right").foregroundColor(PeerTelemetry.bluetoothColor)
            Text("Bluetooth link: encrypted messages work. \(PeerTelemetry.voiceNeedsWifi).")
                .font(.callout)
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(PeerTelemetry.bluetoothColor.opacity(0.12))
    }
}
