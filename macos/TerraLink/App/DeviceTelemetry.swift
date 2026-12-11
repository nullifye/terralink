import AudioToolbox
import CoreAudio
import Foundation
import IOKit
import IOKit.ps

/// Static description of this Mac advertised to peers.
enum DeviceInfo {
    static let brand = "Apple"

    /// Marketing name from the device tree (e.g. "MacBook Air (M2, 2022)"), else hw.model ("Mac14,2").
    static var model: String {
        let entry = IORegistryEntryFromPath(kIOMainPortDefault, "IODeviceTree:/product")
        if entry != 0 {
            defer { IOObjectRelease(entry) }
            if let data = IORegistryEntryCreateCFProperty(entry, "product-name" as CFString, kCFAllocatorDefault, 0)?
                .takeRetainedValue() as? Data,
                let name = String(data: data, encoding: .utf8)?.trimmingCharacters(in: CharacterSet(charactersIn: "\0").union(.whitespaces)),
                !name.isEmpty {
                return name
            }
        }
        var size = 0
        sysctlbyname("hw.model", nil, &size, nil, 0)
        guard size > 0 else { return "Mac" }
        var buf = [CChar](repeating: 0, count: size)
        sysctlbyname("hw.model", &buf, &size, nil, 0)
        return String(cString: buf)
    }

    static var osVersion: String {
        let v = ProcessInfo.processInfo.operatingSystemVersion
        return v.patchVersion > 0 ? "macOS \(v.majorVersion).\(v.minorVersion).\(v.patchVersion)"
            : "macOS \(v.majorVersion).\(v.minorVersion)"
    }

    static var appVersion: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    }
}

/// Reports the internal battery (if any) to the core, only when level or charging changes.
/// Event-driven through IOKit power-source notifications; no polling.
final class BatteryMonitor {
    private var source: CFRunLoopSource?
    private var last: (UInt8, Bool)?
    private let onChange: (UInt8, Bool) -> Void

    init(onChange: @escaping (UInt8, Bool) -> Void) {
        self.onChange = onChange
    }

    func start() {
        guard source == nil else { return }
        let ctx = Unmanaged.passUnretained(self).toOpaque()
        if let src = IOPSNotificationCreateRunLoopSource({ ctx in
            guard let ctx else { return }
            Unmanaged<BatteryMonitor>.fromOpaque(ctx).takeUnretainedValue().read()
        }, ctx)?.takeRetainedValue() {
            source = src
            CFRunLoopAddSource(CFRunLoopGetMain(), src, .defaultMode)
        }
        read()
    }

    func stop() {
        if let src = source { CFRunLoopRemoveSource(CFRunLoopGetMain(), src, .defaultMode) }
        source = nil
        last = nil
    }

    deinit { stop() }

    private func read() {
        let now = Self.current()
        if let l = last, l == now { return }
        last = now
        onChange(now.0, now.1)
    }

    /// (percent 0-100 or 255 when there is no battery, charging/plugged in).
    static func current() -> (UInt8, Bool) {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let list = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] else { return (255, false) }
        for ps in list {
            guard let d = IOPSGetPowerSourceDescription(info, ps)?.takeUnretainedValue() as? [String: Any],
                  (d[kIOPSTypeKey] as? String) == kIOPSInternalBatteryType,
                  let cur = d[kIOPSCurrentCapacityKey] as? Int,
                  let max = d[kIOPSMaxCapacityKey] as? Int, max > 0 else { continue }
            let pct = UInt8(clamping: Swift.min(100, Swift.max(0, cur * 100 / max)))
            let charging = (d[kIOPSIsChargingKey] as? Bool ?? false)
                || (d[kIOPSPowerSourceStateKey] as? String) == kIOPSACPowerValue
            return (pct, charging)
        }
        return (255, false)
    }
}

/// Reports the default output device's volume and mute state to the core (Macs have no
/// vibrate mode, and Focus state is not readable by apps). Driven by CoreAudio listeners.
final class SoundMonitor {
    private var device = AudioObjectID(kAudioObjectUnknown)
    private var last: (SoundMode, UInt8)?
    private let onChange: (SoundMode, UInt8) -> Void
    private var started = false

    private static var defaultOutputAddr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDefaultOutputDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain)
    private static var volumeAddr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwareServiceDeviceProperty_VirtualMainVolume,
        mScope: kAudioDevicePropertyScopeOutput,
        mElement: kAudioObjectPropertyElementMain)
    private static var muteAddr = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyMute,
        mScope: kAudioDevicePropertyScopeOutput,
        mElement: kAudioObjectPropertyElementMain)

    private lazy var deviceChanged: AudioObjectPropertyListenerBlock = { [weak self] _, _ in self?.rebind() }
    private lazy var levelChanged: AudioObjectPropertyListenerBlock = { [weak self] _, _ in self?.read() }

    init(onChange: @escaping (SoundMode, UInt8) -> Void) {
        self.onChange = onChange
    }

    func start() {
        guard !started else { return }
        started = true
        AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &Self.defaultOutputAddr, .main, deviceChanged)
        rebind()
    }

    func stop() {
        guard started else { return }
        started = false
        AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &Self.defaultOutputAddr, .main, deviceChanged)
        unbindDevice()
        last = nil
    }

    deinit { stop() }

    private func unbindDevice() {
        guard device != kAudioObjectUnknown else { return }
        AudioObjectRemovePropertyListenerBlock(device, &Self.volumeAddr, .main, levelChanged)
        AudioObjectRemovePropertyListenerBlock(device, &Self.muteAddr, .main, levelChanged)
        device = AudioObjectID(kAudioObjectUnknown)
    }

    private func rebind() {
        unbindDevice()
        var id = AudioObjectID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        if AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &Self.defaultOutputAddr, 0, nil, &size, &id) == noErr {
            device = id
            if AudioObjectHasProperty(id, &Self.volumeAddr) {
                AudioObjectAddPropertyListenerBlock(id, &Self.volumeAddr, .main, levelChanged)
            }
            if AudioObjectHasProperty(id, &Self.muteAddr) {
                AudioObjectAddPropertyListenerBlock(id, &Self.muteAddr, .main, levelChanged)
            }
        }
        read()
    }

    private func read() {
        var volume: UInt8 = 255
        var muted = false
        if device != kAudioObjectUnknown {
            var v: Float32 = 0
            var size = UInt32(MemoryLayout<Float32>.size)
            if AudioObjectHasProperty(device, &Self.volumeAddr),
               AudioObjectGetPropertyData(device, &Self.volumeAddr, 0, nil, &size, &v) == noErr {
                volume = UInt8(clamping: Int((v * 100).rounded()))
            }
            var m: UInt32 = 0
            size = UInt32(MemoryLayout<UInt32>.size)
            if AudioObjectHasProperty(device, &Self.muteAddr),
               AudioObjectGetPropertyData(device, &Self.muteAddr, 0, nil, &size, &m) == noErr {
                muted = m != 0
            }
        }
        let now: (SoundMode, UInt8) = (device == kAudioObjectUnknown ? .unknown : (muted ? .silent : .sound), volume)
        if let l = last, l.0 == now.0, l.1 == now.1 { return }
        last = now
        onChange(now.0, now.1)
    }
}
