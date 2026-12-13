import AppKit
import AVFoundation
import CoreLocation
import Foundation
import Network
import SwiftUI

enum Channel: Hashable {
    case emergency
    case peer(String)

    var key: String {
        switch self {
        case .emergency: return "#emergency"
        case .peer(let id): return id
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
    var peerId: String
    var state: CallState
    var mode: CallMode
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
        DispatchQueue.main.async { self.model?.messageStatus(messageId, status) }
    }
    func onCallStateChanged(peerId: String, state: CallState, mode: CallMode) {
        DispatchQueue.main.async { self.model?.callStateChanged(peerId, state, mode) }
    }
    func onRemotePtt(peerId: String, talking: Bool) {
        DispatchQueue.main.async { self.model?.remoteTalking = talking }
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
    @Published fileprivate(set) var remoteTalking = false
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
    /// The Meshtastic LoRa radio driver.
    let lora = LoraRadio()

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
        return "Peer \(id.prefix(6))"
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
            let key = u.peerId ?? Channel.emergency.key
            if let id = u.peerId, knownPeer(id)?.isBlocked == true { continue }
            counts[key] = Int(u.count)
        }
        if counts != unread { unread = counts }
    }

    /// The user is looking at `channel`: its messages are read (and read receipts go out).
    private func markSeen(_ channel: Channel) {
        markRead(peerId: peerId(of: channel))
        refreshUnread()
        notifier.clear(channelKey: channel.key)
    }

    /// Loads the page of messages before the oldest one shown. Returns the id that was oldest,
    /// to keep it in view.
    @discardableResult
    func loadEarlier(_ channel: Channel) -> String? {
        guard let first = messages[channel.key]?.first?.messageId else { return nil }
        let older = getMessageHistoryBefore(peerId: peerId(of: channel), beforeMessageId: first, limit: Self.page)
        hasEarlier[channel.key] = older.count == Int(Self.page)
        if !older.isEmpty { messages[channel.key] = older + (messages[channel.key] ?? []) }
        return first
    }

    func search(_ channel: Channel, _ query: String) -> [ChatMessage] {
        searchMessages(peerId: peerId(of: channel), query: query, limit: 200)
    }

    /// Shows a conversation from `messageId` on (a search result), with earlier pages on request.
    func jump(_ channel: Channel, to messageId: String) {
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
            // The first time the radio starts, show what is ready and what still needs a hand.
            if !UserDefaults.standard.bool(forKey: "setupCheckShown") {
                UserDefaults.standard.set(true, forKey: "setupCheckShown")
                showSetupCheck = true
            }
            refreshKnown()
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
        let peerId: String? = {
            if case .peer(let id) = sel { return id }
            return nil
        }()
        let list = getMessageHistory(peerId: peerId, limit: Self.page)
        messages[sel.key] = list
        hasEarlier[sel.key] = list.count == Int(Self.page)
        if windowOnScreen() { markSeen(sel) }
    }

    /// Inline reply from a notification banner.
    func reply(to channelKey: String, text: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty, channelKey != Channel.emergency.key else { return }
        do {
            _ = try sendDirectMessage(peerId: channelKey, text: t)
            markSeen(.peer(channelKey))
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
            }
        } catch {
            lastError = "Message not sent: \(describe(error))"
        }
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

    private func channelKey(_ m: ChatMessage) -> String {
        guard let recipient = m.recipientId else { return Channel.emergency.key }
        return m.isOutgoing ? recipient : m.senderId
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
        let key = channelKey(m)
        if var list = messages[key] {
            if !list.contains(where: { $0.messageId == m.messageId }) {
                list.append(m)
                messages[key] = list
            }
        }
        // Message requests (strangers in Trusted Peers Only mode) arrive silently.
        if m.isRequest { refreshKnown() }
        // Call-history entries only alert for calls the user missed.
        let alerts = !m.isOutgoing && !m.isRequest && (m.call == nil || m.call?.outcome == .missed)
        guard alerts else { return }
        let channel: Channel = m.recipientId == nil ? .emergency : .peer(m.senderId)
        if isOnScreen(key) {
            markSeen(channel)
            return
        }
        refreshUnread()
        notifier.showMessage(m, channelKey: key)
        if !NSApp.isActive {
            NSApp.requestUserAttention(m.recipientId == nil ? .criticalRequest : .informationalRequest)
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

    /// Called when the user switches away: keep an unanswered call reachable via the floating panel.
    func appResignedActive() {
        if let c = call, c.state == .ringingIncoming {
            notifier.showIncomingCall(from: peerName(c.peerId), mode: c.mode)
        }
    }

    /// Called when the app comes to the front: the open conversation is now read.
    func appBecameActive() {
        // The in-app call sheet takes over from the floating panel once the window is up.
        if call?.state == .ringingIncoming && windowOnScreen() {
            notifier.cancelIncomingCall()
        }
        guard let sel = selection else { return }
        markSeen(sel)
    }

    fileprivate func messageStatus(_ id: String, _ status: DeliveryStatus) {
        for (key, var list) in messages {
            if let i = list.firstIndex(where: { $0.messageId == id }) {
                list[i].status = status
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

    fileprivate func callStateChanged(_ peerId: String, _ state: CallState, _ mode: CallMode) {
        switch state {
        case .ringingIncoming, .ringingOutgoing, .ringingRemote:
            call = ActiveCall(peerId: peerId, state: state, mode: mode)
            // The caller hears the other device ringing.
            if state == .ringingRemote { ringback.start() }
            if state == .ringingIncoming {
                notifier.startRinging()
                if !windowOnScreen() {
                    notifier.showIncomingCall(from: peerName(peerId), mode: mode)
                }
                NSApp.requestUserAttention(.criticalRequest)
            }
        case .connected:
            notifier.stopRinging()
            ringback.stop()
            notifier.cancelIncomingCall()
            call = ActiveCall(peerId: peerId, state: state, mode: mode)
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
            remoteTalking = false
            pttActive = false
        }
    }

    private func withMicrophone(_ action: @escaping () -> Void) {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            action()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .audio) { granted in
                DispatchQueue.main.async {
                    if granted { action() } else { self.lastError = "Microphone access is required for calls." }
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
        case .PeerNotDirect: return "voice calls need a direct (1-hop) link"
        case .VoiceNeedsWifi: return "voice calls need Wi-Fi or Bluetooth (TerraLink 0.6.0 or later on both devices)"
        case .TooLongForLora: return "messages over LoRa must be 1,000 characters or shorter"
        case .CallInProgress: return "another call is in progress"
        case .NoActiveCall: return "no active call"
        case .InvalidInput: return "invalid input"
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
