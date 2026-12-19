import AVFoundation
import CoreAudio
import AudioToolbox
import os

/// The sound of a Ring or an SOS: unmutes this Mac and turns it up, then puts both back. Focus and
/// Do Not Disturb silence only notifications, so they don't matter here.
@MainActor
final class AlertSounder {
    private struct Before: Codable {
        let device: String
        let volume: Float32?
        let muted: Bool?
    }

    private static let savedKey = "alertVolumeBefore"
    private var player: AVAudioPlayer?
    private var timer: Task<Void, Never>?
    private let log = Logger(subsystem: "my.rfhn.app.terralink", category: "alert")
    /// The sound ran for its whole time.
    var onEnd: (() -> Void)?

    init() {
        // The app was killed while an alert sounded.
        restoreVolume()
    }

    /// False when this Mac couldn't make a sound.
    func start(_ kind: AlertKind, seconds: UInt32) -> Bool {
        stop()
        do {
            let p = try AVAudioPlayer(data: alertSound(kind: kind))
            raiseVolume()
            p.numberOfLoops = -1
            guard p.play() else {
                restoreVolume()
                return false
            }
            player = p
        } catch {
            log.error("no alert sound: \(error.localizedDescription, privacy: .public)")
            return false
        }
        timer = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(seconds) * 1_000_000_000)
            guard !Task.isCancelled else { return }
            self?.stop()
            self?.onEnd?()
        }
        return true
    }

    /// A short, quiet tone for someone who is in a call, at the volume it already has.
    func hint(_ kind: AlertKind) {
        stop()
        guard let p = try? AVAudioPlayer(data: alertSound(kind: kind)) else { return }
        p.volume = 0.15
        p.numberOfLoops = -1
        p.play()
        player = p
        timer = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            if !Task.isCancelled { self?.stop() }
        }
    }

    func stop() {
        timer?.cancel()
        timer = nil
        player?.stop()
        player = nil
        restoreVolume()
    }

    // MARK: - Volume

    private func raiseVolume() {
        guard let id = Self.defaultDevice(), let uid = Self.uid(id) else { return }
        let before = Before(device: uid, volume: Self.volume(id), muted: Self.muted(id))
        // Saved first, so that a crash can't leave the Mac at full volume.
        if let data = try? JSONEncoder().encode(before) { UserDefaults.standard.set(data, forKey: Self.savedKey) }
        // Half for headphones, to protect hearing.
        if before.volume != nil { Self.setVolume(id, Self.onTheEar(id) ? 0.5 : 1) }
        if before.muted == true { Self.setMuted(id, false) }
    }

    private func restoreVolume() {
        guard let data = UserDefaults.standard.data(forKey: Self.savedKey),
              let before = try? JSONDecoder().decode(Before.self, from: data) else { return }
        // Unplugged meanwhile: kept, and put back when it returns.
        guard let id = Self.device(before.device) else { return }
        if let v = before.volume { Self.setVolume(id, v) }
        if before.muted == true { Self.setMuted(id, true) }
        UserDefaults.standard.removeObject(forKey: Self.savedKey)
    }

    private static func address(_ selector: AudioObjectPropertySelector, output: Bool = true) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(
            mSelector: selector,
            mScope: output ? kAudioDevicePropertyScopeOutput : kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain)
    }

    private static func get<T>(_ id: AudioObjectID, _ address: AudioObjectPropertyAddress, _ start: T) -> T? {
        var a = address, value = start, size = UInt32(MemoryLayout<T>.size)
        guard AudioObjectHasProperty(id, &a),
              withUnsafeMutablePointer(to: &value, { AudioObjectGetPropertyData(id, &a, 0, nil, &size, $0) }) == noErr else { return nil }
        return value
    }

    private static func set<T>(_ id: AudioObjectID, _ address: AudioObjectPropertyAddress, _ new: T) {
        var a = address, settable: DarwinBoolean = false
        guard AudioObjectHasProperty(id, &a), AudioObjectIsPropertySettable(id, &a, &settable) == noErr, settable.boolValue else { return }
        _ = withUnsafePointer(to: new) { AudioObjectSetPropertyData(id, &a, 0, nil, UInt32(MemoryLayout<T>.size), $0) }
    }

    private static func defaultDevice() -> AudioObjectID? {
        let id = get(AudioObjectID(kAudioObjectSystemObject), address(kAudioHardwarePropertyDefaultOutputDevice, output: false),
                     AudioObjectID(kAudioObjectUnknown))
        return id == kAudioObjectUnknown ? nil : id
    }

    private static func uid(_ id: AudioObjectID) -> String? {
        var a = address(kAudioDevicePropertyDeviceUID, output: false)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(id, &a, 0, nil, &size, &value) == noErr else { return nil }
        return value?.takeRetainedValue() as String?
    }

    private static func device(_ wanted: String) -> AudioObjectID? {
        var a = address(kAudioHardwarePropertyDevices, output: false)
        let system = AudioObjectID(kAudioObjectSystemObject)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(system, &a, 0, nil, &size) == noErr else { return nil }
        var ids = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(system, &a, 0, nil, &size, &ids) == noErr else { return nil }
        return ids.first { uid($0) == wanted }
    }

    private static func volume(_ id: AudioObjectID) -> Float32? {
        get(id, address(kAudioHardwareServiceDeviceProperty_VirtualMainVolume), Float32(0))
    }
    private static func setVolume(_ id: AudioObjectID, _ v: Float32) {
        set(id, address(kAudioHardwareServiceDeviceProperty_VirtualMainVolume), v)
    }
    private static func muted(_ id: AudioObjectID) -> Bool? {
        get(id, address(kAudioDevicePropertyMute), UInt32(0)).map { $0 != 0 }
    }
    private static func setMuted(_ id: AudioObjectID, _ on: Bool) {
        set(id, address(kAudioDevicePropertyMute), UInt32(on ? 1 : 0))
    }

    /// Headphones, as far as the Mac can tell: the headphone jack, or a Bluetooth or USB device.
    private static func onTheEar(_ id: AudioObjectID) -> Bool {
        switch get(id, address(kAudioDevicePropertyTransportType, output: false), UInt32(0)) {
        case kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE, kAudioDeviceTransportTypeUSB:
            return true
        case kAudioDeviceTransportTypeBuiltIn:
            return get(id, address(kAudioDevicePropertyDataSource), UInt32(0)) == 0x6864_706E  // 'hdpn'
        default:
            return false
        }
    }
}
