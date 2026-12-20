import CoreBluetooth
import Foundation
import os

private let log = Logger(subsystem: "my.rfhn.app.terralink", category: "ble")

/// Cross-platform BLE beacon: out-of-band IP/port exchange plus the channel for Bluetooth links.
///
/// Payload (13 bytes): [version=1][IPv4 ×4][port BE ×2][PeerID prefix ×4][L2CAP PSM BE ×2], and on
/// PCs a 14th: [flags]. Flag 1: a PC that takes links through GATT instead (`PcLink`), from 1.2.1.
/// * With no IP the address is 0.0.0.0:0; a PSM of 0 means no Bluetooth links.
/// * Builds before 0.4.6 sent 11 bytes and ignore the PSM.
/// * Android advertises it as Service Data on the 16-bit UUID 0x4460.
/// * macOS cannot advertise service data, so it advertises the Local Name
///   "T" + base64url(payload). Both platforms parse both forms.
enum BeaconCodec {
    static let serviceUUID = CBUUID(string: "4460")
    static let version: UInt8 = 1
    private static let flagPcLinks: UInt8 = 1

    struct Advert {
        var ip: String?
        var port: UInt16
        var prefix: [UInt8]
        var psm: UInt16
        /// A PC that takes Bluetooth links.
        var pcLinks: Bool
    }

    /// Nil when there is nothing to advertise (no IP and no Bluetooth link channel).
    static func encode(ip: String?, port: UInt16, peerId: String, psm: UInt16) -> Data? {
        let parts = ip?.split(separator: ".").compactMap { UInt8($0) }
        let addr = parts?.count == 4 ? parts : nil
        guard addr != nil || psm != 0 else { return nil }
        let p: UInt16 = addr == nil ? 0 : port
        var d = Data([version])
        d.append(contentsOf: addr ?? [0, 0, 0, 0])
        d.append(UInt8(p >> 8))
        d.append(UInt8(p & 0xff))
        d.append(contentsOf: idPrefix(peerId))
        d.append(UInt8(psm >> 8))
        d.append(UInt8(psm & 0xff))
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

    static func decode(_ d: Data) -> Advert? {
        let b = [UInt8](d)
        guard b.count >= 11, b[0] == version else { return nil }
        let port = UInt16(b[5]) << 8 | UInt16(b[6])
        let hasIp = port > 0 && b[1] != 0
        let psm: UInt16 = b.count >= 13 ? UInt16(b[11]) << 8 | UInt16(b[12]) : 0
        let pcLinks = b.count >= 14 && b[13] & flagPcLinks != 0
        guard hasIp || psm != 0 || pcLinks else { return nil }
        return Advert(
            ip: hasIp ? "\(b[1]).\(b[2]).\(b[3]).\(b[4])" : nil,
            port: hasIp ? port : 0,
            prefix: Array(b[7..<11]),
            psm: psm,
            pcLinks: pcLinks
        )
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

final class BleBeacon: NSObject, CBCentralManagerDelegate, CBPeripheralManagerDelegate, CBPeripheralDelegate {
    var onPeerAddress: ((String, UInt16) -> Void)?
    /// (PeerID prefix as 8 hex chars, RSSI dBm), called on the BLE queue at most once a second per peer.
    var onRssi: ((String, Int16) -> Void)?
    /// Bluetooth turned on or off; called on the main queue.
    var onPower: ((Bool) -> Void)?
    /// Byte pipes for Bluetooth-only messaging; registered with the core as its link delegate.
    let links = BleLinks()

    /// Retry spacing per peer, and how long the side with the higher PeerID prefix waits so
    /// that usually only one side dials.
    private static let retryInterval: TimeInterval = 30
    private static let deferInterval: TimeInterval = 8
    private static let connectTimeout: TimeInterval = 15
    /// When both sides have an IP, Wi-Fi usually connects them within a beacon: give it time.
    private static let ipGrace: TimeInterval = 30

    private let queue = DispatchQueue(label: "terralink.ble", qos: .utility)
    private var central: CBCentralManager?
    private var peripheral: CBPeripheralManager?
    private var advertisement: Data?
    private var ownPeerId = ""
    private var ip: String?
    private var port: UInt16 = 0
    /// Our published L2CAP channel (0 = none). bluetoothd keeps a published channel across radio
    /// power cycles and even after the app exits, and has room for only about 20 system-wide, so
    /// every channel published here must be unpublished: on stop, before republishing, and on quit.
    private var psm: CBL2CAPPSM = 0
    private var publishing = false
    /// True while the radio node runs (start called, stop not yet).
    private var active = false
    private var publishFailures = 0
    private var ownPrefix: [UInt8] = []
    private var lastReported: [String: Date] = [:]
    private var lastRssi: [String: Date] = [:]
    /// PeerID prefix → (first sighting, last attempt).
    private var sightings: [String: (first: Date, attempt: Date)] = [:]
    /// Peripherals being dialled or carrying a link, with the PSM to open (0 = a PC).
    private var dialing: [UUID: (peripheral: CBPeripheral, psm: CBL2CAPPSM)] = [:]
    private var linked: [UUID: CBPeripheral] = [:]
    /// PCs being dialled or linked.
    private var pcs: [UUID: PcLink] = [:]

    override init() {
        super.init()
        // A call on a link a peer opened to us: ask that central for a fast connection interval.
        links.onRealtime = { [weak self] channel, on in
            guard let self, let central = channel.peer as? CBCentral else { return }
            self.queue.async {
                self.peripheral?.setDesiredConnectionLatency(on ? .low : .medium, for: central)
            }
        }
    }

    func start(ip: String?, port: UInt16, ownPeerId: String) {
        queue.async {
            self.ownPeerId = ownPeerId
            self.ownPrefix = BeaconCodec.idPrefix(ownPeerId)
            self.ip = ip
            self.port = port
            if !self.active {
                self.active = true
                self.publishFailures = 0
            }
            if self.central == nil {
                self.central = CBCentralManager(delegate: self, queue: self.queue)
                self.peripheral = CBPeripheralManager(delegate: self, queue: self.queue)
            } else {
                if self.central?.state == .poweredOn, self.central?.isScanning == false { self.startScan() }
                self.ensurePublished()
                self.applyAdvertising()
            }
        }
    }

    /// Synchronous, so the channel is released even when called as the app quits.
    func stop() {
        queue.sync {
            self.active = false
            self.central?.stopScan()
            self.peripheral?.stopAdvertising()
            self.unpublish()
            self.advertisement = nil
            self.links.closeAll()
            self.dropPcs()
            for p in self.dialing.values.map(\.peripheral) + Array(self.linked.values) {
                self.central?.cancelPeripheralConnection(p)
            }
            self.dialing.removeAll()
            self.linked.removeAll()
        }
    }

    /// Releases our channel. Only possible while powered on; otherwise `psm` is kept and released
    /// at the next power-on.
    private func unpublish() {
        guard psm != 0, let p = peripheral, p.state == .poweredOn else { return }
        p.unpublishL2CAPChannel(psm)
        log.info("unpublished L2CAP PSM \(self.psm)")
        psm = 0
    }

    private func ensurePublished() {
        guard active, psm == 0, !publishing, let p = peripheral, p.state == .poweredOn else { return }
        publishing = true
        p.publishL2CAPChannel(withEncryption: false)
    }

    private func applyAdvertising() {
        guard let p = peripheral, p.state == .poweredOn else { return }
        let payload = BeaconCodec.encode(ip: ip, port: port, peerId: ownPeerId, psm: psm)
        guard payload != advertisement else { return }
        advertisement = payload
        p.stopAdvertising()
        guard let payload else { return }
        p.startAdvertising([
            CBAdvertisementDataServiceUUIDsKey: [BeaconCodec.serviceUUID],
            CBAdvertisementDataLocalNameKey: BeaconCodec.localName(for: payload),
        ])
    }

    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        let on = central.state == .poweredOn
        let callback = onPower
        DispatchQueue.main.async { callback?(on) }
        guard on else {
            // The radio went away with every connection.
            links.closeAll()
            dropPcs()
            dialing.removeAll()
            linked.removeAll()
            return
        }
        if active { startScan() }
    }

    private func startScan() {
        central?.scanForPeripherals(
            withServices: [BeaconCodec.serviceUUID],
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: true]
        )
    }

    func peripheralManagerDidUpdateState(_ peripheral: CBPeripheralManager) {
        if peripheral.state == .poweredOn {
            // A channel from before the power cycle may still be registered: release it first.
            unpublish()
            ensurePublished()
        } else {
            publishing = false
            advertisement = nil
        }
        applyAdvertising()
    }

    func peripheralManager(_ peripheral: CBPeripheralManager, didPublishL2CAPChannel PSM: CBL2CAPPSM, error: Error?) {
        publishing = false
        if let error {
            publishFailures += 1
            log.error("publish L2CAP failed (\(self.publishFailures)): \(error.localizedDescription, privacy: .public)")
            // Retry a few times, slowly: a full channel table frees up only when others release theirs.
            if publishFailures < 5 {
                queue.asyncAfter(deadline: .now() + 60) { [weak self] in self?.ensurePublished() }
            }
            return
        }
        publishFailures = 0
        // Published after stop() was called: give it straight back.
        guard active else {
            peripheral.unpublishL2CAPChannel(PSM)
            return
        }
        psm = PSM
        log.info("published L2CAP PSM \(PSM)")
        applyAdvertising()
    }

    /// A peer opened a Bluetooth link to us.
    func peripheralManager(_ peripheral: CBPeripheralManager, didOpen channel: CBL2CAPChannel?, error: Error?) {
        guard let channel, error == nil else { return }
        log.info("incoming Bluetooth link open")
        links.register(channel, outgoing: false)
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
        if beacon.psm != 0 || beacon.pcLinks {
            maybeDial(peripheral, prefix: hex, psm: CBL2CAPPSM(beacon.psm), bothHaveIp: beacon.ip != nil && ip != nil)
        }
        guard let ip = beacon.ip else { return }
        let key = "\(ip):\(beacon.port)"
        if let last = lastReported[key], Date().timeIntervalSince(last) < 30 { return }
        lastReported[key] = Date()
        let callback = onPeerAddress
        let port = beacon.port
        DispatchQueue.main.async { callback?(ip, port) }
    }

    // MARK: - Bluetooth links (central side)

    /// Opens a link to an advertising peer when the core wants one (no IP path to it). Dialling out
    /// works even when our own channel could not be published.
    private func maybeDial(_ p: CBPeripheral, prefix: String, psm: CBL2CAPPSM, bothHaveIp: Bool) {
        guard active, dialing[p.identifier] == nil, linked[p.identifier] == nil else { return }
        let now = Date()
        var s = sightings[prefix] ?? (first: now, attempt: .distantPast)
        defer { sightings[prefix] = s }
        if now.timeIntervalSince(s.attempt) < Self.retryInterval { return }
        let ownHex = ownPrefix.map { String(format: "%02x", $0) }.joined()
        // A PC never dials: no need to let it go first.
        if psm != 0, ownHex > prefix, now.timeIntervalSince(s.first) < Self.deferInterval { return }
        if bothHaveIp, now.timeIntervalSince(s.first) < Self.ipGrace { return }
        guard linkWanted(idPrefix: prefix) else {
            // Reachable already: count the peer as new when it is next wanted.
            s.first = now
            return
        }
        s.attempt = now
        log.info("dialing \(prefix, privacy: .public) on \(psm == 0 ? "a PC" : "PSM \(psm)", privacy: .public)")
        dialing[p.identifier] = (p, psm)
        central?.connect(p, options: nil)
        let id = p.identifier
        queue.asyncAfter(deadline: .now() + Self.connectTimeout) { [weak self] in
            guard let self, let d = self.dialing.removeValue(forKey: id) else { return }
            self.pcs.removeValue(forKey: id)?.disconnected()
            self.central?.cancelPeripheralConnection(d.peripheral)
        }
    }

    func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        guard let d = dialing[peripheral.identifier] else {
            if linked[peripheral.identifier] == nil { central.cancelPeripheralConnection(peripheral) }
            return
        }
        guard d.psm != 0 else {
            openPc(peripheral)
            return
        }
        peripheral.delegate = self
        peripheral.openL2CAPChannel(d.psm)
    }

    func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
        log.info("connect failed: \(error?.localizedDescription ?? "unknown", privacy: .public)")
        dialing[peripheral.identifier] = nil
    }

    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: Error?) {
        dialing[peripheral.identifier] = nil
        linked[peripheral.identifier] = nil
        pcs.removeValue(forKey: peripheral.identifier)?.disconnected()
    }

    /// Connected to a PC: `PcLink` does the rest, and is the peripheral's delegate from here.
    private func openPc(_ p: CBPeripheral) {
        let id = p.identifier
        let pc = PcLink(p, queue: queue, owner: links)
        pcs[id] = pc
        pc.onOpen = { [weak self] in
            guard let self, self.dialing.removeValue(forKey: id) != nil else { return false }
            self.linked[id] = p
            return true
        }
        pc.onEnd = { [weak self] in
            guard let self else { return }
            self.pcs[id] = nil
            self.dialing[id] = nil
            self.linked[id] = nil
            self.central?.cancelPeripheralConnection(p)
        }
        pc.start()
    }

    /// Their connections are gone or about to be.
    private func dropPcs() {
        let all = Array(pcs.values)
        pcs.removeAll()
        all.forEach { $0.disconnected() }
    }

    func peripheral(_ peripheral: CBPeripheral, didOpen channel: CBL2CAPChannel?, error: Error?) {
        let id = peripheral.identifier
        guard dialing.removeValue(forKey: id) != nil else { return }
        guard let channel, error == nil else {
            log.info("open L2CAP failed: \(error?.localizedDescription ?? "unknown", privacy: .public)")
            central?.cancelPeripheralConnection(peripheral)
            return
        }
        log.info("outgoing Bluetooth link open")
        linked[id] = peripheral
        links.register(channel, outgoing: true) { [weak self] in
            self?.queue.async {
                guard let self, let p = self.linked.removeValue(forKey: id) else { return }
                self.central?.cancelPeripheralConnection(p)
            }
        }
    }
}
