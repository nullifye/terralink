import dnssd
import Foundation

/// Finds Quick Share devices on the network, and announces this Mac as one, through the system's
/// Bonjour. Uses the C interface because it keeps reporting a device's details: they change when
/// the device scans our QR code.
@MainActor
final class QuickShareBonjour {
    struct Service: Equatable {
        let name: String
        var txt: String
        /// "host:port"
        var address: String
    }

    var onChange: (([Service]) -> Void)?
    private let type = quickShareServiceType()
    private nonisolated static let txtKey = "n"

    // MARK: - Announcing

    private var registration: DNSServiceRef?

    func announce(_ a: QuickShareAnnouncement) {
        withdraw()
        let entry = Array("\(Self.txtKey)=\(a.txt)".utf8)
        guard entry.count <= 255 else { return }
        let txt = [UInt8(entry.count)] + entry
        var ref: DNSServiceRef?
        let error = DNSServiceRegister(
            &ref, 0, 0, a.serviceName, type, nil, nil, a.port.bigEndian, UInt16(txt.count), txt, nil, nil
        )
        registration = start(ref, error)
    }

    func withdraw() {
        if let r = registration { DNSServiceRefDeallocate(r) }
        registration = nil
    }

    // MARK: - Finding

    private var browser: DNSServiceRef?
    private var found: [String: Entry] = [:]

    /// One service being watched. The system can see it on several networks.
    private final class Entry {
        weak var owner: QuickShareBonjour?
        var interfaces: Set<UInt32> = []
        var resolver: DNSServiceRef?
        var service: Service?
    }

    func browse() {
        guard browser == nil else { return }
        var ref: DNSServiceRef?
        let error = DNSServiceBrowse(&ref, 0, 0, type, nil, { _, flags, interface, error, name, type, domain, context in
            guard error == kDNSServiceErr_NoError, let context, let name, let type, let domain else { return }
            let me = Unmanaged<QuickShareBonjour>.fromOpaque(context).takeUnretainedValue()
            let added = flags & UInt32(kDNSServiceFlagsAdd) != 0
            let (n, t, d) = (String(cString: name), String(cString: type), String(cString: domain))
            DispatchQueue.main.async { me.changed(n, type: t, domain: d, interface: interface, added: added) }
        }, Unmanaged.passUnretained(self).toOpaque())
        browser = start(ref, error)
    }

    func stopBrowsing() {
        if let b = browser { DNSServiceRefDeallocate(b) }
        browser = nil
        found.values.forEach(stopResolving)
        found = [:]
    }

    private func changed(_ name: String, type: String, domain: String, interface: UInt32, added: Bool) {
        guard browser != nil else { return }
        if !added {
            guard let e = found[name] else { return }
            e.interfaces.remove(interface)
            if e.interfaces.isEmpty {
                stopResolving(e)
                found[name] = nil
                report()
            }
            return
        }
        if let e = found[name] {
            e.interfaces.insert(interface)
            return
        }
        let e = Entry()
        e.owner = self
        e.interfaces = [interface]
        found[name] = e
        var ref: DNSServiceRef?
        // Left running on purpose: it reports again whenever the details change.
        let error = DNSServiceResolve(&ref, 0, 0, name, type, domain, { _, _, _, error, _, host, port, length, txt, context in
            guard error == kDNSServiceErr_NoError, let context, let host, let txt else { return }
            let e = Unmanaged<Entry>.fromOpaque(context).takeUnretainedValue()
            var count: UInt8 = 0
            guard let value = TXTRecordGetValuePtr(length, txt, QuickShareBonjour.txtKey, &count) else { return }
            let text = String(decoding: UnsafeRawBufferPointer(start: value, count: Int(count)), as: UTF8.self)
            var target = String(cString: host)
            if target.hasSuffix(".") { target.removeLast() }
            let address = "\(target):\(UInt16(bigEndian: port))"
            DispatchQueue.main.async { e.owner?.resolved(e, txt: text, address: address) }
        }, Unmanaged.passUnretained(e).toOpaque())
        e.resolver = start(ref, error)
    }

    private func resolved(_ e: Entry, txt: String, address: String) {
        guard let name = found.first(where: { $0.value === e })?.key else { return }
        let s = Service(name: name, txt: txt, address: address)
        guard s != e.service else { return }
        e.service = s
        report()
    }

    private func report() {
        onChange?(found.values.compactMap(\.service).sorted { $0.name < $1.name })
    }

    private func stopResolving(_ e: Entry) {
        if let r = e.resolver { DNSServiceRefDeallocate(r) }
        e.resolver = nil
    }

    /// Answers arrive on the main queue, so none can come after a deallocation there.
    private func start(_ ref: DNSServiceRef?, _ error: DNSServiceErrorType) -> DNSServiceRef? {
        guard error == kDNSServiceErr_NoError, let ref else { return nil }
        guard DNSServiceSetDispatchQueue(ref, .main) == kDNSServiceErr_NoError else {
            DNSServiceRefDeallocate(ref)
            return nil
        }
        return ref
    }
}
