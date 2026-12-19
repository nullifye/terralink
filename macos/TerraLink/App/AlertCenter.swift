import AppKit
import CoreLocation
import SwiftUI

/// Ring and SOS. The core decides who may make this Mac sound and tells the other side what
/// happened; this plays the sound, shows the alert, and holds what the screens need.
@MainActor
final class AlertCenter: ObservableObject {
    enum Locating { case idle, searching, notFound }

    /// From others and not yet answered here, the most urgent first.
    @Published private(set) var alerts: [LoudAlert] = []
    /// The alert this Mac is sounding for now.
    @Published private(set) var sounding: LoudAlert?
    /// This Mac's own SOS.
    @Published private(set) var sos: ActiveSos? {
        didSet { stayAwake() }
    }
    @Published private(set) var locating = Locating.idle
    @Published private(set) var access = LocationProvider.shared.access
    /// Devices this Mac rang, by PeerID.
    @Published private(set) var rings: [String: AlertState] = [:]
    /// Trusted people can make this Mac sound.
    @Published private(set) var loud = true
    /// The SOS page is open.
    @Published var open = false

    weak var model: AppModel?
    private let sounder = AlertSounder()
    private let panel = FloatingPanel(below: 100)
    /// Answered here: a newer location doesn't bring it back.
    private var handled: Set<String> = []
    private var awake: NSObjectProtocol?

    init() {
        sounder.onEnd = { [weak self] in self?.finished() }
        LocationProvider.shared.onAccessChange = { [weak self] in self?.accessChanged() }
    }

    private func key(_ a: LoudAlert) -> String { "\(a.peerId)-\(a.id)" }
    func isSounding(_ a: LoudAlert) -> Bool { sounding.map { key($0) == key(a) } ?? false }

    // MARK: - Node

    func nodeStarted() {
        loud = getLoudAlerts()
        sos = activeSos()
    }

    func nodeStopped() {
        sounder.stop()
        sounding = nil
        alerts = []
        rings = [:]
        sos = nil
        panel.hide()
    }

    func setLoud(_ on: Bool) {
        guard model?.isRunning == true else { return }
        setLoudAlerts(enabled: on)
        loud = getLoudAlerts()
    }

    // MARK: - From others

    func received(_ a: LoudAlert) {
        guard a.active else { return remove(a) }
        guard !handled.contains(key(a)) else { return }
        if let i = alerts.firstIndex(where: { key($0) == key(a) }) {
            alerts[i] = a  // a newer location
            refreshPanel()
            return
        }
        alerts.append(a)
        alerts.sort { $0.kind == .sos && $1.kind != .sos }
        answer(a, a.loud ? sound(a) : .onScreen)
        if a.loud {
            if !NSApp.isActive { NSApp.requestUserAttention(.criticalRequest) }
        } else if !NSApp.isActive {
            model?.notifyAlert(a)
        }
        refreshPanel()
    }

    private func sound(_ a: LoudAlert) -> AlertState {
        if model?.call != nil {
            sounder.hint(a.kind)
            return .onScreen
        }
        if let current = sounding {
            // A ring never takes over from an SOS.
            if current.kind == .sos && a.kind == .ring { return .onScreen }
            answer(current, .finished)
        }
        guard sounder.start(a.kind, seconds: a.soundSecs) else {
            sounding = nil
            return .onScreen
        }
        sounding = a
        return .sounding
    }

    private func finished() {
        guard let a = sounding else { return }
        sounding = nil
        answer(a, .finished)
        refreshPanel()
    }

    private func answer(_ a: LoudAlert, _ state: AlertState) {
        answerAlert(peerId: a.peerId, id: a.id, state: state)
    }

    private func remove(_ a: LoudAlert) {
        if isSounding(a) {
            sounder.stop()
            sounding = nil
        }
        handled.insert(key(a))
        alerts.removeAll { key($0) == key(a) }
        model?.clearAlertNotification(a)
        refreshPanel()
    }

    /// Stops the sound; an SOS stays on screen to act on.
    func hush() {
        guard let a = sounding else { return }
        sounder.stop()
        sounding = nil
        answer(a, .silenced)
        refreshPanel()
    }

    /// Stops the sound and takes the alert off the screen.
    func close(_ a: LoudAlert) {
        answer(a, .silenced)
        remove(a)
    }

    func onMyWay(_ a: LoudAlert) {
        answer(a, .onMyWay)
        remove(a)
        showChat(a.peerId)
    }

    func call(_ a: LoudAlert) {
        hush()
        showChat(a.peerId)
        model?.placeCall(to: a.peerId, mode: .fullDuplex)
    }

    private func showChat(_ peerId: String) {
        NSApp.activate(ignoringOtherApps: true)
        NSApp.windows.first { !($0 is NSPanel) }?.makeKeyAndOrderFront(nil)
        open = false
        model?.selection = .peer(peerId)
    }

    /// A call needs the speakers.
    func callConnected() {
        if let a = sounding {
            sounder.stop()
            sounding = nil
            answer(a, .finished)
        }
        refreshPanel()
    }

    /// Quiet alerts (loud ones are off here) wait as a notification until the app is in front.
    func refreshPanel() {
        guard let a = alerts.first(where: { $0.loud || NSApp.isActive }) else { return panel.hide() }
        panel.show(AlertPanelView(alert: a, sounding: isSounding(a), inCall: model?.call != nil, more: alerts.count - 1, center: self), width: 400)
    }

    // MARK: - Ring someone

    func ringChanged(_ peerId: String, _ state: AlertState) { rings[peerId] = state }

    /// nil when it is on its way, else why not.
    func ring(_ peerId: String) -> String? {
        do {
            try ringPeer(peerId: peerId)
            return nil
        } catch TerraLinkError.PeerNeedsAlerts {
            return "Needs TerraLink 1.1.0 or later"
        } catch TerraLinkError.PeerNotFound {
            return "Not reachable"
        } catch {
            return "Failed: \(describe(error))"
        }
    }

    func stopRinging(_ peerId: String) { stopRing(peerId: peerId) }

    // MARK: - Our SOS

    func sosChanged() {
        guard model?.isRunning == true else { return }
        sos = activeSos()
    }

    /// Goes out at once; a location that takes longer follows by itself. nil, or why it failed.
    func send() -> String? {
        let known = LocationProvider.shared.fresh
        do {
            try sendSos(location: known.map(Self.shared))
        } catch {
            return "Could not send the SOS: \(describe(error))"
        }
        sosChanged()
        if known == nil { findLocation() }
        return nil
    }

    /// Looks for this Mac's location and sends it, while an SOS is active.
    func findLocation() {
        guard access == .allowed, locating != .searching else { return }
        locating = .searching
        Task {
            if let l = try? await LocationProvider.shared.current() {
                setSosLocation(location: Self.shared(l))
                locating = .idle
                sosChanged()
            } else {
                locating = .notFound
            }
        }
    }

    func allowLocation() {
        if access == .ask {
            LocationProvider.shared.ask()
        } else if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices") {
            NSWorkspace.shared.open(u)
        }
    }

    private func accessChanged() {
        access = LocationProvider.shared.access
        if access == .allowed, let s = sos, s.location == nil { findLocation() }
    }

    func safe() {
        endSos()
        locating = .idle
        sosChanged()
    }

    private static func shared(_ l: CLLocation) -> SharedLocation {
        SharedLocation(latitude: l.coordinate.latitude, longitude: l.coordinate.longitude,
                       accuracyM: l.horizontalAccuracy >= 0 ? UInt32(l.horizontalAccuracy.rounded()) : nil)
    }

    /// Asleep, this Mac couldn't alert people who come into range.
    private func stayAwake() {
        if sos != nil, awake == nil {
            awake = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .idleSystemSleepDisabled], reason: "SOS is active")
        } else if sos == nil, let a = awake {
            ProcessInfo.processInfo.endActivity(a)
            awake = nil
        }
    }
}
