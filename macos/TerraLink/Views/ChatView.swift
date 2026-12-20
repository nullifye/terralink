import CoreLocation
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
    @State private var today = Date()
    /// "Share my location" (Emergency Channel): the fix waits above the field until Send.
    @State private var share: LocationShare = .idle
    @State private var locating: Task<Void, Never>?
    /// Voice messages (direct and group chats): the recorder, and a short note under the list.
    @StateObject private var recorder = VoiceRecorder()
    @State private var voiceHint: String?
    /// The message whose Message Info sheet is open, and those awaiting a confirmation.
    @State private var infoFor: MessageRef?
    @State private var deleting: ChatMessage?
    @State private var cancelling: ChatMessage?
    @State private var confirmDeleteChat = false

    private var messages: [ChatMessage] { model.messages[channel.key] ?? [] }

    private var peer: PeerInfo? {
        if case .peer(let id) = channel { return model.peers[id] }
        return nil
    }

    private var peerName: String {
        switch channel {
        case .peer(let id): return model.peerName(id)
        case .group(let id): return model.groupName(id)
        case .emergency: return "Peer"
        }
    }

    private var group: GroupInfo? {
        if case .group(let id) = channel { return model.groups[id] }
        return nil
    }

    /// A group this device has left (or was removed from): history only.
    private var readOnly: Bool { group?.left == true }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let p = peer, p.slowRoute { LoraBanner() } else if let p = peer, p.status.route == .bluetooth { BluetoothBanner(canCall: p.status.canCall, hint: p.status.callHint) }
            if case .peer(let id) = channel { ChatTrustBanner(peerId: id) }
            if let g = group { GroupBanner(left: g.left) }
            if searching && group == nil {
                searchBar
                Divider()
                searchResults
            } else {
                conversation
            }
            if channel == .emergency && share != .idle {
                Divider()
                LocationChip(share: share, onClear: clearShare)
            }
            if let hint = voiceHint {
                Divider()
                HStack(spacing: 8) {
                    Image(systemName: "mic.slash").foregroundColor(.secondary)
                    Text(hint)
                    Spacer()
                }
                .font(.callout)
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
            }
            Divider()
            if readOnly {
                Text("You're no longer in this group")
                    .foregroundColor(.secondary)
                    .frame(maxWidth: .infinity, minHeight: bottomBarHeight)
            } else if recorder.isRecording {
                RecordingBar(recorder: recorder, tint: .accentColor, onCancel: { recorder.cancel() }, onSend: finishRecording)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .frame(minHeight: bottomBarHeight)
            } else {
                Composer(
                    text: $draft,
                    placeholder: placeholder,
                    tint: channel == .emergency ? .red : .accentColor,
                    onSend: send,
                    canSendEmpty: share.location != nil,
                    onLocation: channel == .emergency ? shareLocation : nil,
                    locationBusy: share == .locating,
                    onMic: channel == .emergency ? nil : startRecording,
                    micHelp: model.call != nil ? "You can't record a voice message during a call" : nil
                )
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(minHeight: bottomBarHeight)
            }
        }
        // A recording belongs to the conversation it was started in, and stops for a call.
        .onChange(of: channel) { _ in
            recorder.cancel()
            voiceHint = nil
        }
        .onChange(of: model.call != nil) { inCall in if inCall { recorder.cancel() } }
        .onDisappear { recorder.cancel() }
    }

    private var placeholder: String {
        switch channel {
        case .emergency: return "Broadcast to everyone in range"
        case .group(let id): return "Message \(model.groupName(id))"
        case .peer: return "Message"
        }
    }

    private var conversation: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(spacing: 0) {
                    LazyVStack(alignment: .leading, spacing: 8, pinnedViews: [.sectionHeaders]) {
                        if model.hasEarlier[channel.key] == true {
                            Button("Show earlier messages") {
                                // Keep the message that was at the top in view.
                                if let first = model.loadEarlier(channel) {
                                    DispatchQueue.main.async { proxy.scrollTo(first, anchor: Self.belowLabel) }
                                }
                            }
                            .buttonStyle(.link)
                            .frame(maxWidth: .infinity)
                            .padding(.bottom, 4)
                        }
                        ForEach(MessageDay.split(messages)) { day in
                            Section {
                                ForEach(day.messages, id: \.messageId) { msg in
                                    Group {
                                        if let record = msg.call {
                                            CallNotice(message: msg, record: record, peerName: peerName,
                                                       highlighted: highlighted == msg.messageId)
                                                .contextMenu {
                                                    Button { infoFor = MessageRef(id: msg.messageId) } label: {
                                                        Label("Info", systemImage: "info.circle")
                                                    }
                                                    Button(role: .destructive) { deleting = msg } label: {
                                                        Label("Delete", systemImage: "trash")
                                                    }
                                                }
                                        } else {
                                            HStack(alignment: .bottom, spacing: 8) {
                                                // In a group, the sender's avatar sits beside the bubble's last line (never our own).
                                                if msg.groupId != nil && !msg.isOutgoing {
                                                    SenderAvatar(avatar: model.avatar(of: msg.senderId), name: msg.senderName)
                                                }
                                                MessageBubble(message: msg, showSender: channel == .emergency || !msg.isOutgoing,
                                                              highlighted: highlighted == msg.messageId,
                                                              showStatus: msg.groupId == nil,
                                                              onAction: { action in
                                                                  switch action {
                                                                  case .info: infoFor = MessageRef(id: msg.messageId)
                                                                  case .delete: deleting = msg
                                                                  case .cancelSending: cancelling = msg
                                                                  }
                                                              })
                                            }
                                        }
                                    }
                                    .id(msg.messageId)
                                }
                            } header: {
                                DayLabel(text: day.label(today: today))
                            }
                        }
                    }
                    .padding(14)
                    // After the padding, so "the bottom" is the very end of the list.
                    Color.clear.frame(height: 1).id(Self.bottomID)
                }
            }
            // At midnight (or after sleep, or a clock change) "Today" becomes "Yesterday".
            .onReceive(Self.dayChanges) { _ in today = Date() }
            // Only a new last message scrolls down: loading earlier ones keeps the place.
            .onChange(of: messages.last?.messageId) { _ in
                guard scrollTarget == nil else { return }
                DispatchQueue.main.async {
                    withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo(Self.bottomID, anchor: .bottom) }
                }
            }
            .onAppear {
                today = Date()
                if let target = scrollTarget {
                    show(target, proxy)
                } else {
                    toBottom(proxy)
                }
            }
        }
        .background(EmptyView().sheet(item: $infoFor) { ref in
            MessageInfoView(messageId: ref.id).environmentObject(model)
        })
        .alert("Delete this message?", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
               presenting: deleting) { m in
            Button("Delete", role: .destructive) { model.delete(m) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("It's removed from this device only.")
        }
        .background(EmptyView().alert("Cancel sending?",
                                      isPresented: Binding(get: { cancelling != nil }, set: { if !$0 { cancelling = nil } }),
                                      presenting: cancelling) { m in
            Button("Cancel Sending", role: .destructive) { model.delete(m) }
            Button("Keep", role: .cancel) {}
        } message: { _ in
            Text("If it's already in a mailbox on another device, it may still arrive.")
        })
    }

    private static let bottomID = "chat-bottom"
    private static let dayChanges = NotificationCenter.default.publisher(for: .NSCalendarDayChanged)
        .merge(with: NotificationCenter.default.publisher(for: .NSSystemTimeZoneDidChange),
               NotificationCenter.default.publisher(for: .NSSystemClockDidChange))
        .receive(on: RunLoop.main)
    /// Near the top, but clear of the day's label that floats there.
    private static let belowLabel = UnitPoint(x: 0.5, y: 0.1)

    /// Opens at the newest message. The lazy list measures rows as they come into view, so the
    /// first jump can land short of the end: it goes again once those rows are laid out.
    private func toBottom(_ proxy: ScrollViewProxy) {
        DispatchQueue.main.async { proxy.scrollTo(Self.bottomID, anchor: .bottom) }
        for delay in [0.15, 0.4] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { proxy.scrollTo(Self.bottomID, anchor: .bottom) }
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
                        ProfileAvatar(avatar: model.avatar(of: id), size: 24) {
                            Image(systemName: "person.crop.circle.fill").font(.title2).foregroundColor(.accentColor)
                        }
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
                    PeerInfoView(peerId: id).environmentObject(model).environmentObject(model.alerts)
                }
                Spacer()
                // Calls work up to 3 hops away; the core says when they can reach this peer.
                if let p = peer {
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
            case .group(let id):
                groupHeader(id)
            }
            // The core searches direct conversations and the Emergency Channel only.
            if group == nil {
                Button { searching ? closeSearch() : (searching = true) } label: {
                    Image(systemName: "magnifyingglass")
                }
                .buttonStyle(.borderless)
                .keyboardShortcut("f", modifiers: .command)
                .help("Search messages (⌘F)")
            }
            if channel == .emergency { emergencyMenu }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
    }

    /// The Emergency Channel has no info page, so its "Delete chat" is here. People's and groups' are there.
    private var emergencyMenu: some View {
        Menu {
            Button(role: .destructive) { confirmDeleteChat = true } label: {
                Label("Delete chat…", systemImage: "trash")
            }
            .disabled(messages.isEmpty && model.hasEarlier[channel.key] != true)
        } label: {
            Image(systemName: "ellipsis.circle")
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .help("More")
        .alert("Delete the Emergency Channel history?", isPresented: $confirmDeleteChat) {
            Button("Delete", role: .destructive) { model.deleteChat(channel) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Every broadcast is removed from this device only.")
        }
    }

    @ViewBuilder
    private func groupHeader(_ id: String) -> some View {
        let g = group
        Button { showInfo = true } label: {
            HStack(spacing: 10) {
                GroupAvatar(font: .title2, color: g?.left == true ? .secondary : .accentColor)
                VStack(alignment: .leading, spacing: 2) {
                    Text(model.groupName(id)).font(.headline).lineLimit(1)
                    Text(groupSubtitle(g))
                        .font(.caption)
                        .foregroundColor(.secondary)
                        .lineLimit(1)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Group info")
        .sheet(isPresented: $showInfo) {
            GroupInfoView(groupId: id).environmentObject(model)
        }
        Spacer()
        let callable = g.map { $0.canCall && !$0.left } ?? false
        let help = callable ? "" : (g?.left == true ? "You're no longer in this group" : "No member can be reached for a call right now")
        Button { model.placeGroupCall(id, mode: .fullDuplex) } label: {
            Label("Call group", systemImage: "phone.fill")
        }
        .disabled(model.call != nil || !callable)
        .help(help)
        Button { model.placeGroupCall(id, mode: .pushToTalk) } label: {
            Label("Group walkie-talkie", systemImage: "dot.radiowaves.left.and.right")
        }
        .disabled(model.call != nil || !callable)
        .help(help)
    }

    /// "4 members · 2 in reach".
    private func groupSubtitle(_ g: GroupInfo?) -> String {
        guard let g else { return "" }
        if g.left { return "You're no longer in this group" }
        let count = g.members.count == 1 ? "1 member" : "\(g.members.count) members"
        let reachable = g.members.filter { !$0.isMe && $0.isReachable }.count
        return "\(count) · \(reachable) in reach"
    }

    private func send() {
        let location = share.location
        guard location != nil || !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        model.send(draft, location: location)
        draft = ""
        clearShare()
    }

    private func startRecording() {
        guard model.call == nil else {
            showVoiceHint("You can't record a voice message during a call.")
            return
        }
        guard !recorder.isRecording else { return }
        let target = channel
        let model = self.model
        let recorder = self.recorder
        model.withMicrophone(purpose: "voice messages") {
            // The conversation may have changed, or a call started, while macOS asked.
            guard model.selection == target, model.call == nil else { return }
            model.player.stop()
            recorder.onLimit = { pcm in model.sendVoice(pcm, to: target) }
            do {
                try recorder.start()
                voiceHint = nil
            } catch {
                model.lastError = "Can't record: \(error.localizedDescription)"
            }
        }
    }

    private func finishRecording() {
        let pcm = recorder.stop()
        guard Double(pcm.count) >= VoiceClip.minSeconds * Double(VoiceClip.sampleRate) else {
            showVoiceHint("Too short to send. Record for at least half a second.")
            return
        }
        model.sendVoice(pcm, to: channel)
    }

    private func showVoiceHint(_ text: String) {
        voiceHint = text
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.5) {
            if voiceHint == text { voiceHint = nil }
        }
    }

    private func shareLocation() {
        locating?.cancel()
        share = .locating
        locating = Task {
            do {
                let fix = try await LocationProvider.shared.current()
                share = .ready(fix)
            } catch LocationProvider.Failure.cancelled {
                // Replaced by a newer request, or cancelled from the chip.
            } catch LocationProvider.Failure.denied {
                share = .failed("Location is off for TerraLink", settings: true)
            } catch {
                share = .failed("Location unavailable: a Mac finds its position from nearby Wi-Fi, which usually needs the internet", settings: false)
            }
        }
    }

    private func clearShare() {
        locating?.cancel()
        locating = nil
        if share == .locating { LocationProvider.shared.cancel() }
        share = .idle
    }
}

enum LocationShare: Equatable {
    case idle, locating
    case ready(CLLocation)
    case failed(String, settings: Bool)

    var location: CLLocation? {
        if case .ready(let l) = self { return l }
        return nil
    }
}

private func coordinates(_ lat: Double, _ lon: Double) -> String {
    String(format: "%.5f, %.5f", lat, lon)
}

/// Above the Emergency composer: finding a fix, the fix to be sent, or why there is none.
private struct LocationChip: View {
    let share: LocationShare
    let onClear: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            switch share {
            case .locating:
                ProgressView().controlSize(.small)
                Text("Getting your location…")
            case .ready(let l):
                Image(systemName: "mappin.circle.fill").foregroundColor(.red)
                Text(coordinates(l.coordinate.latitude, l.coordinate.longitude)
                     + (l.horizontalAccuracy >= 0 ? " · ±\(Int(l.horizontalAccuracy.rounded())) m" : ""))
                    .font(.system(size: 12, design: .monospaced))
            case .failed(let message, let settings):
                Image(systemName: "mappin.slash").foregroundColor(.secondary)
                Text(message).foregroundColor(.red).lineLimit(2)
                if settings {
                    Button("Open Settings") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .buttonStyle(.link)
                }
            case .idle:
                EmptyView()
            }
            Spacer()
            Button(action: onClear) { Image(systemName: "xmark.circle.fill").foregroundColor(.secondary) }
                .buttonStyle(.plain)
                .help(share == .locating ? "Cancel" : "Remove location")
        }
        .font(.callout)
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
    }
}

/// A shared location in a message: coordinates, accuracy, how far from you, and ways to use it.
struct LocationCard: View {
    let location: SharedLocation
    let label: String

    private var coords: String { coordinates(location.latitude, location.longitude) }

    private var detail: String {
        var parts: [String] = []
        if let a = location.accuracyM { parts.append("±\(a) m") }
        // Only from a fix the Mac already has (no prompt, no waiting).
        if let me = LocationProvider.shared.recent {
            parts.append(locationFromYou(myLatitude: me.coordinate.latitude, myLongitude: me.coordinate.longitude, location: location))
        }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: "mappin.circle.fill").foregroundColor(.red).font(.system(size: 18))
                VStack(alignment: .leading, spacing: 1) {
                    Text(coords).font(.system(size: 13, design: .monospaced)).textSelection(.enabled)
                    if !detail.isEmpty { Text(detail).font(.caption).foregroundColor(.secondary) }
                }
            }
            HStack(spacing: 14) {
                Button {
                    var url = URLComponents()
                    url.scheme = "maps"
                    url.queryItems = [URLQueryItem(name: "ll", value: "\(location.latitude),\(location.longitude)"),
                                      URLQueryItem(name: "q", value: label)]
                    if let u = url.url { NSWorkspace.shared.open(u) }
                } label: { Label("Open in Maps", systemImage: "map") }
                Button { MessageLinks.copy(coords) } label: { Label("Copy", systemImage: "doc.on.doc") }
            }
            .buttonStyle(.link)
            .font(.caption)
        }
        .padding(8)
        .background(Color(nsColor: .textBackgroundColor).opacity(0.6))
        .cornerRadius(8)
    }
}

/// A search hit: who, when, and the text with the match in bold.
private struct SearchResultRow: View {
    let message: ChatMessage
    let query: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(message.isOutgoing ? "You" : message.senderName).fontWeight(.semibold)
                Spacer()
                Text(PeerTelemetry.dateTime(message.timestampEpoch))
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

/// A group member's avatar beside their message: the profile icon, or their initials.
/// As tall as a one-line bubble.
private struct SenderAvatar: View {
    let avatar: UInt16
    let name: String
    private let size: CGFloat = 30

    var body: some View {
        ProfileAvatar(avatar: avatar, size: size) {
            Circle()
                .fill(Color.accentColor)
                .overlay(
                    Text(MeshLayout.initials(name))
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundColor(.white)
                )
                .frame(width: size, height: size)
                .accessibilityHidden(true)
        }
        .help(name)
    }
}

struct MessageBubble: View {
    @EnvironmentObject private var model: AppModel
    let message: ChatMessage
    let showSender: Bool
    var highlighted = false
    /// The mark of a direct message; own group messages show `GroupMark` instead.
    var showStatus = true
    /// Info, Delete and Cancel sending in the context menu, when set.
    var onAction: ((MessageAction) -> Void)?

    enum MessageAction { case info, delete, cancelSending }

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
                if message.isOutgoing, let r = message.receipts {
                    GroupMark(receipts: r)
                } else if message.isOutgoing && showStatus {
                    StatusMark(status: message.status)
                }
            }
            .font(.caption2)
            .foregroundColor(.secondary)
            // A shared location (the text's last line) shows as a card under the message.
            let located = splitLocation(text: message.text)
            let linked = MessageLinks.detect(located.body)
            VStack(alignment: .leading, spacing: 6) {
                if let voice = message.voice {
                    VoiceClipView(player: model.player, messageId: message.messageId, voice: voice)
                } else {
                    if !located.body.isEmpty { bubbleText(linked, plain: located.body) }
                    if let loc = located.location {
                        LocationCard(location: loc, label: message.isOutgoing ? "My location" : message.senderName)
                    }
                }
            }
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
                    // A voice message has no text to copy.
                    if message.voice == nil {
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
                    if let onAction {
                        Divider()
                        Button { onAction(.info) } label: { Label("Info", systemImage: "info.circle") }
                        // Still waiting to go out (queued, or kept in a mailbox for the recipient).
                        if message.isOutgoing && (message.status == .pending || message.status == .held) {
                            Button { onAction(.cancelSending) } label: { Label("Cancel sending", systemImage: "xmark.circle") }
                        }
                        Button(role: .destructive) { onAction(.delete) } label: { Label("Delete", systemImage: "trash") }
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
    func bubbleText(_ linked: MessageLinks.Result, plain: String) -> some View {
        // 14 pt, the same message size as on Android and Windows.
        Group {
            if linked.links.isEmpty {
                Text(plain).textSelection(.enabled)
            } else {
                Text(linked.text)
            }
        }
        .font(.system(size: 14))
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
        case .held:
            Image(systemName: "tray.and.arrow.down")
                .help("In a mailbox — another device keeps it until the recipient is back")
                .accessibilityLabel("In a mailbox")
        }
    }
}

/// An own group message: / and how many members have it, // when all do, /// when all read it.
struct GroupMark: View {
    let receipts: GroupReceipts

    var body: some View {
        let label = receipts.label
        if receipts.read >= receipts.members {
            Slashes(count: 3, color: .accentColor).help(label).accessibilityLabel(label)
        } else if receipts.delivered >= receipts.members {
            Slashes(count: 2, color: .green).help(label).accessibilityLabel(label)
        } else {
            HStack(spacing: 4) {
                Slashes(count: 1, color: .secondary)
                Text("\(receipts.delivered) of \(receipts.members)")
            }
            .help(label)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(label)
        }
    }
}

extension GroupReceipts {
    /// Who has the message, in words.
    var label: String {
        if read >= members { return "Read by everyone" }
        if delivered >= members { return "Delivered to everyone" }
        return "\(delivered) of \(members) members have it"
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
    /// Send is allowed with no text (a location is attached).
    var canSendEmpty = false
    /// Shows the "Share my location" pin when set.
    var onLocation: (() -> Void)?
    var locationBusy = false
    /// Records a voice message: shown instead of Send while there is nothing to send.
    var onMic: (() -> Void)?
    /// Why recording isn't possible right now (disables the mic).
    var micHelp: String?
    @State private var editorHeight: CGFloat = 17

    private var canSend: Bool { canSendEmpty || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        HStack(alignment: .bottom, spacing: 6) {
            if let onLocation {
                Button(action: onLocation) {
                    Image(systemName: "mappin.circle.fill")
                        .font(.system(size: 20))
                        .foregroundColor(locationBusy ? Color.secondary.opacity(0.35) : .red)
                        .frame(width: 24, height: bottomBarHeight - 16)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(locationBusy)
                .help("Share my location")
            }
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
            if let onMic, !canSend {
                Button(action: onMic) {
                    Image(systemName: "mic.fill")
                        .font(.system(size: 17))
                        .foregroundColor(micHelp == nil ? tint : Color.secondary.opacity(0.35))
                        .frame(width: 28, height: bottomBarHeight - 16)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(micHelp != nil)
                .help(micHelp ?? "Record a voice message")
                .accessibilityLabel("Record a voice message")
            } else {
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
        }
        .padding(.leading, onLocation == nil ? 12 : 6)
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

/// Under a group chat's header: those who are away get the messages later, or this device has left.
struct GroupBanner: View {
    let left: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: left ? "person.crop.circle.badge.xmark" : "info.circle").foregroundColor(.secondary)
            Text(left ? "You're no longer in this group. Its history stays here, read-only."
                      : "Members who are away may get messages up to a day later.")
                .font(.callout)
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(Color.secondary.opacity(0.08))
    }
}

struct BluetoothBanner: View {
    let canCall: Bool
    /// Why calls don't work over this link, when they don't (from the core).
    let hint: String

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "dot.radiowaves.left.and.right").foregroundColor(PeerTelemetry.bluetoothColor)
            Text(canCall ? "Bluetooth link: encrypted messages and calls work."
                         : "Bluetooth link: encrypted messages work. \(hint).")
                .font(.callout)
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(PeerTelemetry.bluetoothColor.opacity(0.12))
    }
}
