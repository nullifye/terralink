import CoreBluetooth
import Foundation
import os

private let log = Logger(subsystem: "my.rfhn.app.terralink", category: "ble")

/// A link to a PC. Windows gives apps no L2CAP channels, so this Mac connects to the PC's GATT
/// service, writes to one characteristic and is answered on another. Each packet is confirmed
/// before the next one goes, and the core's `LinkPackets` notices if one is lost.
///
/// Everything runs on the Bluetooth queue, except `wake` and `end`, which hand over to it.
final class PcLink: NSObject, CBPeripheralDelegate, ByteLink {
    private static let service = CBUUID(string: linkServiceUuid())
    private static let write = CBUUID(string: linkWriteUuid())
    private static let answer = CBUUID(string: linkAnswerUuid())
    /// How long the PC gets to hear that the link is over.
    private static let goodbye: TimeInterval = 2

    /// The PC took the link. False: it isn't wanted any more.
    var onOpen: (() -> Bool)?
    /// The link is over, or never came to be.
    var onEnd: (() -> Void)?

    let queue = FrameQueue()
    private let peripheral: CBPeripheral
    private let ble: DispatchQueue
    private weak var owner: BleLinks?
    private let packets = LinkPackets()
    private var out: CBCharacteristic?
    private var maxPacket = 20
    /// Given by `BleLinks` once the link is open.
    private var id: UInt32?
    /// Packets to write, in order; the first is on its way while `writing`.
    private var waiting: [Data] = []
    private var writing = false
    private var opening = false
    private var closed = false
    private var gone = false
    private var ended = false

    init(_ peripheral: CBPeripheral, queue: DispatchQueue, owner: BleLinks) {
        self.peripheral = peripheral
        ble = queue
        self.owner = owner
    }

    func start() {
        peripheral.delegate = self
        // One packet each: a confirmed write may be longer, but then takes several.
        maxPacket = min(max(peripheral.maximumWriteValueLength(for: .withoutResponse), 20), 512)
        peripheral.discoverServices([Self.service, BeaconCodec.serviceUUID])
    }

    // MARK: ByteLink (any thread)

    func wake() { ble.async { self.pump() } }
    func end(notifyCore: Bool) { ble.async { self.close(notifyCore: notifyCore) } }

    // MARK: Opening

    func peripheral(_ p: CBPeripheral, didDiscoverServices error: Error?) {
        // Its own service stays while Quick Share pauses the PC's beacon; not every PC may have it.
        let found = p.services ?? []
        guard error == nil,
              let s = found.first(where: { $0.uuid == Self.service }) ?? found.first(where: { $0.uuid == BeaconCodec.serviceUUID })
        else { return fail("no link service", error) }
        p.discoverCharacteristics([Self.write, Self.answer], for: s)
    }

    func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        let found = service.characteristics ?? []
        guard let from = found.first(where: { $0.uuid == Self.answer }),
              let to = found.first(where: { $0.uuid == Self.write })
        else { return fail("no link characteristics", error) }
        out = to
        p.setNotifyValue(true, for: from)
    }

    func peripheral(_ p: CBPeripheral, didUpdateNotificationStateFor c: CBCharacteristic, error: Error?) {
        guard c.uuid == Self.answer, !closed, id == nil, !opening else { return }
        guard error == nil, c.isNotifying else { return fail("can't listen to the PC", error) }
        opening = true
        waiting = [packets.opening(maxPacket: UInt32(maxPacket))]
        pump()
    }

    private func fail(_ why: String, _ error: Error?) {
        log.info("PC link: \(why, privacy: .public) \(error?.localizedDescription ?? "", privacy: .public)")
        close(notifyCore: true)
    }

    // MARK: Sending

    private func pump() {
        guard !writing, !gone, let out else { return }
        if waiting.isEmpty, id != nil, let data = queue.next(room: maxPacket - 1) {
            waiting = packets.cut(data: data, maxPacket: UInt32(maxPacket))
        }
        guard let packet = waiting.first else { return }
        writing = true
        peripheral.writeValue(packet, for: out, type: .withResponse)
    }

    func peripheral(_ p: CBPeripheral, didWriteValueFor c: CBCharacteristic, error: Error?) {
        guard writing else { return }
        writing = false
        if !waiting.isEmpty { waiting.removeFirst() }
        if closed {
            // The goodbye is out, or comes next.
            if waiting.isEmpty { finish() } else { pump() }
            return
        }
        if let error { return fail("not sent", error) }
        if opening {
            opening = false
            guard let owner, onOpen?() == true else { return close(notifyCore: false) }
            log.info("PC link open, packets of \(self.maxPacket)")
            id = owner.register(self)
        }
        pump()
    }

    // MARK: Receiving

    func peripheral(_ p: CBPeripheral, didUpdateValueFor c: CBCharacteristic, error: Error?) {
        guard c.uuid == Self.answer, !closed, let value = c.value else { return }
        switch packets.read(packet: value) {
        case let .data(bytes):
            if let id { linkData(linkId: id, data: bytes) }
        case .open:
            break
        case .close:
            log.info("PC link: the PC closed it")
            gone = true
            close(notifyCore: true)
        case .broken:
            log.error("PC link: a packet went missing")
            close(notifyCore: true)
        }
    }

    func peripheral(_ p: CBPeripheral, didModifyServices invalidated: [CBService]) {
        // Quick Share's service comes and goes on the same PC; only ours matters.
        guard let ours = out?.service, invalidated.contains(where: { $0.uuid == ours.uuid }) else { return }
        gone = true
        fail("the PC took its service away", nil)
    }

    // MARK: Closing

    /// The connection is gone.
    func disconnected() {
        gone = true
        if closed { finish() } else { close(notifyCore: true) }
    }

    /// Tells the PC first: while another app has its own connection to the same PC, the PC
    /// wouldn't notice that this link ended.
    private func close(notifyCore: Bool) {
        if closed { return }
        closed = true
        queue.close()
        if let id {
            owner?.forget(id)
            if notifyCore { linkClosed(linkId: id) }
        }
        guard !gone, id != nil else { return finish() }
        // What is being written stays first in line.
        waiting = (writing ? Array(waiting.prefix(1)) : []) + [packets.closing()]
        pump()
        ble.asyncAfter(deadline: .now() + Self.goodbye) { self.finish() }
    }

    private func finish() {
        if ended { return }
        ended = true
        gone = true
        onEnd?()
        onEnd = nil
        onOpen = nil
    }
}
