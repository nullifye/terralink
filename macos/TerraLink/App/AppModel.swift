import AppKit
import AVFoundation
import CoreLocation
import Foundation
import Network
import SwiftUI

enum Channel: Hashable {
    case emergency
    case peer(String)
    case group(String)

    private static let groupPrefix = "#group:"

    var key: String {
        switch self {
        case .emergency: return "#emergency"
        case .peer(let id): return id
        case .group(let id): return Self.groupPrefix + id
        }
    }

    /// The channel a `key` names (a notification's thread, for example).
    init(key: String) {
        if key == Channel.emergency.key {
            self = .emergency
        } else if key.hasPrefix(Self.groupPrefix) {
            self = .group(String(key.dropFirst(Self.groupPrefix.count)))
        } else {
            self = .peer(key)
        }
    }
}

enum BeaconMode: String, CaseIterable, Identifiable {
    case emergency
    case eco

    var id: String { rawValue }
    var seconds: UInt32 { self == .emergency ? 5 : 30 }
    var label: String { self == .emergency ? "Emergency (5 s)" : "Eco (30 s)" }
}

struct ActiveCall: Equatable {
    /// The other device, or the host of a group call (this device's own id when it hosts).
    var peerId: String
    var state: CallState
    var mode: CallMode
    /// Set for a group call.
    var groupId: String?
}

/// Forwards core callbacks (delivered on the Rust network thread) to the main actor.
final class CoreEventBridge: NodeEventHandler {
    weak var model: AppModel?

    init(model: AppModel) { self.model = model }

    func onPeerUpserted(peer: PeerInfo) {
        DispatchQueue.main.async { self.model?.peerUpserted(peer) }
    }
    func onPeerLost(peerId: String) {
        DispatchQueue.main.async { self.model?.peerLost(peerId) }
    }
    func onMessageReceived(message: ChatMessage) {
        DispatchQueue.main.async { self.model?.messageReceived(message) }
    }
    func onMessageStatus(messageId: String, status: DeliveryStatus) {
        DispatchQueue.main.async { self.model?.changeMessage(messageId) { $0.status = status } }
    }
    func onGroupReceipts(messageId: String, receipts: GroupReceipts) {
        DispatchQueue.main.async { self.model?.changeMessage(messageId) { $0.receipts = receipts } }
    }
    func onCallStateChanged(peerId: String, state: CallState, mode: CallMode, groupId: String?) {
        DispatchQueue.main.async { self.model?.callStateChanged(peerId, state, mode, groupId) }
    }
    /// In a group walkie-talkie call `peerId` is whoever is talking.
    func onRemotePtt(peerId: String, talking: Bool) {
        DispatchQueue.main.async { self.model?.remotePtt(peerId, talking) }
    }
    func onCallParticipants(participants: [String]) {
        DispatchQueue.main.async { self.model?.callParticipants = participants }
    }
    func onGroupUpdated(group: GroupInfo) {
        DispatchQueue.main.async { self.model?.groupUpdated(group) }
    }
    func onGroupRemoved(groupId: String) {
        DispatchQueue.main.async { self.model?.groupRemoved(groupId) }
    }
    func onAlert(alert: LoudAlert) {
        DispatchQueue.main.async { self.model?.alerts.received(alert) }
    }
    func onRingState(peerId: String, state: AlertState) {
        DispatchQueue.main.async { self.model?.alerts.ringChanged(peerId, state) }
    }
    func onSosChanged() {
        DispatchQueue.main.async { self.model?.alerts.sosChanged() }
    }
}

@MainActor
final class AppModel: ObservableObject {
    nonisolated static let listenPort: UInt16 = 45001

    @Published var displayName: String = UserDefaults.standard.string(forKey: "displayName") ?? ""
    @Published private(set) var isRunning = false
    @Published private(set) var identity: LocalIdentity?
    @Published private(set) var peers: [String: PeerInfo] = [:]
    /// The diagnostics sheet is open.
    @Published var showDiagnostics = false
    @Published var selection: Channel? = .emergency {
        didSet { selectionChanged() }
    }
    @Published private(set) var messages: [String: [ChatMessage]] = [:]
    @Published private(set) var unread: [String: Int] = [:] {
        didSet {
            let total = unread.values.reduce(0, +)
            NSApp.dockTile.badgeLabel = total > 0 ? String(total) : nil
        }
    }
    @Published private(set) var call: ActiveCall?
    @Published private(set) var stats: CallStats?
    /// Who is talking in a walkie-talkie call right now (any participant of a group call).
    @Published private(set) var talking: Set<String> = []
    var remoteTalking: Bool { !talking.isEmpty }
    /// Everyone in the group call now, the host first, this device included.
    @Published fileprivate(set) var callParticipants: [String] = []
    @Published private(set) var pttActive = false
    @Published var muted = false {
        didSet { setMicMuted(muted: muted) }
    }
    @Published private(set) var connectivity = Connectivity.current(bluetooth: false, expensive: false)
    /// The network path is expensive: macOS's sign of a phone's hotspot.
    private var onExpensivePath = false
    private var pathMonitor: NWPathMonitor?
    /// A network change waiting out its debounce.
    private var pendingRefresh: Task<Void, Never>?
    /// Bluetooth is on, so Bluetooth links can carry messages when no IP network is up.
    @Published private(set) var bluetoothOn = false
    /// Every peer seen before (trusted first, then most recent), including blocked ones.
    @Published private(set) var known: [SavedPeerRecord] = []
    /// Groups this device is (or was) in, by id. Left groups stay, read-only.
    @Published private(set) var groups: [String: GroupInfo] = [:]
    /// The newest message of each group, for the sidebar preview.
    @Published private(set) var groupLast: [String: ChatMessage] = [:]
    /// Strangers' direct messages arrive as silent requests and their calls are declined.
    @Published private(set) var trustedOnly = false
    /// Senders are told when their direct messages are read.
    @Published private(set) var readReceipts = true
    /// Per conversation: older messages may exist beyond what is loaded.
    @Published private(set) var hasEarlier: [String: Bool] = [:]
    /// The setup check sheet is open.
    @Published var showSetupCheck = false
    /// Peer awaiting the "Block?" confirmation alert.
    @Published var blockCandidate: String?
    @Published var beaconMode: BeaconMode = BeaconMode(rawValue: UserDefaults.standard.string(forKey: "beaconMode") ?? "") ?? .emergency {
        didSet {
            UserDefaults.standard.set(beaconMode.rawValue, forKey: "beaconMode")
            setBeaconInterval(secs: beaconMode.seconds)
        }
    }
    @Published var lastError: String?
    /// Core view of attached LoRa radios, and pinned sites (refreshed while Settings shows them).
    @Published private(set) var radios: [RadioStatus] = []
    @Published private(set) var pinned: [PinnedSite] = []
    /// This device's profile icon (0 = none; see `ProfileIcon`).
    @Published private(set) var avatar: UInt16 = 0
    /// What this device keeps for peers who are away (refreshed while Settings shows it).
    @Published private(set) var mailbox: MailboxUsage?
    /// Plays voice messages, one at a time.
    let player = VoicePlayer()
    /// The Meshtastic LoRa radio driver.
    let lora = LoraRadio()
    /// Ring and SOS.
    let alerts = AlertCenter()

    private var bridge: CoreEventBridge?
    private let audio = MacAudioEngine()
    private let ble = BleBeacon()
    private var battery: BatteryMonitor?
    private var sound: SoundMonitor?
    /// The network last reported to the core (mode and address).
    private var advertised: Connectivity?
    private let notifier = Notifier()
    private let ringback = Ringback()
    private var statsTimer: Timer?
    private var networkTimer: Timer?
    private var didAutoStart = false

    var sortedPeers: [PeerInfo] {
        peers.values.sorted {
            ($0.hopCount, $0.displayName.lowercased()) < ($1.hopCount, $1.displayName.lowercased())
        }
    }

    func peerName(_ id: String) -> String {
        if let p = peers[id] { return p.displayName }
        if let k = knownPeer(id), !k.displayName.isEmpty { return k.displayName }
        // A group member this device has never met directly.
        for g in groups.values {
            if let m = g.members.first(where: { $0.peerId == id }), !m.displayName.isEmpty { return m.displayName }
        }
        return "Peer \(id.prefix(6))"
    }

    /// "You" for this device, otherwise the peer's name (call participants).
    func personName(_ id: String) -> String {
        id == identity?.peerId ? "You" : peerName(id)
    }

    /// Groups by name (current ones before left ones).
    var sortedGroups: [GroupInfo] {
        groups.values.sorted { ($0.left ? 1 : 0, $0.name.lowercased()) < ($1.left ? 1 : 0, $1.name.lowercased()) }
    }

    /// Trusted peers that can be added to a group (blocked ones excluded).
    var groupCandidates: [SavedPeerRecord] {
        known.filter { $0.isTrusted && !$0.isBlocked && $0.peerId != identity?.peerId }
            .sorted { peerName($0.peerId).lowercased() < peerName($1.peerId).lowercased() }
    }

    func knownPeer(_ id: String) -> SavedPeerRecord? { known.first { $0.peerId == id } }

    /// Known devices that are not nearby right now.
    var offlineKnown: [SavedPeerRecord] { known.filter { peers[$0.peerId] == nil } }

    // MARK: - Trust & blocking

    func refreshKnown() {
        guard isRunning else { return }
        known = getKnownPeers()
    }

    func setTrustedOnly(_ enabled: Bool) {
        guard isRunning else { return }
        setTrustedOnlyMode(enabled: enabled)
        trustedOnly = getTrustedOnlyMode()
    }

    func setReadReceipts(_ enabled: Bool) {
        guard isRunning else { return }
        TerraLink.setReadReceipts(enabled: enabled)
        readReceipts = getReadReceipts()
    }

    // MARK: - Unread, history and search

    private func peerId(of channel: Channel) -> String? {
        if case .peer(let id) = channel { return id }
        return nil
    }

    /// Unread counts come from the core, so they survive restarts. Blocked peers don't show.
    private func refreshUnread() {
        var counts: [String: Int] = [:]
        for u in getUnreadCounts() {
            // A group's count has `groupId` set and no `peerId`; neither set is the Emergency Channel.
            let key: String
            if let gid = u.groupId {
                key = Channel.group(gid).key
            } else if let id = u.peerId {
                if knownPeer(id)?.isBlocked == true { continue }
                key = id
            } else {
                key = Channel.emergency.key
            }
            counts[key] = Int(u.count)
        }
        if counts != unread { unread = counts }
    }

    /// The user is looking at `channel`: its messages are read (and read receipts go out).
    private func markSeen(_ channel: Channel) {
        if case .group(let id) = channel {
            markGroupRead(groupId: id)
        } else {
            markRead(peerId: peerId(of: channel))
        }
        refreshUnread()
        notifier.clear(channelKey: channel.key)
    }

    /// Loads the page of messages before the oldest one shown. Returns the id that was oldest,
    /// to keep it in view.
    @discardableResult
    func loadEarlier(_ channel: Channel) -> String? {
        guard let first = messages[channel.key]?.first?.messageId else { return nil }
        let older: [ChatMessage]
        if case .group(let id) = channel {
            older = getGroupHistoryBefore(groupId: id, beforeMessageId: first, limit: Self.page)
        } else {
            older = getMessageHistoryBefore(peerId: peerId(of: channel), beforeMessageId: first, limit: Self.page)
        }
        hasEarlier[channel.key] = older.count == Int(Self.page)
        if !older.isEmpty { messages[channel.key] = older + (messages[channel.key] ?? []) }
        return first
    }

    /// The core searches direct conversations and the Emergency Channel only.
    func search(_ channel: Channel, _ query: String) -> [ChatMessage] {
        if case .group = channel { return [] }
        return searchMessages(peerId: peerId(of: channel), query: query, limit: 200)
    }

    /// Shows a conversation from `messageId` on (a search result), with earlier pages on request.
    func jump(_ channel: Channel, to messageId: String) {
        if case .group = channel { return }
        let list = getMessageHistoryFrom(peerId: peerId(of: channel), messageId: messageId, limit: 2000)
        guard !list.isEmpty else { return }
        messages[channel.key] = list
        hasEarlier[channel.key] = true
    }

    private static let page: UInt32 = 200

    func setTrusted(_ peerId: String, _ trusted: Bool) {
        guarded("update trust") { try setPeerTrusted(peerId: peerId, trusted: trusted) }
    }

    func setBlocked(_ peerId: String, _ blocked: Bool) {
        guarded(blocked ? "block" : "unblock") {
            try setPeerBlocked(peerId: peerId, blocked: blocked)
            if blocked {
                peers.removeValue(forKey: peerId)
                unread[peerId] = nil
                notifier.clear(channelKey: peerId)
            }
        }
    }

    private func guarded(_ what: String, _ action: () throws -> Void) {
        do {
            try action()
        } catch {
            lastError = "Could not \(what): \(describe(error))"
        }
        refreshKnown()
    }

    // MARK: - Groups

    /// Loads every group and its newest message (for the sidebar preview).
    private func refreshGroups() {
        var all: [String: GroupInfo] = [:]
        var last: [String: ChatMessage] = [:]
        for g in listGroups() {
            all[g.groupId] = g
            last[g.groupId] = getGroupHistory(groupId: g.groupId, limit: 1).last
        }
        groups = all
        groupLast = last
    }

    /// Creates a group of trusted peers and opens it.
    @discardableResult
    func createGroup(name: String, members: [String]) -> Bool {
        groupAction("create the group") {
            let g = try TerraLink.createGroup(name: name, memberIds: members)
            groups[g.groupId] = g
            selection = .group(g.groupId)
        }
    }

    @discardableResult
    func addMembers(_ groupId: String, _ members: [String]) -> Bool {
        groupAction("add members") {
            let g = try addGroupMembers(groupId: groupId, memberIds: members)
            groups[g.groupId] = g
        }
    }

    @discardableResult
    func removeMember(_ groupId: String, _ peerId: String) -> Bool {
        groupAction("remove \(peerName(peerId))") {
            let g = try removeGroupMember(groupId: groupId, peerId: peerId)
            groups[g.groupId] = g
        }
    }

    @discardableResult
    func renameGroup(_ groupId: String, _ name: String) -> Bool {
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !n.isEmpty else { return false }
        return groupAction("rename the group") {
            let g = try TerraLink.renameGroup(groupId: groupId, name: n)
            groups[g.groupId] = g
        }
    }

    /// Leaves a group (the admin leaving ends it for everyone). Its history stays, read-only.
    @discardableResult
    func leaveGroup(_ groupId: String) -> Bool {
        groupAction("leave the group") {
            try TerraLink.leaveGroup(groupId: groupId)
            groupRemoved(groupId)
        }
    }

    /// Leaves the group if still in it (its creator ends it for everyone), then removes it and its
    /// messages from this Mac. Works with the creator gone.
    @discardableResult
    func deleteGroup(_ groupId: String) -> Bool {
        player.stop()
        return groupAction("delete the group") {
            do {
                try TerraLink.deleteGroup(groupId: groupId)
            } catch TerraLinkError.GroupNotFound {
                // Already gone: only the sidebar still had it.
            }
            forgetGroup(groupId)
        }
    }

    /// Takes a deleted group out of the app.
    private func forgetGroup(_ groupId: String) {
        let channel = Channel.group(groupId)
        if selection == channel { selection = .emergency }
        groups[groupId] = nil
        groupLast[groupId] = nil
        messages[channel.key] = nil
        hasEarlier[channel.key] = nil
        refreshUnread()
        notifier.clear(channelKey: channel.key)
    }

    /// Runs a group change; the group errors explain themselves, others say what failed.
    private func groupAction(_ what: String, _ action: () throws -> Void) -> Bool {
        do {
            try action()
            return true
        } catch {
            switch error as? TerraLinkError {
            case .NotGroupAdmin, .GroupNotFound, .GroupFull: lastError = describe(error)
            default: lastError = "Could not \(what): \(describe(error))"
            }
            return false
        }
    }

    fileprivate func groupUpdated(_ g: GroupInfo) {
        if groups[g.groupId] != g { groups[g.groupId] = g }
    }

    /// This device left or was removed: keep the group, now marked left, for its history. The core
    /// no longer knows a deleted one.
    fileprivate func groupRemoved(_ groupId: String) {
        guard isRunning else { return }
        if let g = getGroup(groupId: groupId) {
            groups[groupId] = g
        } else if groups[groupId] != nil {
            forgetGroup(groupId)
        }
    }

    // MARK: - Lifecycle

    func autoStartIfConfigured() {
        guard !didAutoStart, !isRunning else { return }
        didAutoStart = true
        if !displayName.trimmingCharacters(in: .whitespaces).isEmpty {
            start()
        }
    }

    func start() {
        let name = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, !isRunning else { return }
        do {
            let support = try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            let dir = support.appendingPathComponent("TerraLink", isDirectory: true)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

            notifier.model = self
            notifier.setUp()
            let bridge = CoreEventBridge(model: self)
            self.bridge = bridge
            try startNode(
                config: NodeConfig(
                    displayName: name,
                    storageDir: dir.path,
                    listenPort: Self.listenPort,
                    beaconIntervalSecs: beaconMode.seconds,
                    enableDiscovery: true,
                    deviceBrand: DeviceInfo.brand,
                    deviceModel: DeviceInfo.model,
                    osVersion: DeviceInfo.osVersion,
                    appVersion: DeviceInfo.appVersion
                ),
                handler: bridge
            )
            UserDefaults.standard.set(name, forKey: "displayName")
            identity = localIdentity()
            isRunning = true
            lastError = nil
            for p in listPeers() { peers[p.peerId] = p }
            trustedOnly = getTrustedOnlyMode()
            readReceipts = getReadReceipts()
            alerts.model = self
            alerts.nodeStarted()
            avatar = getAvatar()
            refreshMailbox()
            player.onError = { [weak self] in self?.lastError = $0 }
            // The first time the radio starts, show what is ready and what still needs a hand.
            if !UserDefaults.standard.bool(forKey: "setupCheckShown") {
                UserDefaults.standard.set(true, forKey: "setupCheckShown")
                showSetupCheck = true
            }
            refreshKnown()
            refreshGroups()
            refreshUnread()
            selectionChanged()
            ble.onPeerAddress = { ip, port in
                try? registerExternalPeer(ipAddress: ip, port: port)
            }
            ble.onRssi = { prefix, rssi in updatePeerRssi(peerRef: prefix, rssiDbm: rssi) }
            ble.onPower = { [weak self] on in
                self?.bluetoothOn = on
                self?.refreshNetwork()
            }
            setLinkDelegate(delegate: ble.links)
            setRadioDelegate(delegate: lora)
            lora.start()
            advertised = nil
            battery = BatteryMonitor { pct, charging in setBatteryStatus(percent: pct, charging: charging) }
            battery?.start()
            sound = SoundMonitor { mode, volume in setSoundStatus(mode: mode, volumePercent: volume) }
            sound?.start()
            let monitor = NWPathMonitor()
            monitor.pathUpdateHandler = { [weak self] path in
                let expensive = path.isExpensive
                Task { @MainActor in self?.networkChanged(expensive: expensive) }
            }
            monitor.start(queue: DispatchQueue(label: "terralink.path"))
            pathMonitor = monitor
            refreshNetwork()
            // Changes arrive from the path monitor; this only catches what it misses (such as
            // Internet Sharing's bridge coming up).
            networkTimer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.refreshNetwork() }
            }
        } catch {
            lastError = "Could not start the radio node: \(describe(error))"
        }
    }

    /// Renames this device while the radio runs; peers pick up the new name within a beacon.
    @discardableResult
    func rename(_ newName: String) -> Bool {
        let name = String(newName.trimmingCharacters(in: .whitespacesAndNewlines).prefix(48))
        guard !name.isEmpty else { return false }
        if isRunning {
            do {
                try setDisplayName(name: name)
            } catch {
                lastError = "Could not rename: \(describe(error))"
                return false
            }
            identity = localIdentity()
        }
        displayName = name
        UserDefaults.standard.set(name, forKey: "displayName")
        return true
    }

    func shutdown() {
        guard isRunning else { return }
        statsTimer?.invalidate()
        networkTimer?.invalidate()
        pathMonitor?.cancel()
        pathMonitor = nil
        pendingRefresh?.cancel()
        pendingRefresh = nil
        battery?.stop()
        battery = nil
        sound?.stop()
        sound = nil
        audio.stop()
        player.stop()
        alerts.nodeStopped()
        ble.stop()
        lora.stop()
        stopNode()
        isRunning = false
    }

    /// The network path changed; interfaces settle over a moment, so refresh once they have.
    private func networkChanged(expensive: Bool) {
        onExpensivePath = expensive
        pendingRefresh?.cancel()
        pendingRefresh = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 500_000_000)
            guard !Task.isCancelled else { return }
            self?.refreshNetwork()
        }
    }

    private func refreshNetwork() {
        let c = Connectivity.current(bluetooth: bluetoothOn, expensive: onExpensivePath)
        if c != connectivity { connectivity = c }
        // Mode or address: either change makes the core beacon fast for a while.
        if isRunning, c != advertised {
            advertised = c
            setNetworkMode(mode: c.mode)
        }
        if let id = identity {
            ble.start(ip: c.address, port: id.listenPort, ownPeerId: id.peerId)
        }
    }

    // MARK: - Messaging

    private func selectionChanged() {
        guard isRunning, let sel = selection else { return }
        let list: [ChatMessage]
        switch sel {
        case .group(let id): list = getGroupHistory(groupId: id, limit: Self.page)
        default: list = getMessageHistory(peerId: peerId(of: sel), limit: Self.page)
        }
        messages[sel.key] = list
        hasEarlier[sel.key] = list.count == Int(Self.page)
        if windowOnScreen() { markSeen(sel) }
    }

    /// Inline reply from a notification banner.
    func reply(to channelKey: String, text: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let channel = Channel(key: channelKey)
        guard !t.isEmpty else { return }
        do {
            switch channel {
            case .emergency: return
            case .peer(let id): _ = try sendDirectMessage(peerId: id, text: t)
            case .group(let id): _ = try sendGroupMessage(groupId: id, text: t)
            }
            markSeen(channel)
        } catch {
            lastError = "Reply not sent: \(describe(error))"
        }
    }

    /// Puts a failed direct message back in the queue with a fresh set of attempts.
    func retry(_ messageId: String) {
        do {
            try retryMessage(messageId: messageId)
        } catch {
            lastError = "Couldn't retry: \(describe(error))"
        }
    }

    /// Sends a message; a `location` is added as the text's last line (see `with_location` in the core).
    func send(_ text: String, location: CLLocation? = nil) {
        var t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty || location != nil, let sel = selection else { return }
        do {
            if let l = location {
                t = try withLocation(text: t, latitude: l.coordinate.latitude, longitude: l.coordinate.longitude,
                                     accuracyM: l.horizontalAccuracy >= 0 ? l.horizontalAccuracy : nil)
            }
            switch sel {
            case .emergency: _ = try sendBroadcastMessage(text: t)
            case .peer(let id): _ = try sendDirectMessage(peerId: id, text: t)
            case .group(let id): _ = try sendGroupMessage(groupId: id, text: t)
            }
        } catch {
            lastError = "Message not sent: \(describe(error))"
        }
    }

    // MARK: - Voice messages

    /// Sends a recorded clip (16 kHz mono) to a direct or group chat. The core encodes it, so this
    /// runs off the main thread; the message shows up through `messageReceived`.
    func sendVoice(_ pcm: [Int16], to channel: Channel) {
        let name: String
        switch channel {
        case .emergency: return
        case .peer(let id): name = peerName(id)
        case .group(let id): name = groupName(id)
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { () throws -> ChatMessage in
                if case .group(let id) = channel { return try sendGroupVoiceMessage(groupId: id, pcm: pcm) }
                return try sendVoiceMessage(peerId: channel.key, pcm: pcm)
            }
            DispatchQueue.main.async { self.voiceSent(result, channel: channel, name: name) }
        }
    }

    private func voiceSent(_ result: Result<ChatMessage, Error>, channel: Channel, name: String) {
        switch result {
        case .success(let m):
            messageReceived(m)
        case .failure(let error):
            let group: Bool
            if case .group = channel { group = true } else { group = false }
            switch error as? TerraLinkError {
            case .VoiceNeedsWifi:
                lastError = "Voice messages need a Wi-Fi or Bluetooth route."
            case .PeerNeedsUpdate:
                lastError = group ? "Everyone in \(name) needs TerraLink 0.8.0 or later for voice messages."
                    : "\(name) needs TerraLink 0.8.0 or later for voice messages."
            case .InvalidInput:
                lastError = "Voice messages can be 0.5 to 60 seconds long."
            default:
                lastError = "Voice message not sent: \(describe(error))"
            }
        }
    }

    // MARK: - Deleting

    /// Deletes a message from this device; one still waiting to go out is cancelled too.
    func delete(_ m: ChatMessage) {
        if player.current == m.messageId || player.loading == m.messageId { player.stop() }
        _ = deleteMessage(messageId: m.messageId)
        for (key, list) in messages where list.contains(where: { $0.messageId == m.messageId }) {
            messages[key] = list.filter { $0.messageId != m.messageId }
        }
        if let gid = m.groupId, groupLast[gid]?.messageId == m.messageId {
            groupLast[gid] = getGroupHistory(groupId: gid, limit: 1).last
        }
        refreshUnread()
    }

    /// Deletes a whole conversation's history from this device.
    func deleteChat(_ channel: Channel) {
        player.stop()
        switch channel {
        case .emergency: deleteEmergencyHistory()
        case .peer(let id): deleteConversation(peerId: id)
        case .group(let id):
            deleteGroupHistory(groupId: id)
            groupLast[id] = nil
        }
        messages[channel.key] = []
        hasEarlier[channel.key] = false
        refreshUnread()
        notifier.clear(channelKey: channel.key)
    }

    // MARK: - Message info, ping, mailbox and profile icon

    func messageInfo(_ messageId: String) -> MessageInfo? {
        isRunning ? getMessageInfo(messageId: messageId) : nil
    }

    /// Pings a peer (blocks up to ~10 s in the core, so off the main thread) and describes the
    /// answer: "42 ms · 2 hops there, 2 back · Wi-Fi via X · −62 dBm".
    func ping(_ peerId: String, done: @escaping ([(String, String)]) -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try pingPeer(peerId: peerId) }
            DispatchQueue.main.async { done(Self.pingRows(result)) }
        }
    }

    /// A ping's outcome as label/value rows for peer info.
    nonisolated static func pingRows(_ result: Result<PingResult, Error>) -> [(String, String)] {
        switch result {
        case .success(let r):
            guard let rtt = r.rttMs else { return [("Result", "No reply")] }
            var rows = [("Round trip", "\(Int(rtt.rounded())) ms")]
            if r.hopsThere > 0 || r.hopsBack > 0 {
                rows.append(("Hops", "\(r.hopsThere) there · \(r.hopsBack) back"))
            }
            if !r.route.isEmpty { rows.append(("Route", r.route)) }
            if let s = r.signal, !s.isEmpty { rows.append(("Signal", s)) }
            return rows
        case .failure(let error):
            switch error as? TerraLinkError {
            case .PeerNeedsUpdate: return [("Result", "Needs TerraLink 0.8.0 or later")]
            case .PeerNotFound: return [("Result", "Not reachable")]
            default: return [("Result", "Failed: \(describe(error))")]
            }
        }
    }

    func refreshMailbox() {
        let m = isRunning ? getMailboxUsage() : nil
        if m != mailbox { mailbox = m }
    }

    func setMailbox(_ enabled: Bool) {
        guard isRunning else { return }
        setMailboxEnabled(enabled: enabled)
        refreshMailbox()
    }

    func setProfileAvatar(_ value: UInt16) {
        guard isRunning else { return }
        setAvatar(avatar: value)
        avatar = getAvatar()
    }

    /// A peer's profile icon, live or last known (0 = none).
    func avatar(of peerId: String) -> UInt16 {
        if let p = peers[peerId], p.avatar != 0 { return p.avatar }
        return knownPeer(peerId)?.avatar ?? 0
    }

    // MARK: - Peer telemetry

    func peerDetails(_ peerId: String) -> PeerDetails? {
        isRunning ? getPeerDetails(peerId: peerId) : nil
    }

    @discardableResult
    func setPeerVerified(_ peerId: String, _ verified: Bool) -> Bool {
        do {
            try TerraLink.setPeerVerified(peerId: peerId, verified: verified)
            return true
        } catch {
            lastError = "Could not update verification: \(describe(error))"
            return false
        }
    }

    func addPeer(ip: String, port: UInt16) {
        do {
            try registerExternalPeer(ipAddress: ip, port: port)
        } catch {
            lastError = "Invalid address: \(describe(error))"
        }
    }

    /// Keeps `ip:port` connected (a device across a routed long-range Wi-Fi link).
    @discardableResult
    func pinSite(ip: String, port: UInt16, label: String) -> Bool {
        do {
            try addPinnedSite(address: ip, port: port, label: label)
            refreshLongRange()
            return true
        } catch {
            lastError = "Could not pin \(ip): \(describe(error))"
            return false
        }
    }

    func unpinSite(_ site: PinnedSite) {
        removePinnedSite(address: site.address, port: site.port)
        refreshLongRange()
    }

    func refreshLongRange() {
        guard isRunning else {
            radios = []
            pinned = []
            return
        }
        let r = radioStatus()
        if r != radios { radios = r }
        let p = pinnedSites()
        if p != pinned { pinned = p }
    }

    /// The conversation a message belongs to. Group messages also have no recipient, so the
    /// group is checked before the Emergency Channel.
    private func channel(of m: ChatMessage) -> Channel {
        if let gid = m.groupId { return .group(gid) }
        guard let recipient = m.recipientId else { return .emergency }
        return .peer(m.isOutgoing ? recipient : m.senderId)
    }

    fileprivate func peerUpserted(_ p: PeerInfo) {
        let isNew = peers[p.peerId] == nil
        peers[p.peerId] = p
        if isNew { refreshKnown() }
    }

    fileprivate func peerLost(_ id: String) {
        peers.removeValue(forKey: id)
        refreshKnown()
    }

    fileprivate func messageReceived(_ m: ChatMessage) {
        let channel = channel(of: m)
        let key = channel.key
        if let gid = m.groupId {
            // Normally announced by `onGroupUpdated` first; fetch it if this message came sooner.
            if groups[gid] == nil, let g = getGroup(groupId: gid) { groups[gid] = g }
            if m.isOutgoing || m.timestampEpoch + 120 >= (groupLast[gid]?.timestampEpoch ?? 0) { groupLast[gid] = m }
        }
        if var list = messages[key] {
            if !list.contains(where: { $0.messageId == m.messageId }) {
                // One brought late goes where it belongs by time; from before the first shown, it
                // comes with its page.
                let late = !m.isOutgoing && m.timestampEpoch + 120 < (list.last?.timestampEpoch ?? 0)
                let at = late ? (list.lastIndex { $0.timestampEpoch <= m.timestampEpoch } ?? -1) + 1 : list.count
                if !late || at > 0 || hasEarlier[key] != true {
                    list.insert(m, at: at)
                    messages[key] = list
                }
            }
        }
        // Message requests (strangers in Trusted Peers Only mode) arrive silently.
        if m.isRequest { refreshKnown() }
        // Call-history entries only alert for calls the user missed.
        let alerts = !m.isOutgoing && !m.isRequest && (m.call == nil || m.call?.outcome == .missed)
        guard alerts else { return }
        if isOnScreen(key) {
            markSeen(channel)
            return
        }
        refreshUnread()
        let groupName = m.groupId.map { groups[$0]?.name ?? "Group" }
        notifier.showMessage(m, channelKey: key, groupName: groupName)
        if !NSApp.isActive {
            NSApp.requestUserAttention(channel == .emergency ? .criticalRequest : .informationalRequest)
        }
    }

    /// True when the user is looking at this conversation right now (app frontmost, window up, channel open).
    private func isOnScreen(_ key: String) -> Bool {
        selection?.key == key && windowOnScreen()
    }

    /// True when TerraLink is frontmost with its main window showing (so in-app UI is enough).
    private func windowOnScreen() -> Bool {
        NSApp.isActive && NSApp.windows.contains { !($0 is NSPanel) && $0.isVisible && !$0.isMiniaturized }
    }

    /// With loud alerts off here, a Ring or an SOS is an ordinary notification.
    func notifyAlert(_ a: LoudAlert) { notifier.showAlert(a) }
    func clearAlertNotification(_ a: LoudAlert) { notifier.clearAlert(a) }

    /// Called when the user switches away: keep an unanswered call reachable via the floating panel.
    func appResignedActive() {
        if let c = call, c.state == .ringingIncoming {
            notifier.showIncomingCall(from: callerTitle(c), mode: c.mode, group: c.groupId != nil)
        }
    }

    /// Called when the app comes to the front: the open conversation is now read.
    func appBecameActive() {
        alerts.refreshPanel()
        // The in-app call sheet takes over from the floating panel once the window is up.
        if call?.state == .ringingIncoming && windowOnScreen() {
            notifier.cancelIncomingCall()
        }
        guard let sel = selection else { return }
        markSeen(sel)
    }

    fileprivate func changeMessage(_ id: String, _ change: (inout ChatMessage) -> Void) {
        for (key, var list) in messages {
            if let i = list.firstIndex(where: { $0.messageId == id }) {
                change(&list[i])
                messages[key] = list
                return
            }
        }
    }

    // MARK: - Calls

    func placeCall(to peerId: String, mode: CallMode) {
        withMicrophone { [weak self] in
            do {
                try startCall(peerId: peerId, mode: mode)
            } catch {
                self?.lastError = "Call failed: \(describe(error))"
            }
        }
    }

    /// Calls the group's reachable members (up to 5); this device hosts and mixes the call.
    func placeGroupCall(_ groupId: String, mode: CallMode) {
        withMicrophone { [weak self] in
            do {
                try startGroupCall(groupId: groupId, mode: mode)
            } catch {
                self?.lastError = "Group call failed: \(describe(error))"
            }
        }
    }

    /// The group's name, for a group call.
    func groupName(_ groupId: String) -> String {
        groups[groupId]?.name ?? "Group"
    }

    /// Who is calling: "<group> · <host>" for a group call, otherwise the peer's name.
    func callerTitle(_ c: ActiveCall) -> String {
        if let gid = c.groupId { return "\(groupName(gid)) · \(peerName(c.peerId))" }
        return peerName(c.peerId)
    }

    func acceptIncoming() {
        withMicrophone { [weak self] in
            do {
                try acceptCall()
            } catch {
                self?.lastError = "Could not answer: \(describe(error))"
            }
        }
    }

    func declineIncoming() { rejectCall() }
    func hangUp() { endCall() }

    func setPtt(_ active: Bool) {
        guard call?.mode == .pushToTalk, call?.state == .connected, pttActive != active else { return }
        pttActive = active
        setPttTransmitting(active: active)
    }

    fileprivate func remotePtt(_ peerId: String, _ talking: Bool) {
        if talking { self.talking.insert(peerId) } else { self.talking.remove(peerId) }
    }

    fileprivate func callStateChanged(_ peerId: String, _ state: CallState, _ mode: CallMode, _ groupId: String?) {
        // A group call from a group this device hasn't heard of yet: fetch it for its name.
        if let gid = groupId, groups[gid] == nil, let g = getGroup(groupId: gid) { groups[gid] = g }
        let active = ActiveCall(peerId: peerId, state: state, mode: mode, groupId: groupId)
        switch state {
        case .ringingIncoming, .ringingOutgoing, .ringingRemote:
            call = active
            // The caller hears the other device ringing.
            if state == .ringingRemote { ringback.start() }
            if state == .ringingIncoming {
                notifier.startRinging()
                if !windowOnScreen() {
                    notifier.showIncomingCall(from: callerTitle(active), mode: mode, group: groupId != nil)
                }
                NSApp.requestUserAttention(.criticalRequest)
            }
        case .connected:
            alerts.callConnected()
            notifier.stopRinging()
            ringback.stop()
            notifier.cancelIncomingCall()
            call = active
            muted = false
            pttActive = false
            do {
                try audio.start()
            } catch {
                lastError = "Audio unavailable: \(error.localizedDescription)"
            }
            statsTimer?.invalidate()
            statsTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.stats = getCallStats() }
            }
        case .ended, .rejected:
            notifier.stopRinging()
            ringback.stop()
            notifier.cancelIncomingCall()
            statsTimer?.invalidate()
            statsTimer = nil
            audio.stop()
            call = nil
            stats = nil
            talking = []
            callParticipants = []
            pttActive = false
            alerts.refreshPanel()
        }
    }

    /// Runs `action` once the microphone may be used, asking the first time.
    func withMicrophone(purpose: String = "calls", _ action: @escaping () -> Void) {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            action()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .audio) { granted in
                DispatchQueue.main.async {
                    if granted { action() } else { self.lastError = "Microphone access is required for \(purpose)." }
                }
            }
        default:
            lastError = "Microphone access is denied. Enable it in System Settings › Privacy & Security › Microphone."
        }
    }
}

func describe(_ error: Error) -> String {
    if let e = error as? TerraLinkError {
        switch e {
        case .AlreadyRunning: return "the node is already running"
        case .NotRunning: return "the node is not running"
        case .NetworkFailure: return "network unavailable (is port \(AppModel.listenPort) busy?)"
        case .CryptoFailure: return "secure session could not be established"
        case .AudioCodecFailure: return "audio codec failure"
        case .StorageFailure: return "storage failure"
        case .PeerNotFound: return "peer not reachable"
        case .PeerNotDirect: return "calls reach up to 3 hops, and every device on the way needs TerraLink 0.7.0 or later"
        case .VoiceNeedsWifi: return "voice calls need Wi-Fi or Bluetooth (TerraLink 0.6.0 or later on both devices)"
        case .TooLongForLora: return "messages over LoRa must be 1,000 characters or shorter"
        case .CallInProgress: return "another call is in progress"
        case .NoActiveCall: return "no active call"
        case .InvalidInput: return "invalid input"
        case .NotGroupAdmin: return "Only the group's creator can do that"
        case .GroupNotFound: return "This group no longer exists here"
        case .GroupFull: return "Groups hold up to 32 people"
        case .PeerNeedsUpdate: return "the other device needs TerraLink 0.8.0 or later"
        case .PeerNeedsAlerts: return "the other device needs TerraLink 1.1.0 or later"
        case .NoTrustedPeers: return "trust someone first"
        }
    }
    return error.localizedDescription
}

/// Connectivity mode shown on the Radar screen, inferred from local interfaces.
struct Connectivity: Equatable {
    var mode: String
    var address: String?

    /// Shown when no IP network is up but Bluetooth links can still carry messages.
    static let bluetoothOnly = "Bluetooth only"

    /// Shown while this Mac shares its connection over Wi-Fi (Internet Sharing).
    static let internetSharing = "Internet Sharing · host"

    /// `expensive`: the network path is expensive, which macOS reports on a phone's hotspot.
    static func current(bluetooth: Bool, expensive: Bool) -> Connectivity {
        let all = networkInterfaces().filter { !$0.name.hasPrefix("utun") }
        // Internet Sharing's network sits on a bridge, on 192.168.2.0/24 by default. Other bridges
        // belong to virtual machines (192.168.64.x, 10.211.55.x …) and are skipped.
        let sharing = all.first { $0.name.hasPrefix("bridge") && $0.ipAddress.hasPrefix("192.168.2.") }
        let ifs = all.filter { !$0.name.hasPrefix("bridge") }
        func prefixed(_ p: String) -> NetInterface? { ifs.first { $0.ipAddress.hasPrefix(p) } }
        if let i = prefixed("192.168.49.") { return Connectivity(mode: "Wi-Fi Direct", address: i.ipAddress) }
        // Phones joined to this Mac's shared Wi-Fi find it at this address, so advertise it first.
        if let i = sharing { return Connectivity(mode: internetSharing, address: i.ipAddress) }
        if let i = prefixed("172.20.10.") ?? prefixed("192.168.43.") ?? prefixed("10.42.0.") {
            return Connectivity(mode: "Hotspot", address: i.ipAddress)
        }
        if let i = ifs.first(where: { $0.name.hasPrefix("en") }) ?? ifs.first {
            // Android 11+ hotspots use random subnets; macOS marks them (and iPhone hotspots)
            // as expensive when it can tell.
            return Connectivity(mode: expensive ? "Hotspot" : "Local LAN", address: i.ipAddress)
        }
        return Connectivity(mode: bluetooth ? bluetoothOnly : "Offline", address: nil)
    }
}
