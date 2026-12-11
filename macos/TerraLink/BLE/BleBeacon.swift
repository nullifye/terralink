import CoreBluetooth
import Foundation

/// Cross-platform BLE beacon used only for out-of-band IP/port exchange.
///
/// Payload (11 bytes): [version=1][IPv4 ×4][port BE ×2][PeerID prefix ×4]
/// * Android advertises it as Service Data on the 16-bit UUID 0x4460.
/// * macOS cannot advertise service data, so it advertises the Local Name
///   "T" + base64url(payload). Both platforms parse both forms.
enum BeaconCodec {
    static let serviceUUID = CBUUID(string: "4460")
    static let version: UInt8 = 1

    static func encode(ip: String, port: UInt16, peerId: String) -> Data? {
        let parts = ip.split(separator: ".").compactMap { UInt8($0) }
        guard parts.count == 4 else { return nil }
        var d = Data([version])
        d.append(contentsOf: parts)
        d.append(UInt8(port >> 8))
        d.append(UInt8(port & 0xff))
        d.append(contentsOf: idPrefix(peerId))
        return d
    }

    static func idPrefix(_ peerId: String) -> [UInt8] {
        var out: [UInt8] = []
        var chars = Array(peerId.utf8)
        while out.count < 4, chars.count >= 2 {
            let hex = String(bytes: chars.prefix(2), encoding: .utf8) ?? "00"
            out.append(UInt8(hex, radix: 16) ?? 0)
            chars.removeFirst(2)
        }
        while out.count < 4 { out.append(0) }
        return out
    }

    static func decode(_ d: Data) -> (ip: String, port: UInt16, prefix: [UInt8])? {
        let b = [UInt8](d)
        guard b.count >= 11, b[0] == version else { return nil }
        let ip = "\(b[1]).\(b[2]).\(b[3]).\(b[4])"
        let port = UInt16(b[5]) << 8 | UInt16(b[6])
        guard port > 0, b[1] != 0 else { return nil }
        return (ip, port, Array(b[7..<11]))
    }

    static func localName(for payload: Data) -> String {
        "T" + payload.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    static func payload(fromLocalName name: String) -> Data? {
        guard name.hasPrefix("T"), name.count > 8 else { return nil }
        var s = String(name.dropFirst())
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        while s.count % 4 != 0 { s += "=" }
        return Data(base64Encoded: s)
    }
}

final class BleBeacon: NSObject, CBCentralManagerDelegate, CBPeripheralManagerDelegate {
    var onPeerAddress: ((String, UInt16) -> Void)?
    /// (PeerID prefix as 8 hex chars, RSSI dBm), called on the BLE queue at most once a second per peer.
    var onRssi: ((String, Int16) -> Void)?

    private let queue = DispatchQueue(label: "terralink.ble", qos: .utility)
    private var central: CBCentralManager?
    private var peripheral: CBPeripheralManager?
    private var advertisement: Data?
    private var ownPrefix: [UInt8] = []
    private var lastReported: [String: Date] = [:]
    private var lastRssi: [String: Date] = [:]

    func start(advertising payload: Data?, ownPeerId: String) {
        queue.async {
            self.ownPrefix = BeaconCodec.idPrefix(ownPeerId)
            let changed = payload != self.advertisement
            self.advertisement = payload
            if self.central == nil {
                self.central = CBCentralManager(delegate: self, queue: self.queue)
                self.peripheral = CBPeripheralManager(delegate: self, queue: self.queue)
            } else if changed {
                self.applyAdvertising()
            }
        }
    }

    func stop() {
        queue.async {
            self.central?.stopScan()
            self.peripheral?.stopAdvertising()
            self.advertisement = nil
        }
    }

    private func applyAdvertising() {
        guard let p = peripheral, p.state == .poweredOn else { return }
        p.stopAdvertising()
        guard let payload = advertisement else { return }
        p.startAdvertising([
            CBAdvertisementDataServiceUUIDsKey: [BeaconCodec.serviceUUID],
            CBAdvertisementDataLocalNameKey: BeaconCodec.localName(for: payload),
        ])
    }

    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        guard central.state == .poweredOn else { return }
        central.scanForPeripherals(
            withServices: [BeaconCodec.serviceUUID],
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: true]
        )
    }

    func peripheralManagerDidUpdateState(_ peripheral: CBPeripheralManager) {
        applyAdvertising()
    }

    func centralManager(_ central: CBCentralManager, didDiscover peripheral: CBPeripheral,
                        advertisementData: [String: Any], rssi RSSI: NSNumber) {
        var payload: Data?
        if let sd = advertisementData[CBAdvertisementDataServiceDataKey] as? [CBUUID: Data] {
            payload = sd[BeaconCodec.serviceUUID]
        }
        if payload == nil, let name = advertisementData[CBAdvertisementDataLocalNameKey] as? String {
            payload = BeaconCodec.payload(fromLocalName: name)
        }
        guard let data = payload, let beacon = BeaconCodec.decode(data), beacon.prefix != ownPrefix else { return }
        let rssi = RSSI.intValue
        let hex = beacon.prefix.map { String(format: "%02x", $0) }.joined()
        // 127 = "not available" on Apple platforms.
        if rssi != 127, rssi >= -127, rssi < 20, Date().timeIntervalSince(lastRssi[hex] ?? .distantPast) >= 1 {
            lastRssi[hex] = Date()
            onRssi?(hex, Int16(rssi))
        }
        let key = "\(beacon.ip):\(beacon.port)"
        if let last = lastReported[key], Date().timeIntervalSince(last) < 30 { return }
        lastReported[key] = Date()
        let callback = onPeerAddress
        DispatchQueue.main.async { callback?(beacon.ip, beacon.port) }
    }
}
