import AppKit
import CoreWLAN
import Foundation
import SystemConfiguration
import UserNotifications

/// The Quick Share screen: files to and from any nearby device that has it. Separate from
/// `AppModel` on purpose: it knows no peers, contacts or chats, and works with the radio stopped.
@MainActor
final class QuickShareModel: NSObject, ObservableObject {
    enum Step: Equatable {
        /// Sending: looking for the way to the other device.
        case connecting
        /// The person at the receiving device is being asked.
        case asking
        case moving
        case done
        /// `network`: better Wi-Fi may help.
        case failed(String, network: Bool)
    }

    struct Transfer {
        let id: UInt64
        let sending: Bool
        let device: String
        /// Sending: to find it again for another try.
        var deviceId = ""
        /// Sending: what was picked.
        var sources: [PickedFile] = []
        let kind: QuickShareKind
        let files: [QuickShareFile]
        let total: UInt64
        var code: String?
        var step: Step
        var doneBytes: UInt64 = 0
        var bytesPerSec: UInt64 = 0
        var saved: [SavedFile] = []
        /// This Mac is on 2.4 GHz Wi-Fi.
        var slowWifi = false

        var active: Bool {
            switch step {
            case .connecting, .asking, .moving: return true
            case .done, .failed: return false
            }
        }

        /// 0 to 1.
        var part: Double { min(1, Double(doneBytes) / Double(max(total, 1))) }

        /// How many of the files are complete: they come one after another.
        var filesDone: Int {
            if !sending { return saved.count }
            var end: UInt64 = 0
            return files.filter { f in
                end += f.size
                return doneBytes > 0 && doneBytes >= end
            }.count
        }

        /// nil while the speed isn't known yet. The same words in every app.
        var timeLeft: String? {
            guard bytesPerSec > 0 else { return nil }
            let seconds = (total - min(doneBytes, total)) / bytesPerSec
            switch seconds {
            case ..<5: return "A few seconds left"
            case ..<55: return "About \((seconds + 4) / 5 * 5) seconds left"
            case ..<90: return "About a minute left"
            case ..<3600: return "About \((seconds + 30) / 60) minutes left"
            default: return "More than an hour left"
            }
        }
    }

    /// A received file and where it was saved.
    struct SavedFile {
        let name: String
        let place: String
    }

    struct PickedFile: Identifiable, Equatable {
        let url: URL
        let size: UInt64
        var id: URL { url }
    }

    /// Kept apart from chats, on this Mac only.
    struct Record: Codable, Identifiable {
        var id = UUID()
        let date: Date
        let sent: Bool
        let device: String
        let files: [String]
        let bytes: UInt64
        /// nil when it went well.
        let problem: String?
        let saved: [String]
        /// Sent files, as bookmarks: the way to read them again after the app was closed.
        var sources: [Data]?
    }

    /// The Quick Share screen is showing.
    @Published var open = false {
        didSet {
            if open { center.removeDeliveredNotifications(withIdentifiers: [Self.notificationId]) }
        }
    }
    @Published private(set) var name: String
    @Published private(set) var receivingUntil: Date?
    @Published private(set) var picked: [PickedFile] = []
    @Published private(set) var devices: [QuickShareDevice] = []
    @Published private(set) var code: [[Bool]]?
    @Published private(set) var transfer: Transfer?
    @Published private(set) var history: [Record]
    @Published var problem: String?

    static let visibleFor: TimeInterval = 10 * 60
    private static let longestVisible: TimeInterval = 60 * 60
    /// More would make the settings file large.
    private static let mostRemembered = 100
    static let notificationCategory = "quick-share"
    static let acceptAction = "quick-share-accept"
    static let declineAction = "quick-share-decline"
    private static let requestKey = "request"
    private static let maxBytes: UInt64 = 4 << 30
    private static let notificationId = "quick-share"
    private static let nameKey = "quickShareName"
    private static let historyKey = "quickShareHistory"

    private let defaults = UserDefaults.standard
    private let center = UNUserNotificationCenter.current()
    private let bonjour = QuickShareBonjour()
    private var announced: [QuickShareBonjour.Service] = []
    private var services: [String: QuickShareBonjour.Service] = [:]
    private var offTimer: Timer?
    /// Time is up, but files are still arriving.
    private var stopAfterTransfer = false
    /// Cancelled or declined here: nothing to tell the person who did it.
    private var endedHere = false
    private var activity: NSObjectProtocol?
    private lazy var share = QuickShare(events: Events(self))

    /// Hands events from Quick Share's threads to the main thread, in order.
    private final class Events: QuickShareEvents {
        private weak var model: QuickShareModel?

        init(_ model: QuickShareModel) { self.model = model }

        func onEvent(id: UInt64, event: QuickShareEvent) {
            DispatchQueue.main.async { self.model?.handle(id, event) }
        }
    }

    override init() {
        name = defaults.string(forKey: Self.nameKey) ?? Self.defaultName
        history = defaults.data(forKey: Self.historyKey)
            .flatMap { try? JSONDecoder().decode([Record].self, from: $0) } ?? []
        super.init()
        bonjour.onChange = { [weak self] in self?.servicesChanged($0) }
    }

    /// Once the app runs: files from Finder's Services menu, and answers from notifications.
    func setUp() {
        NSApp.servicesProvider = self
        Notifier.onQuickShare = { [weak self] action, info in
            guard let self else { return }
            let id = (info[Self.requestKey] as? NSNumber)?.uint64Value
            switch action {
            case Self.acceptAction: self.answer(true, id: id)
            case Self.declineAction: self.answer(false, id: id)
            default:
                NSApp.activate(ignoringOtherApps: true)
                self.open = true
            }
        }
    }

    /// "Send with TerraLink Quick Share" in Finder. The name is in Info.plist.
    @objc func shareFiles(_ pasteboard: NSPasteboard, userData: String, error: AutoreleasingUnsafeMutablePointer<NSString>) {
        let urls = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        NSApp.activate(ignoringOtherApps: true)
        open = true
        add(urls, replace: true)
    }

    private static var defaultName: String { Host.current().localizedName ?? DeviceInfo.model }

    var busy: Bool { transfer?.active == true }

    /// Someone is waiting for Accept or Decline.
    var request: Transfer? { transfer.flatMap { !$0.sending && $0.step == .asking ? $0 : nil } }

    func rename(_ new: String) {
        let clean = String(new.trimmingCharacters(in: .whitespacesAndNewlines).prefix(60))
        name = clean.isEmpty ? Self.defaultName : clean
        defaults.set(clean.isEmpty ? nil : clean, forKey: Self.nameKey)
        if receivingUntil != nil && !busy { startReceiving() }
    }

    // MARK: - Receiving

    func setReceiving(_ on: Bool) {
        if on { startReceiving() } else { stopReceiving() }
    }

    private func startReceiving() {
        guard let folder = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first else { return }
        do {
            bonjour.announce(try share.startReceiving(name: name, folder: folder.path))
        } catch {
            problem = words(error)
            return
        }
        stopAfterTransfer = false
        // Under a new name, the time goes on.
        if receivingUntil == nil { beVisible(for: Self.visibleFor) }
        stayAwake()
    }

    private func beVisible(for seconds: TimeInterval) {
        receivingUntil = Date().addingTimeInterval(seconds)
        offTimer?.invalidate()
        offTimer = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            Task { @MainActor in self?.timeIsUp() }
        }
    }

    /// "Add 10 minutes", up to an hour in all.
    func addTime() {
        guard let until = receivingUntil else { return }
        beVisible(for: min(Self.longestVisible, max(0, until.timeIntervalSinceNow) + Self.visibleFor))
    }

    private func timeIsUp() {
        guard let t = transfer, t.active, !t.sending else { return stopReceiving() }
        // Nobody new can find this Mac, but the files on their way still arrive.
        bonjour.withdraw()
        receivingUntil = nil
        stopAfterTransfer = true
    }

    private func stopReceiving() {
        offTimer?.invalidate()
        offTimer = nil
        stopAfterTransfer = false
        receivingUntil = nil
        bonjour.withdraw()
        share.stopReceiving()
        stayAwake()
    }

    /// `id` comes from a notification, which may be about an earlier request.
    func answer(_ accept: Bool, id: UInt64? = nil) {
        center.removeDeliveredNotifications(withIdentifiers: [Self.notificationId])
        guard let t = request, id == nil || id == t.id else { return }
        if !accept { endedHere = true }
        share.answer(id: t.id, accept: accept)
    }

    // MARK: - Sending

    func chooseFiles() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.prompt = "Choose"
        guard panel.runModal() == .OK else { return }
        add(panel.urls)
    }

    /// Chosen, dropped, or from Finder's Services menu.
    func add(_ urls: [URL], replace: Bool = false) {
        guard !busy else {
            problem = "Another transfer is running."
            return
        }
        guard !urls.isEmpty else { return }
        transfer = nil
        var files = replace ? [] : picked
        for url in urls where !files.contains(where: { $0.url == url }) {
            guard let v = try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey]), v.isRegularFile == true,
                  let size = v.fileSize else {
                problem = "Only files can be sent, not folders."
                continue
            }
            guard UInt64(size) <= Self.maxBytes else {
                problem = "\(url.lastPathComponent) is too large. Files can be up to 4 GB each."
                continue
            }
            files.append(PickedFile(url: url, size: UInt64(size)))
        }
        setPicked(files)
    }

    /// "Resend" or "Retry" in Recent: back to choosing a device, with the same files.
    func resend(_ r: Record) {
        let sources = r.sources ?? []
        let urls: [URL] = sources.compactMap {
            var stale = false
            guard let url = try? URL(resolvingBookmarkData: $0, options: .withSecurityScope, relativeTo: nil, bookmarkDataIsStale: &stale)
            else { return nil }
            // Not given back: they can be needed until the app quits, and they are few.
            _ = url.startAccessingSecurityScopedResource()
            return (try? url.checkResourceIsReachable()) == true ? url : nil
        }
        if urls.count < sources.count {
            problem = sources.count == 1 ? "The file isn't there any more." : "Some of the files aren't there any more."
        }
        add(urls, replace: true)
    }

    /// Back to the start, without the files.
    func clearPicked() {
        if !busy { setPicked([]) }
    }

    func unpick(_ file: PickedFile) {
        setPicked(picked.filter { $0 != file })
    }

    /// With files to send, this looks for devices and shows a code; without, it does neither.
    private func setPicked(_ files: [PickedFile]) {
        picked = files
        if files.isEmpty {
            bonjour.stopBrowsing()
            announced = []
            services = [:]
            devices = []
            code = nil
            share.forgetCode()
        } else if code == nil {
            renewCode()
            bonjour.browse()
        }
    }

    private func renewCode() {
        do { code = try share.newCode() } catch { problem = words(error) }
        // A device that scanned the last code hasn't scanned this one.
        listDevices()
    }

    private func servicesChanged(_ all: [QuickShareBonjour.Service]) {
        announced = all
        listDevices()
        // Scanning the code is the choice of device.
        if let d = devices.first(where: \.scanned), !busy { send(to: d) }
    }

    private func listDevices() {
        services = [:]
        var list: [QuickShareDevice] = []
        for s in announced {
            guard let d = share.nearby(serviceName: s.name, txt: s.txt) else { continue }
            services[d.id] = s
            list.append(d)
        }
        devices = list.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    func send(to device: QuickShareDevice) {
        guard let service = services[device.id], !picked.isEmpty, !busy else { return }
        do {
            let id = try share.sendPaths(
                name: name, to: [service.address], paths: picked.map(\.url.path), scanned: device.scanned
            )
            let files = picked.map { QuickShareFile(name: $0.url.lastPathComponent, size: $0.size) }
            transfer = Transfer(id: id, sending: true, device: device.name, deviceId: device.id, sources: picked, kind: device.kind,
                                files: files, total: files.reduce(0) { $0 + $1.size }, step: .connecting, slowWifi: Self.slowWifi())
            stayAwake()
        } catch {
            problem = words(error)
        }
        // A code is for one sending, also so that a failed one isn't tried again by itself.
        renewCode()
    }

    func cancel() {
        guard let t = transfer, t.active else { return }
        endedHere = true
        share.cancel(id: t.id)
    }

    /// After a failure: to the same device if it's still there, otherwise back to choosing one.
    func retry() {
        guard let t = transfer, t.sending, !busy else { return }
        transfer = nil
        if let d = devices.first(where: { $0.id == t.deviceId }) { send(to: d) }
    }

    /// After a success: the same files, for another device.
    func sendToAnother() {
        guard let t = transfer, t.sending, !busy else { return }
        transfer = nil
        setPicked(t.sources)
    }

    func dismissTransfer() {
        if !busy { transfer = nil }
    }

    // MARK: - Events

    private func handle(_ id: UInt64, _ event: QuickShareEvent) {
        if case .request(let device, let kind, let code, let files, let total) = event {
            transfer = Transfer(id: id, sending: false, device: device, kind: kind, files: files, total: total,
                                code: code, step: .asking, slowWifi: Self.slowWifi())
            endedHere = false
            notify("\(device) wants to send you \(fileCount(files.count))",
                   "Code \(code). Accept only if the other device shows the same code.", request: id)
            stayAwake()
            return
        }
        guard var t = transfer, t.id == id else { return }
        switch event {
        case .request: return
        case .code(let code):
            t.code = code
            t.step = .asking
        case .accepted:
            t.step = .moving
        case .progress(let done, _, let speed):
            (t.doneBytes, t.bytesPerSec) = (done, speed)
        case .fileSaved(let name, let place):
            t.saved.append(SavedFile(name: name, place: place))
        case .finished:
            t.step = .done
        case .failed(let why, let network):
            t.step = .failed(why, network: network)
        }
        transfer = t
        if !t.active { ended(t) }
    }

    private func ended(_ t: Transfer) {
        var problem: String?
        if case .failed(let why, _) = t.step { problem = why }
        let files = t.files.map(\.name)
        let sources = t.sources.count > Self.mostRemembered ? [] : t.sources.compactMap {
            try? $0.url.bookmarkData(options: [.withSecurityScope, .securityScopeAllowOnlyReadAccess])
        }
        history.insert(Record(date: Date(), sent: t.sending, device: t.device, files: files, bytes: t.total, problem: problem,
                              saved: t.saved.map(\.place), sources: sources), at: 0)
        history = Array(history.prefix(50))
        saveHistory()
        center.removeDeliveredNotifications(withIdentifiers: [Self.notificationId])
        if endedHere && problem != nil {
            transfer = nil
        } else if let problem {
            notify("Quick Share stopped", problem)
        } else {
            notify(t.sending ? "Sent to \(t.device)" : "Saved to Downloads", fileNames(files))
        }
        endedHere = false
        if t.sending && t.step == .done { setPicked([]) }
        if stopAfterTransfer { stopReceiving() }
        stayAwake()
    }

    func clearHistory() {
        history = []
        saveHistory()
    }

    private func saveHistory() {
        defaults.set(try? JSONEncoder().encode(history), forKey: Self.historyKey)
    }

    // MARK: - System

    /// While the app isn't in front. `request` adds Accept and Decline.
    private func notify(_ title: String, _ body: String, request: UInt64? = nil) {
        guard !NSApp.isActive else { return }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        content.userInfo = [Notifier.quickShareKey: true]
        if let request {
            content.userInfo[Self.requestKey] = NSNumber(value: request)
            content.categoryIdentifier = Self.notificationCategory
        }
        center.add(UNNotificationRequest(identifier: Self.notificationId, content: content, trigger: nil))
    }

    /// Keeps the Mac from sleeping, or slowing the app down, while it's visible or busy.
    private func stayAwake() {
        let needed = receivingUntil != nil || busy
        if needed, activity == nil {
            activity = ProcessInfo.processInfo.beginActivity(options: .userInitiated, reason: "Quick Share")
        } else if !needed, let a = activity {
            ProcessInfo.processInfo.endActivity(a)
            activity = nil
        }
    }

    /// On 2.4 GHz Wi-Fi, which makes big files slow. Not when a cable is used.
    private static func slowWifi() -> Bool {
        guard let wifi = CWWiFiClient.shared().interface(), let name = wifi.interfaceName,
              let store = SCDynamicStoreCreate(nil, "TerraLink" as CFString, nil, nil),
              let main = SCDynamicStoreCopyValue(store, "State:/Network/Global/IPv4" as CFString) as? [String: Any],
              main["PrimaryInterface"] as? String == name else { return false }
        return wifi.wlanChannel()?.channelBand == .band2GHz
    }

    func show(_ places: [String]) {
        let there = places.filter { FileManager.default.fileExists(atPath: $0) }
        if there.isEmpty {
            problem = "The files aren't in that folder any more."
        } else {
            NSWorkspace.shared.activateFileViewerSelecting(there.map { URL(fileURLWithPath: $0) })
        }
    }

    func openFile(_ place: String) {
        if !NSWorkspace.shared.open(URL(fileURLWithPath: place)) { show([place]) }
    }

    func shutdown() {
        setPicked([])
        stopReceiving()
        share.shutDown()
    }

    private func words(_ error: Error) -> String {
        if case QuickShareError.Failed(let message) = error { return message }
        return error.localizedDescription
    }
}

/// "a file" or "3 files".
func fileCount(_ n: Int) -> String { n == 1 ? "a file" : "\(n) files" }

/// "a.jpg" or "a.jpg and 2 more".
func fileNames(_ names: [String]) -> String {
    switch names.count {
    case 0: return "No files"
    case 1: return names[0]
    default: return "\(names[0]) and \(names.count - 1) more"
    }
}
