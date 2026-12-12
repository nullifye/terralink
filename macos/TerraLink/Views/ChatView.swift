import SwiftUI

/// PRD §5.3 — minimalist message list with sender, timestamp and delivery/hop status.
struct ChatView: View {
    @EnvironmentObject private var model: AppModel
    let channel: Channel
    @State private var draft = ""
    @State private var showInfo = false
    @State private var searching = false
    @State private var query = ""
    @State private var results: [ChatMessage] = []
    /// A message to bring into view (a search result), and one to highlight briefly.
    @State private var scrollTarget: String?
    @State private var highlighted: String?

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
            if let p = peer, p.slowRoute { LoraBanner() } else if let p = peer, p.status.route == .bluetooth { BluetoothBanner(hint: p.status.callHint) }
            if case .peer(let id) = channel { ChatTrustBanner(peerId: id) }
            if searching {
                searchBar
                Divider()
                searchResults
            } else {
                conversation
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

    private var conversation: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 8) {
                    if model.hasEarlier[channel.key] == true {
                        Button("Show earlier messages") {
                            // Keep the message that was at the top in view.
                            if let first = model.loadEarlier(channel) {
                                DispatchQueue.main.async { proxy.scrollTo(first, anchor: .top) }
                            }
                        }
                        .buttonStyle(.link)
                        .frame(maxWidth: .infinity)
                        .padding(.bottom, 4)
                    }
                    ForEach(messages, id: \.messageId) { msg in
                        Group {
                            if let record = msg.call {
                                CallNotice(message: msg, record: record, peerName: peerName,
                                           highlighted: highlighted == msg.messageId)
                            } else {
                                MessageBubble(message: msg, showSender: channel == .emergency || !msg.isOutgoing,
                                              highlighted: highlighted == msg.messageId)
                            }
                        }
                        .id(msg.messageId)
                    }
                }
                .padding(14)
            }
            // Only a new last message scrolls down: loading earlier ones keeps the place.
            .onChange(of: messages.last?.messageId) { _ in
                guard scrollTarget == nil, let last = messages.last else { return }
                withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo(last.messageId, anchor: .bottom) }
            }
            .onAppear {
                if let target = scrollTarget {
                    show(target, proxy)
                } else if let last = messages.last {
                    proxy.scrollTo(last.messageId, anchor: .bottom)
                }
            }
        }
    }

    /// Scrolls to a search result and highlights it for a moment.
    private func show(_ id: String, _ proxy: ScrollViewProxy) {
        DispatchQueue.main.async {
            proxy.scrollTo(id, anchor: .center)
            scrollTarget = nil
            withAnimation(.easeIn(duration: 0.2)) { highlighted = id }
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
                if highlighted == id { withAnimation(.easeOut(duration: 0.9)) { highlighted = nil } }
            }
        }
    }

    private var searchBar: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundColor(.secondary)
            TextField(channel == .emergency ? "Search the Emergency Channel" : "Search this conversation", text: $query)
                .textFieldStyle(.plain)
                .onSubmit { results = model.search(channel, query) }
                .onChange(of: query) { q in results = model.search(channel, q) }
            Button("Done") { closeSearch() }
                .keyboardShortcut(.cancelAction)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    @ViewBuilder
    private var searchResults: some View {
        if query.trimmingCharacters(in: .whitespaces).isEmpty {
            placeholder("Type to search messages.")
        } else if results.isEmpty {
            placeholder("No messages match “\(query)”.")
        } else {
            List(results, id: \.messageId) { m in
                Button {
                    model.jump(channel, to: m.messageId)
                    scrollTarget = m.messageId
                    closeSearch()
                } label: {
                    SearchResultRow(message: m, query: query)
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func placeholder(_ text: String) -> some View {
        Text(text).foregroundColor(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func closeSearch() {
        searching = false
        query = ""
        results = []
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
                if let p = peer, p.status.isDirect {
                    let help = p.status.canCall ? "" : p.status.callHint
                    Button { model.placeCall(to: id, mode: .fullDuplex) } label: {
                        Label("Call", systemImage: "phone.fill")
                    }
                    .disabled(model.call != nil || !p.status.canCall)
                    .help(help)
                    Button { model.placeCall(to: id, mode: .pushToTalk) } label: {
                        Label("PTT", systemImage: "dot.radiowaves.left.and.right")
                    }
                    .disabled(model.call != nil || !p.status.canCall)
                    .help(help)
                }
            }
            Button { searching ? closeSearch() : (searching = true) } label: {
                Image(systemName: "magnifyingglass")
            }
            .buttonStyle(.borderless)
            .keyboardShortcut("f", modifiers: .command)
            .help("Search messages (⌘F)")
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

/// A search hit: who, when, and the text with the match in bold.
private struct SearchResultRow: View {
    let message: ChatMessage
    let query: String

    private static let dateFormat: DateFormatter = {
        let f = DateFormatter()
        f.dateStyle = .medium
        f.timeStyle = .short
        return f
    }()

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(message.isOutgoing ? "You" : message.senderName).fontWeight(.semibold)
                Spacer()
                Text(Self.dateFormat.string(from: Date(timeIntervalSince1970: TimeInterval(message.timestampEpoch))))
                    .foregroundColor(.secondary)
            }
            .font(.caption)
            highlightedText.lineLimit(3)
        }
        .padding(.vertical, 3)
        .contentShape(Rectangle())
    }

    private var highlightedText: Text {
        let text = message.text
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty, let r = text.range(of: q, options: [.caseInsensitive, .diacriticInsensitive]) else {
            return Text(text)
        }
        return Text(text[..<r.lowerBound]) + Text(text[r]).bold() + Text(text[r.upperBound...])
    }
}

struct MessageBubble: View {
    @EnvironmentObject private var model: AppModel
    let message: ChatMessage
    let showSender: Bool
    var highlighted = false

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
                // A search result flashes: the bubble lights up and fades back to its own colour.
                .background(highlighted ? Color.orange.opacity(0.45)
                            : message.isOutgoing ? Color.accentColor.opacity(0.22) : Color.secondary.opacity(0.14))
                .cornerRadius(10)
                .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.orange, lineWidth: 2).opacity(highlighted ? 1 : 0))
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
    var highlighted = false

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
        .background(Capsule().fill(highlighted ? Color.orange.opacity(0.45) : Color.secondary.opacity(0.12)))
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
            Slashes(count: 1, color: .secondary).help("Sent into the mesh").accessibilityLabel("Sent")
        case .delivered:
            Slashes(count: 2, color: .green).help("Delivered").accessibilityLabel("Delivered")
        case .read:
            Slashes(count: 3, color: .accentColor).help("Read").accessibilityLabel("Read")
        case .failed:
            Image(systemName: "exclamationmark.triangle.fill").foregroundColor(.red).help("Not delivered")
        }
    }
}

/// `count` slashes rising left to right, bottom-aligned: / sent, // delivered, /// read.
struct Slashes: View {
    let count: Int
    let color: Color
    private static let heights: [CGFloat] = [0.5, 0.75, 1]
    private let height: CGFloat = 11
    private let gap: CGFloat = 3.5
    private let lean: CGFloat = 0.4
    private let line: CGFloat = 1.5

    var body: some View {
        Path { p in
            let pad = line / 2
            let full = height - 2 * pad
            for i in 0..<count {
                let h = full * Self.heights[i]
                let x = pad + CGFloat(i) * gap
                p.move(to: CGPoint(x: x, y: height - pad))
                p.addLine(to: CGPoint(x: x + h * lean, y: height - pad - h))
            }
        }
        .stroke(color, style: StrokeStyle(lineWidth: line, lineCap: .round))
        .frame(width: gap * CGFloat(count - 1) + height * lean + line, height: height)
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
    /// Why calls don't work over this link (from the core).
    let hint: String

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "dot.radiowaves.left.and.right").foregroundColor(PeerTelemetry.bluetoothColor)
            Text("Bluetooth link: encrypted messages work. \(hint).")
                .font(.callout)
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(PeerTelemetry.bluetoothColor.opacity(0.12))
    }
}
