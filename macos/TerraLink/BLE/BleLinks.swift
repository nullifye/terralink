import CoreBluetooth
import Foundation

/// Bluetooth-only messaging: byte pipes over BLE L2CAP channels that carry the core's frames
/// when no IP path reaches a peer. The core frames, identifies, encrypts and routes; this class
/// only moves bytes. Channel streams run on one dedicated run-loop thread.
final class BleLinks: LinkDelegate {
    /// Frames queued per link before more are dropped (the outbox retries messages).
    private static let writeQueueLimit = 64
    private static let readBuffer = 4096

    private let lock = NSLock()
    private var links: [UInt32: Link] = [:]
    /// Link ids stay unique while the app runs, across radio restarts.
    private var nextId: UInt32 = 1
    private let thread: Thread
    private let runLoop: CFRunLoop

    private final class LoopBox: @unchecked Sendable { var loop: CFRunLoop? }

    init() {
        let box = LoopBox()
        let started = DispatchSemaphore(value: 0)
        thread = Thread {
            box.loop = CFRunLoopGetCurrent()
            // A port keeps the run loop alive while no stream is scheduled.
            RunLoop.current.add(NSMachPort(), forMode: .default)
            started.signal()
            while true { RunLoop.current.run(mode: .default, before: .distantFuture) }
        }
        thread.name = "terralink.l2cap"
        thread.qualityOfService = .utility
        thread.start()
        started.wait()
        runLoop = box.loop!
    }

    /// Runs `block` on the stream thread.
    private func perform(_ block: @escaping () -> Void) {
        CFRunLoopPerformBlock(runLoop, CFRunLoopMode.defaultMode.rawValue, block)
        CFRunLoopWakeUp(runLoop)
    }

    var count: Int {
        lock.lock(); defer { lock.unlock() }
        return links.count
    }

    /// Hands an open channel to the core. The channel object must stay referenced: the link keeps it.
    func register(_ channel: CBL2CAPChannel, outgoing: Bool, onClose: (() -> Void)? = nil) {
        lock.lock()
        let id = nextId
        nextId &+= 1
        let link = Link(id: id, channel: channel, owner: self, onClose: onClose)
        links[id] = link
        lock.unlock()
        // The core must know the link before any bytes arrive from it.
        linkOpened(linkId: id, outgoing: outgoing)
        perform { link.open() }
    }

    fileprivate func forget(_ id: UInt32) {
        lock.lock()
        links[id] = nil
        lock.unlock()
    }

    private func link(_ id: UInt32) -> Link? {
        lock.lock(); defer { lock.unlock() }
        return links[id]
    }

    func closeAll() {
        lock.lock()
        let all = Array(links.values)
        lock.unlock()
        all.forEach { l in perform { l.close(notifyCore: true) } }
    }

    // MARK: LinkDelegate (core thread)

    func sendFrame(linkId: UInt32, data: Data) -> Bool {
        guard let l = link(linkId), l.enqueue(data) else { return false }
        perform { l.drain() }
        return true
    }

    func closeLink(linkId: UInt32) {
        guard let l = link(linkId) else { return }
        perform { l.close(notifyCore: false) }
    }

    // MARK: -

    fileprivate final class Link: NSObject, StreamDelegate {
        let id: UInt32
        let channel: CBL2CAPChannel
        weak var owner: BleLinks?
        let onClose: (() -> Void)?
        private let queueLock = NSLock()
        private var queue: [Data] = []
        /// Bytes of `queue[0]` already written.
        private var offset = 0
        private var closed = false

        init(id: UInt32, channel: CBL2CAPChannel, owner: BleLinks, onClose: (() -> Void)?) {
            self.id = id
            self.channel = channel
            self.owner = owner
            self.onClose = onClose
        }

        /// Stream thread.
        func open() {
            guard !closed, let input = channel.inputStream, let output = channel.outputStream else {
                close(notifyCore: true)
                return
            }
            for s in [input as Stream, output as Stream] {
                s.delegate = self
                s.schedule(in: .current, forMode: .default)
                s.open()
            }
        }

        func enqueue(_ data: Data) -> Bool {
            queueLock.lock(); defer { queueLock.unlock() }
            if closed || queue.count >= BleLinks.writeQueueLimit { return false }
            queue.append(data)
            return true
        }

        /// Stream thread: writes queued frames while the channel has room.
        func drain() {
            guard !closed, let out = channel.outputStream else { return }
            while out.hasSpaceAvailable {
                queueLock.lock()
                guard let head = queue.first else { queueLock.unlock(); return }
                queueLock.unlock()
                let n = head.withUnsafeBytes { raw -> Int in
                    let base = raw.bindMemory(to: UInt8.self).baseAddress!
                    return out.write(base + offset, maxLength: head.count - offset)
                }
                if n < 0 { close(notifyCore: true); return }
                if n == 0 { return }
                offset += n
                if offset >= head.count {
                    queueLock.lock()
                    if !queue.isEmpty { queue.removeFirst() }
                    queueLock.unlock()
                    offset = 0
                }
            }
        }

        func stream(_ s: Stream, handle event: Stream.Event) {
            switch event {
            case .hasBytesAvailable:
                guard let input = s as? InputStream else { return }
                var buf = [UInt8](repeating: 0, count: BleLinks.readBuffer)
                while input.hasBytesAvailable {
                    let n = input.read(&buf, maxLength: buf.count)
                    if n < 0 { close(notifyCore: true); return }
                    if n == 0 { break }
                    linkData(linkId: id, data: Data(buf[0..<n]))
                }
            case .hasSpaceAvailable:
                drain()
            case .endEncountered, .errorOccurred:
                close(notifyCore: true)
            default:
                break
            }
        }

        /// Stream thread.
        func close(notifyCore: Bool) {
            queueLock.lock()
            if closed { queueLock.unlock(); return }
            closed = true
            queue.removeAll()
            queueLock.unlock()
            for s in [channel.inputStream as Stream?, channel.outputStream as Stream?].compactMap({ $0 }) {
                s.delegate = nil
                s.close()
                s.remove(from: .current, forMode: .default)
            }
            owner?.forget(id)
            if notifyCore { linkClosed(linkId: id) }
            onClose?()
        }
    }
}
