import AppKit
import Foundation
import UserNotifications

/// The Quick Share screen: files to and from any nearby device that has it. Separate from
/// `AppModel` on purpose: it knows no peers, contacts or chats, and works with the radio stopped.
@MainActor
final class QuickShareModel: ObservableObject {
    enum Step: Equatable {
        /// Sending: looking for the way to the other device.
        case connecting
        /// The person at the receiving device is being asked.
        case asking
        case moving
        case done
        case failed(String)
    }

    struct Transfer {
        let id: UInt64
        let sending: Bool
        let device: String
        let kind: QuickShareKind
        let files: [QuickShareFile]
        let total: UInt64
        var code: String?
        var step: Step
        var doneBytes: UInt64 = 0
        var bytesPerSec: UInt64 = 0
        /// Received files, where they were saved.
        var saved: [String] = []

        var active: Bool {
            switch step {
            case .connecting, .asking, .moving: return true
            case .done, .failed: return false
            }
        }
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
    private static let maxBytes: UInt64 = 4 << 30
    private static let notificationId = "quick-share"
    private static let nameKey = "quickShareName"
    private static let historyKey = "quickShareHistory"

    private let defaults = UserDefaults.standard
    private let center = UNUserNotificationCenter.current()
    private let bonjour = QuickShareBonjour()
    private var services: [String: QuickShareBonjour.Service] = [:]
    private var offTimer: Timer?
    /// Time is up, but files are still arriving.
    private var stopAfterTransfer = false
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

    init() {
        name = defaults.string(forKey: Self.nameKey) ?? Self.defaultName
        history = defaults.data(forKey: Self.historyKey)
            .flatMap { try? JSONDecoder().decode([Record].self, from: $0) } ?? []
        bonjour.onChange = { [weak self] in self?.servicesChanged($0) }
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
        let until = Date().addingTimeInterval(Self.visibleFor)
        receivingUntil = until
        offTimer?.invalidate()
        offTimer = Timer.scheduledTimer(withTimeInterval: Self.visibleFor, repeats: false) { [weak self] _ in
            Task { @MainActor in self?.timeIsUp() }
        }
        stayAwake()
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

    func answer(_ accept: Bool) {
        guard let t = request else { return }
        share.answer(id: t.id, accept: accept)
        center.removeDeliveredNotifications(withIdentifiers: [Self.notificationId])
    }

    // MARK: - Sending

    func chooseFiles() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.prompt = "Choose"
        guard panel.runModal() == .OK else { return }
        pick(panel.urls)
    }

    private func pick(_ urls: [URL]) {
        var files = picked
        for url in urls where !files.contains(where: { $0.url == url }) {
            guard let v = try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey]), v.isRegularFile == true,
                  let size = v.fileSize else { continue }
            guard UInt64(size) <= Self.maxBytes else {
                problem = "\(url.lastPathComponent) is too large. Files can be up to 4 GB each."
                continue
            }
            files.append(PickedFile(url: url, size: UInt64(size)))
        }
        setPicked(files)
    }

    func unpick(_ file: PickedFile) {
        setPicked(picked.filter { $0 != file })
    }

    /// With files to send, this looks for devices and shows a code; without, it does neither.
    private func setPicked(_ files: [PickedFile]) {
        picked = files
        if files.isEmpty {
            bonjour.stopBrowsing()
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
    }

    private func servicesChanged(_ all: [QuickShareBonjour.Service]) {
        services = [:]
        var list: [QuickShareDevice] = []
        for s in all {
            guard let d = share.nearby(serviceName: s.name, txt: s.txt) else { continue }
            services[d.id] = s
            list.append(d)
        }
        devices = list.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        // Scanning the code is the choice of device.
        if let d = devices.first(where: \.scanned), !busy { send(to: d) }
    }

    func send(to device: QuickShareDevice) {
        guard let service = services[device.id], !picked.isEmpty, !busy else { return }
        do {
            let id = try share.sendPaths(
                name: name, to: [service.address], paths: picked.map(\.url.path), scanned: device.scanned
            )
            let files = picked.map { QuickShareFile(name: $0.url.lastPathComponent, size: $0.size) }
            transfer = Transfer(id: id, sending: true, device: device.name, kind: device.kind, files: files,
                                total: files.reduce(0) { $0 + $1.size }, step: .connecting)
            stayAwake()
        } catch {
            problem = words(error)
        }
        // A code is for one sending, also so that a failed one isn't tried again by itself.
        renewCode()
    }

    func cancel() {
        guard let t = transfer, t.active else { return }
        share.cancel(id: t.id)
    }

    func dismissTransfer() {
        if !busy { transfer = nil }
    }

    // MARK: - Events

    private func handle(_ id: UInt64, _ event: QuickShareEvent) {
        if case .request(let device, let kind, let code, let files, let total) = event {
            transfer = Transfer(id: id, sending: false, device: device, kind: kind, files: files, total: total,
                                code: code, step: .asking)
            notify(files: files.count, from: device)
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
        case .fileSaved(_, let place):
            t.saved.append(place)
        case .finished:
            t.step = .done
        case .failed(let why):
            t.step = .failed(why)
        }
        transfer = t
        if !t.active { ended(t) }
    }

    private func ended(_ t: Transfer) {
        var problem: String?
        if case .failed(let why) = t.step { problem = why }
        history.insert(Record(date: Date(), sent: t.sending, device: t.device, files: t.files.map(\.name),
                              bytes: t.total, problem: problem, saved: t.saved), at: 0)
        history = Array(history.prefix(50))
        saveHistory()
        center.removeDeliveredNotifications(withIdentifiers: [Self.notificationId])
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

    private func notify(files: Int, from device: String) {
        guard !NSApp.isActive else { return }
        let content = UNMutableNotificationContent()
        content.title = "Quick Share"
        content.body = "\(device) wants to send you \(files == 1 ? "a file" : "\(files) files")."
        content.sound = .default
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
