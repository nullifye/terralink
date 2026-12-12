import CoreBluetooth
import Foundation
import os

/// A LoRa radio running the open Meshtastic firmware, connected over Bluetooth (GATT). This class
/// only moves the radio's client-API messages: ToRadio writes from the core, and FromRadio values
/// read until empty after every write and every FromNum notification. The core speaks the API and
/// carries TerraLink frames as private-app packets on the radio's LoRa mesh.
///
/// CoreBluetooth runs on one queue, one GATT operation at a time. The chosen radio is remembered
/// (by its peripheral identifier) and reconnected whenever it is in range; macOS asks for the
/// pairing PIN itself.
final class LoraRadio: NSObject, ObservableObject, RadioDelegate {
    enum Phase { case none, connecting, connected, waiting }

    struct Found: Identifiable, Equatable {
        let id: UUID
        let name: String
        let rssi: Int
    }

    @Published private(set) var phase: Phase = .none
    @Published private(set) var name = ""
    @Published private(set) var detail = ""
    @Published private(set) var found: [Found] = []
    @Published private(set) var scanning = false

    private static let service = CBUUID(string: "6ba1b218-15a8-461f-9fa8-5dcae273eafd")
    private static let toRadioId = CBUUID(string: "f75c76d2-129e-4dad-a1dd-7866124401e7")
    private static let fromRadioId = CBUUID(string: "2c55e69e-4993-11ed-b878-0242ac120002")
    private static let fromNumId = CBUUID(string: "ed9da18c-a800-4f66-a670-aa7547e34453")
    /// ToRadio writes queued before more are refused (the core's outbox retries).
    private static let writeQueueLimit = 64
    private static let opTimeout: TimeInterval = 10
    private static let scanTime: TimeInterval = 12
    private static let savedIdKey = "loraRadioId"
    private static let savedNameKey = "loraRadioName"

    private let log = Logger(subsystem: "my.rfhn.app.terralink", category: "lora")
    private let queue = DispatchQueue(label: "terralink.lora")
    private var central: CBCentralManager?

    // Touched on `queue` only.
    private var peripherals: [UUID: CBPeripheral] = [:]
    private var peripheral: CBPeripheral?
    private var toRadio: CBCharacteristic?
    private var fromRadio: CBCharacteristic?
    private var fromNum: CBCharacteristic?
    private var radioId: UInt32?
    /// Radio ids stay unique while the app runs.
    private var nextId: UInt32 = 1
    private var wanted: UUID?
    private var wantedName = ""
    private var writes: [Data] = []
    private var busy = false
    private var readPending = false
    private var timeout: DispatchWorkItem?

    private let countLock = NSLock()
    private var queued = 0

    /// Starts Bluetooth and reconnects the remembered radio, if any.
    func start() {
        queue.async { [self] in
            if let s = UserDefaults.standard.string(forKey: Self.savedIdKey), let id = UUID(uuidString: s) {
                wanted = id
                wantedName = UserDefaults.standard.string(forKey: Self.savedNameKey) ?? ""
            }
            if central == nil {
                central = CBCentralManager(delegate: self, queue: queue)
            } else {
                openWanted()
            }
        }
    }

    /// Disconnects (keeping the radio remembered): the node stops.
    func stop() {
        queue.sync {
            wanted = nil
            closeLink()
            if let p = peripheral { central?.cancelPeripheralConnection(p) }
            peripheral = nil
            stopScanLocked()
        }
        publish(.none)
    }

    func scan() {
        queue.async { [self] in
            guard let c = central, c.state == .poweredOn, !c.isScanning else { return }
            DispatchQueue.main.async { self.found = [] }
            c.scanForPeripherals(withServices: [Self.service])
            DispatchQueue.main.async { self.scanning = true }
            queue.asyncAfter(deadline: .now() + Self.scanTime) { [weak self] in self?.stopScanLocked() }
        }
    }

    func connect(_ f: Found) {
        UserDefaults.standard.set(f.id.uuidString, forKey: Self.savedIdKey)
        UserDefaults.standard.set(f.name, forKey: Self.savedNameKey)
        queue.async { [self] in
            stopScanLocked()
            if wanted == f.id, peripheral != nil { return }
            closeLink()
            if let p = peripheral { central?.cancelPeripheralConnection(p) }
            peripheral = nil
            wanted = f.id
            wantedName = f.name
            openWanted()
        }
    }

    /// Disconnects and forgets the radio.
    func forget() {
        UserDefaults.standard.removeObject(forKey: Self.savedIdKey)
        UserDefaults.standard.removeObject(forKey: Self.savedNameKey)
        queue.async { [self] in
            wanted = nil
            closeLink()
            if let p = peripheral { central?.cancelPeripheralConnection(p) }
            peripheral = nil
            publish(.none)
        }
    }

    // MARK: - Connection (queue)

    private func stopScanLocked() {
        if central?.isScanning == true { central?.stopScan() }
        DispatchQueue.main.async { self.scanning = false }
    }

    private func publish(_ phase: Phase, _ detail: String = "") {
        let name = wantedName
        DispatchQueue.main.async {
            self.phase = phase
            self.name = name
            self.detail = detail
        }
    }

    private func openWanted() {
        guard let id = wanted, let c = central else { return }
        guard c.state == .poweredOn else { return publish(.waiting, "Bluetooth is off") }
        guard let p = peripherals[id] ?? c.retrievePeripherals(withIdentifiers: [id]).first else {
            return publish(.none, "Radio not found: find it again")
        }
        peripherals[id] = p
        peripheral = p
        p.delegate = self
        publish(.connecting)
        // No timeout: CoreBluetooth connects whenever the radio comes into range.
        c.connect(p)
    }

    /// Forgets the connection's state and tells the core the radio is gone.
    private func closeLink() {
        timeout?.cancel()
        timeout = nil
        if let id = radioId { radioDetached(radioId: id) }
        radioId = nil
        toRadio = nil
        fromRadio = nil
        fromNum = nil
        writes.removeAll()
        busy = false
        readPending = false
        countLock.lock()
        queued = 0
        countLock.unlock()
    }

    private func lost() {
        closeLink()
        guard wanted != nil, let p = peripheral else { return publish(.none) }
        publish(.waiting, "Out of range: reconnecting when it is back")
        central?.connect(p)
    }

    // MARK: - Operation queue (queue)

    private func startTimeout() {
        timeout?.cancel()
        let item = DispatchWorkItem { [weak self] in
            guard let self = self, let p = self.peripheral else { return }
            self.log.warning("radio stopped answering; reconnecting")
            self.central?.cancelPeripheralConnection(p)
        }
        timeout = item
        queue.asyncAfter(deadline: .now() + Self.opTimeout, execute: item)
    }

    private func finishOp() {
        busy = false
        timeout?.cancel()
        timeout = nil
    }

    /// Reads FromRadio until empty first (the radio is waiting on us), then the next write.
    private func pump() {
        guard !busy, let p = peripheral, radioId != nil else { return }
        if readPending, let c = fromRadio {
            busy = true
            readPending = false
            p.readValue(for: c)
            startTimeout()
        } else if !writes.isEmpty, let c = toRadio {
            busy = true
            let data = writes.removeFirst()
            countLock.lock()
            queued = max(0, queued - 1)
            countLock.unlock()
            p.writeValue(data, for: c, type: .withResponse)
            startTimeout()
        }
    }

    // MARK: - RadioDelegate (core thread)

    func writeToRadio(radioId: UInt32, data: Data) -> Bool {
        countLock.lock()
        guard queued < Self.writeQueueLimit else {
            countLock.unlock()
            return false
        }
        queued += 1
        countLock.unlock()
        queue.async { [self] in
            guard self.radioId == radioId else {
                countLock.lock()
                queued = max(0, queued - 1)
                countLock.unlock()
                return
            }
            writes.append(data)
            pump()
        }
        return true
    }
}

extension LoraRadio: CBCentralManagerDelegate {
    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        switch central.state {
        case .poweredOn:
            if radioId == nil, peripheral == nil || peripheral?.state == .disconnected { openWanted() }
        case .poweredOff, .unauthorized, .unsupported:
            closeLink()
            if wanted != nil { publish(.waiting, "Bluetooth is off") }
        default:
            break
        }
    }

    func centralManager(_ central: CBCentralManager, didDiscover p: CBPeripheral,
                        advertisementData: [String: Any], rssi RSSI: NSNumber) {
        peripherals[p.identifier] = p
        let name = (advertisementData[CBAdvertisementDataLocalNameKey] as? String) ?? p.name ?? "Meshtastic radio"
        let f = Found(id: p.identifier, name: name, rssi: RSSI.intValue)
        DispatchQueue.main.async {
            self.found = (self.found.filter { $0.id != f.id } + [f]).sorted { $0.rssi > $1.rssi }
        }
    }

    func centralManager(_ central: CBCentralManager, didConnect p: CBPeripheral) {
        guard p == peripheral else { return }
        publish(.connecting, "Setting up")
        p.discoverServices([Self.service])
    }

    func centralManager(_ central: CBCentralManager, didFailToConnect p: CBPeripheral, error: Error?) {
        guard p == peripheral else { return }
        log.info("connect failed: \(error?.localizedDescription ?? "", privacy: .public)")
        queue.asyncAfter(deadline: .now() + 5) { [weak self] in
            guard let self = self, self.wanted != nil, self.peripheral == p else { return }
            self.lost()
        }
    }

    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral p: CBPeripheral, error: Error?) {
        guard p == peripheral else { return }
        log.info("radio disconnected")
        lost()
    }
}

extension LoraRadio: CBPeripheralDelegate {
    func peripheral(_ p: CBPeripheral, didDiscoverServices error: Error?) {
        guard let svc = p.services?.first(where: { $0.uuid == Self.service }) else {
            wanted = nil
            central?.cancelPeripheralConnection(p)
            return publish(.none, "This device isn't a Meshtastic radio")
        }
        p.discoverCharacteristics([Self.toRadioId, Self.fromRadioId, Self.fromNumId], for: svc)
    }

    func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        let chars = service.characteristics ?? []
        toRadio = chars.first { $0.uuid == Self.toRadioId }
        fromRadio = chars.first { $0.uuid == Self.fromRadioId }
        fromNum = chars.first { $0.uuid == Self.fromNumId }
        guard let num = fromNum, toRadio != nil, fromRadio != nil else {
            wanted = nil
            central?.cancelPeripheralConnection(p)
            return publish(.none, "This device isn't a Meshtastic radio")
        }
        p.setNotifyValue(true, for: num)
    }

    func peripheral(_ p: CBPeripheral, didUpdateNotificationStateFor c: CBCharacteristic, error: Error?) {
        guard c.uuid == Self.fromNumId, radioId == nil else { return }
        if let error = error {
            // Usually pairing was refused or the PIN was wrong.
            log.info("notify failed: \(error.localizedDescription, privacy: .public)")
            return publish(.connecting, "Pairing needed: enter the PIN shown on the radio (or 123456)")
        }
        let id = nextId
        nextId &+= 1
        radioId = id
        publish(.connected)
        log.info("radio connected as \(id)")
        // The core starts the configuration download.
        radioAttached(radioId: id, name: wantedName)
    }

    func peripheral(_ p: CBPeripheral, didWriteValueFor c: CBCharacteristic, error: Error?) {
        finishOp()
        // The radio answers in FromRadio.
        readPending = true
        pump()
    }

    func peripheral(_ p: CBPeripheral, didUpdateValueFor c: CBCharacteristic, error: Error?) {
        if c.uuid == Self.fromNumId {
            readPending = true
            return pump()
        }
        guard c.uuid == Self.fromRadioId else { return }
        finishOp()
        if error == nil, let value = c.value, !value.isEmpty, let id = radioId {
            radioData(radioId: id, data: value)
            // Keep reading until the radio has nothing more.
            readPending = true
        }
        pump()
    }
}
