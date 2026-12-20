import CoreBluetooth
import Foundation

/// What waits to go out on a link. Filled by the core's threads, emptied by the link's.
final class FrameQueue {
    /// Frames queued per link before more are dropped (the outbox retries messages).
    private static let frameLimit = 64
    /// Voice frames queued per link; older ones are dropped, so delay stays about 60 ms.
    private static let voiceLimit = 3

    private let lock = NSLock()
    private var frames: [Data] = []
    private var voice: [Data] = []
    private var closed = false

    func add(_ data: Data) -> Bool {
        lock.lock(); defer { lock.unlock() }
        if closed || frames.count >= Self.frameLimit { return false }
        frames.append(data)
        return true
    }

    /// Queues a voice frame; false when it pushed out an older one (the link is too slow).
    func addVoice(_ data: Data) -> Bool {
        lock.lock(); defer { lock.unlock() }
        if closed { return false }
        let full = voice.count >= Self.voiceLimit
        if full { voice.removeFirst() }
        voice.append(data)
        return !full
    }

    /// The next frame to write, voice first, with as many of its kind as fit in `room` bytes.
    func next(room: Int = 0) -> Data? {
        lock.lock(); defer { lock.unlock() }
        func take(_ from: inout [Data]) -> Data? {
            guard !from.isEmpty else { return nil }
            var out = from.removeFirst()
            while let f = from.first, out.count + f.count <= room {
                out.append(f)
                from.removeFirst()
            }
            return out
        }
        return take(&voice) ?? take(&frames)
    }

    func close() {
        lock.lock(); defer { lock.unlock() }
        closed = true
        frames.removeAll()
        voice.removeAll()
    }
}

/// A link of either kind, as `BleLinks` sees it. Both calls return at once.
protocol ByteLink: AnyObject {
    var queue: FrameQueue { get }
    /// Something was queued.
    func wake()
    func end(notifyCore: Bool)
}

/// Bluetooth-only messaging: byte pipes over BLE L2CAP channels that carry the core's frames
/// when no IP path reaches a peer. The core frames, identifies, encrypts and routes; this class
/// only moves bytes. Channel streams run on one dedicated run-loop thread.
///
/// Calls ride the same links: voice frames have their own short queue, written ahead of other
/// frames, and the stream thread runs at a higher priority while a call uses a link.
///
/// Windows opens no L2CAP channels, so links to PCs go through GATT instead: see `PcLink`.
final class BleLinks: LinkDelegate {
    /// A call starts (true) or stops using an incoming link's channel: the beacon asks the
    /// central for low latency. Called on the core's thread.
    var onRealtime: ((CBL2CAPChannel, Bool) -> Void)?
    /// Links a call uses now.
    private var realtimeLinks = Set<UInt32>()
    private static let readBuffer = 4096

    private let lock = NSLock()
    private var links: [UInt32: ByteLink] = [:]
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
        let link = Link(id: id, channel: channel, outgoing: outgoing, owner: self, onClose: onClose)
        links[id] = link
        lock.unlock()
        // The core must know the link before any bytes arrive from it.
        linkOpened(linkId: id, outgoing: outgoing)
        perform { link.open() }
    }

    /// Hands an open link to a PC to the core. Returns its id.
    func register(_ link: PcLink) -> UInt32 {
        lock.lock()
        let id = nextId
        nextId &+= 1
        links[id] = link
        lock.unlock()
        linkOpened(linkId: id, outgoing: true)
        return id
    }

    func forget(_ id: UInt32) {
        lock.lock()
        links[id] = nil
        realtimeLinks.remove(id)
        lock.unlock()
    }

    private func link(_ id: UInt32) -> ByteLink? {
        lock.lock(); defer { lock.unlock() }
        return links[id]
    }

    func closeAll() {
        lock.lock()
        let all = Array(links.values)
        lock.unlock()
        all.forEach { $0.end(notifyCore: true) }
    }

    // MARK: LinkDelegate (core thread)

    func sendFrame(linkId: UInt32, data: Data) -> Bool {
        guard let l = link(linkId), l.queue.add(data) else { return false }
        l.wake()
        return true
    }

    func sendVoice(linkId: UInt32, data: Data) -> Bool {
        guard let l = link(linkId) else { return false }
        let kept = l.queue.addVoice(data)
        l.wake()
        return kept
    }

    func linkRealtime(linkId: UInt32, realtime: Bool) {
        lock.lock()
        let l = links[linkId]
        if realtime, l != nil { realtimeLinks.insert(linkId) } else { realtimeLinks.remove(linkId) }
        let any = !realtimeLinks.isEmpty
        lock.unlock()
        perform {
            _ = pthread_set_qos_class_self_np(any ? QOS_CLASS_USER_INITIATED : QOS_CLASS_UTILITY, 0)
        }
        if let l = l as? Link, !l.outgoing { onRealtime?(l.channel, realtime) }
    }

    func closeLink(linkId: UInt32) {
        guard let l = link(linkId) else { return }
        l.end(notifyCore: false)
    }

    // MARK: -

    fileprivate final class Link: NSObject, StreamDelegate, ByteLink {
        let id: UInt32
        let channel: CBL2CAPChannel
        let outgoing: Bool
        weak var owner: BleLinks?
        let onClose: (() -> Void)?
        let queue = FrameQueue()
        /// The frame being written (stream thread), and how many of its bytes are out.
        private var current: Data?
        private var offset = 0
        private var closed = false

        init(id: UInt32, channel: CBL2CAPChannel, outgoing: Bool, owner: BleLinks, onClose: (() -> Void)?) {
            self.id = id
            self.channel = channel
            self.outgoing = outgoing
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

        func wake() { owner?.perform { self.drain() } }
        func end(notifyCore: Bool) { owner?.perform { self.close(notifyCore: notifyCore) } }

        /// Stream thread: writes queued frames, each whole, while the channel has room.
        func drain() {
            guard !closed, let out = channel.outputStream else { return }
            while out.hasSpaceAvailable {
                if current == nil {
                    current = queue.next()
                    offset = 0
                }
                guard let head = current else { return }
                let n = head.withUnsafeBytes { raw -> Int in
                    let base = raw.bindMemory(to: UInt8.self).baseAddress!
                    return out.write(base + offset, maxLength: head.count - offset)
                }
                if n < 0 { close(notifyCore: true); return }
                if n == 0 { return }
                offset += n
                if offset >= head.count {
                    current = nil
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
            if closed { return }
            closed = true
            queue.close()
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
