import SwiftUI

/// Places peers for the sonar map: rings by hop count (1, 2, 3+) with this Mac in the middle,
/// and each peer on a line to the node before it on its route (`routeParent`). Every subtree
/// gets a slice of the circle proportional to its number of leaves, so branches don't cross.
/// Same rules as the Android `MeshLayout`.
enum MeshLayout {
    /// Rings drawn even when the mesh is shallower, and the most the core routes over.
    static let minRings = 3
    static let maxRings = 5

    /// Rings needed for these nodes (one per hop count).
    static func rings(_ nodes: [Node]) -> Int {
        min(max(nodes.map(\.ring).max() ?? 0, minRings), maxRings)
    }

    /// Radius of `ring` (1-based) as a fraction of the outer ring. Deeper meshes start closer
    /// to the middle so their rings stay wider apart than a node.
    static func ringFraction(_ ring: Int, of rings: Int) -> CGFloat {
        let inner: CGFloat = rings <= minRings ? 0.44 : 0.34
        return inner + (1 - inner) * CGFloat(ring - 1) / CGFloat(max(rings - 1, 1))
    }
    /// A peer's own children spread over at most this many degrees around it.
    private static let maxChildSector = 150.0

    /// `parentId` nil = drawn from this device; `angle` in degrees, 0 = east, clockwise.
    struct Node {
        let peer: PeerInfo
        let parentId: String?
        let ring: Int
        let angle: Double
    }

    static func layout(_ peers: [PeerInfo]) -> [Node] {
        let byId = Dictionary(peers.map { ($0.peerId, $0) }, uniquingKeysWith: { a, _ in a })
        // Trust the parent only while it is a closer peer we can see: no cycles, no dangling lines.
        func parentOf(_ p: PeerInfo) -> String? {
            guard !p.routeParent.isEmpty, let q = byId[p.routeParent], q.hopCount < p.hopCount else { return nil }
            return p.routeParent
        }
        var kids: [String?: [PeerInfo]] = [:]
        for p in peers { kids[parentOf(p), default: []].append(p) }
        for k in kids.keys {
            kids[k]?.sort { ($0.displayName.lowercased(), $0.peerId) < ($1.displayName.lowercased(), $1.peerId) }
        }
        var leaves: [String: Int] = [:]
        func weight(_ p: PeerInfo) -> Int {
            if let w = leaves[p.peerId] { return w }
            let w = max(1, (kids[p.peerId] ?? []).reduce(0) { $0 + weight($1) })
            leaves[p.peerId] = w
            return w
        }

        var out: [Node] = []
        func place(_ parent: String?, center: Double, sector: Double) {
            guard let list = kids[parent] else { return }
            let total = Double(list.reduce(0) { $0 + weight($1) })
            var start = center - sector / 2
            for p in list {
                let span = sector * Double(weight(p)) / total
                let angle = start + span / 2
                out.append(Node(peer: p, parentId: parent, ring: min(max(Int(p.hopCount), 1), maxRings), angle: angle))
                place(p.peerId, center: angle, sector: min(span, maxChildSector))
                start += span
            }
        }
        let roots = kids[String?.none] ?? []
        // Full circle around this device, with the first direct peer on the left, so chains
        // tend to run sideways where labels have room.
        let firstSpan = roots.first.map { 360 * Double(weight($0)) / Double(roots.reduce(0) { $0 + weight($1) }) } ?? 0
        place(nil, center: 360 - firstSpan / 2, sector: 360)
        return out
    }

    /// "Clinic base" → "CB", "Aisyah" → "A".
    static func initials(_ name: String) -> String {
        let s = name.split(whereSeparator: \.isWhitespace).prefix(2).compactMap { $0.first.map { String($0).uppercased() } }.joined()
        return s.isEmpty ? "?" : s
    }

    static func subtitle(_ p: PeerInfo) -> String {
        guard PeerTelemetry.isDirect(p) else { return "\(p.hopCount) hops" + (p.slowRoute ? " · via LoRa" : "") }
        let kind = PeerTelemetry.isBluetooth(p) ? "Bluetooth" : PeerTelemetry.isLora(p) ? "LoRa" : "Direct"
        return [kind, PeerTelemetry.shortDistance(p)].compactMap { $0 }.joined(separator: " · ")
    }

    static func color(_ p: PeerInfo) -> Color {
        if PeerTelemetry.isBluetooth(p) { return PeerTelemetry.bluetoothColor }
        if PeerTelemetry.isLora(p) || p.slowRoute { return PeerTelemetry.loraColor }
        return PeerTelemetry.isDirect(p) ? .green : .orange
    }
}

/// Where everything sits for one view size.
private struct MeshGeometry {
    let center: CGPoint
    let outer: CGFloat
    let rings: Int
    let points: [String: CGPoint]
    /// Label width per peer: narrower only where another node is close.
    let labelWidths: [String: CGFloat]
    /// Peers above or below the middle, whose label goes beside the node: a label underneath
    /// would sit on the next node of a vertical chain.
    let labelBeside: Set<String>

    static let nodeRadius: CGFloat = 20
    static let selfRadius: CGFloat = 25

    init(size: CGSize, nodes: [MeshLayout.Node]) {
        center = CGPoint(x: size.width / 2, y: size.height / 2)
        // Leave room for the two label lines under nodes on the outer ring.
        let o = max(60, min(size.width, size.height) / 2 - Self.nodeRadius - 36)
        outer = min(o, 340)
        rings = MeshLayout.rings(nodes)
        var pts: [String: CGPoint] = [:]
        var beside = Set<String>()
        for n in nodes {
            let a = CGFloat(n.angle * .pi / 180)
            if abs(sin(a)) > 0.6 { beside.insert(n.peer.peerId) }
            let r = outer * MeshLayout.ringFraction(n.ring, of: rings)
            pts[n.peer.peerId] = CGPoint(x: center.x + cos(a) * r, y: center.y + sin(a) * r)
        }
        points = pts
        labelBeside = beside
        let all = Array(pts.values) + [center]
        var widths: [String: CGFloat] = [:]
        for (id, p) in pts {
            let nearest = all.filter { $0 != p }.map { hypot($0.x - p.x, $0.y - p.y) }.min() ?? .infinity
            widths[id] = min(max(nearest - 8, 48), 116)
        }
        labelWidths = widths
    }
}

/// Sonar-style map of the mesh, shown in the detail pane when no chat is open.
struct MeshMapView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// Seconds per sweep.
    private static let period = 4.0
    static let background = Color(nsColor: .windowBackgroundColor)

    var body: some View {
        let peers = model.sortedPeers
        let nodes = MeshLayout.layout(peers)
        VStack(alignment: .leading, spacing: 0) {
            header(peers)
            GeometryReader { geo in
                let g = MeshGeometry(size: geo.size, nodes: nodes)
                ZStack {
                    if reduceMotion {
                        MeshBackdrop(g: g, nodes: nodes, sweep: nil)
                    } else {
                        TimelineView(.animation(minimumInterval: 1.0 / 30)) { ctx in
                            let t = ctx.date.timeIntervalSinceReferenceDate
                            MeshBackdrop(g: g, nodes: nodes, sweep: t.truncatingRemainder(dividingBy: Self.period) / Self.period * 360)
                        }
                    }
                    selfNode.position(g.center)
                    if nodes.isEmpty {
                        Text("Looking for peers…")
                            .foregroundColor(.secondary)
                            .position(x: g.center.x, y: g.center.y + MeshGeometry.selfRadius + 22)
                    }
                    // Labels first, so a crowded label never covers a node.
                    ForEach(nodes, id: \.peer.peerId) { n in
                        let p = g.points[n.peer.peerId] ?? g.center
                        let beside = g.labelBeside.contains(n.peer.peerId)
                        let gap = MeshGeometry.nodeRadius + 4
                        MeshPeerLabel(peer: n.peer, width: beside ? 116 : g.labelWidths[n.peer.peerId] ?? 116, beside: beside)
                            .position(x: beside ? p.x + gap : p.x, y: beside ? p.y : p.y + gap)
                    }
                    ForEach(nodes, id: \.peer.peerId) { n in
                        MeshPeerNode(peer: n.peer, unread: model.unread[n.peer.peerId] ?? 0) {
                            model.selection = .peer(n.peer.peerId)
                        }
                        .position(g.points[n.peer.peerId] ?? g.center)
                    }
                }
            }
            legend
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Self.background)
    }

    private func header(_ peers: [PeerInfo]) -> some View {
        let direct = peers.filter(PeerTelemetry.isDirect).count
        let summary = peers.isEmpty
            ? "No peers in range yet"
            : "\(peers.count) reachable \(peers.count == 1 ? "peer" : "peers") · \(direct) direct"
        return VStack(alignment: .leading, spacing: 2) {
            Text("Mesh Map").font(.title2.weight(.bold))
            Text(summary).foregroundColor(.secondary)
        }
        .padding(.horizontal, 20)
        .padding(.top, 16)
    }

    private var selfNode: some View {
        let r = MeshGeometry.selfRadius
        return Circle()
            .fill(Color(nsColor: .controlBackgroundColor))
            .overlay(Circle().stroke(Color.accentColor, lineWidth: 2.5))
            .overlay(Text("You").font(.system(size: 13, weight: .bold)).foregroundColor(.accentColor))
            .frame(width: r * 2, height: r * 2)
            .help(model.identity?.displayName ?? "This Mac")
    }

    private var legend: some View {
        HStack(spacing: 16) {
            legendDot(.green, "Direct")
            if model.sortedPeers.contains(where: PeerTelemetry.isBluetooth) {
                legendDot(PeerTelemetry.bluetoothColor, "Bluetooth")
            }
            if model.sortedPeers.contains(where: { $0.slowRoute }) {
                legendDot(PeerTelemetry.loraColor, "LoRa")
            }
            legendDot(.orange, "Via relay")
            HStack(spacing: 6) {
                Path { p in
                    p.move(to: CGPoint(x: 0, y: 5))
                    p.addLine(to: CGPoint(x: 22, y: 5))
                }
                .stroke(Color.accentColor.opacity(0.6), style: StrokeStyle(lineWidth: 2, lineCap: .round, dash: [3, 4]))
                .frame(width: 22, height: 10)
                Text("Route messages take")
            }
            Spacer()
            Text("Click a peer to chat").foregroundColor(.secondary)
        }
        .font(.caption)
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
    }

    private func legendDot(_ color: Color, _ label: String) -> some View {
        HStack(spacing: 6) {
            Circle().stroke(color, lineWidth: 2).frame(width: 10, height: 10)
            Text(label)
        }
    }
}

/// Rings, sweep, route lines and ping rings: everything that isn't clickable.
private struct MeshBackdrop: View {
    let g: MeshGeometry
    let nodes: [MeshLayout.Node]
    /// Sweep angle in degrees; nil when motion is reduced.
    let sweep: Double?

    var body: some View {
        Canvas { ctx, _ in
            let c = g.center
            // Hop rings, labelled at the upper right.
            for ring in 1...g.rings {
                let r = g.outer * MeshLayout.ringFraction(ring, of: g.rings)
                ctx.stroke(Path(ellipseIn: CGRect(x: c.x - r, y: c.y - r, width: r * 2, height: r * 2)),
                           with: .color(Color(nsColor: .separatorColor)), lineWidth: 1)
                let a: CGFloat = -38 * .pi / 180
                let label = ring == 1 ? "1 hop" : "\(ring) hops"
                ctx.draw(Text(label).font(.system(size: 10)).foregroundColor(.secondary),
                         at: CGPoint(x: c.x + cos(a) * r + 4, y: c.y + sin(a) * r - 4), anchor: .bottomLeading)
            }

            // Sonar sweep: a fading wedge behind a bright leading edge.
            if let s = sweep {
                let disc = Path(ellipseIn: CGRect(x: c.x - g.outer, y: c.y - g.outer, width: g.outer * 2, height: g.outer * 2))
                let gradient = Gradient(stops: [
                    .init(color: .clear, location: 0),
                    .init(color: .clear, location: 0.82),
                    .init(color: Color.accentColor.opacity(0.16), location: 1),
                ])
                ctx.fill(disc, with: .conicGradient(gradient, center: c, angle: .degrees(s)))
                let a = CGFloat(s * .pi / 180)
                var edge = Path()
                edge.move(to: c)
                edge.addLine(to: CGPoint(x: c.x + cos(a) * g.outer, y: c.y + sin(a) * g.outer))
                ctx.stroke(edge, with: .color(Color.accentColor.opacity(0.45)), lineWidth: 1.5)
            }

            // Routes: a dotted line from each peer to the node before it.
            // Bluetooth links to this device in indigo; the hop where a route crosses LoRa in amber.
            var routes = Path()
            var bluetooth = Path()
            var lora = Path()
            let slow = Dictionary(nodes.map { ($0.peer.peerId, $0.peer.slowRoute) }, uniquingKeysWith: { a, _ in a })
            for n in nodes {
                guard let to = g.points[n.peer.peerId] else { continue }
                let from = n.parentId.flatMap { g.points[$0] } ?? c
                if PeerTelemetry.isBluetooth(n.peer) {
                    bluetooth.move(to: c)
                    bluetooth.addLine(to: to)
                } else if PeerTelemetry.isLora(n.peer) || (n.peer.slowRoute && n.parentId.flatMap { slow[$0] } == false) {
                    lora.move(to: from)
                    lora.addLine(to: to)
                } else {
                    routes.move(to: from)
                    routes.addLine(to: to)
                }
            }
            let dashed = StrokeStyle(lineWidth: 2, lineCap: .round, dash: [4, 5])
            ctx.stroke(routes, with: .color(Color.accentColor.opacity(0.55)), style: dashed)
            ctx.stroke(bluetooth, with: .color(PeerTelemetry.bluetoothColor.opacity(0.8)), style: dashed)
            ctx.stroke(lora, with: .color(PeerTelemetry.loraColor.opacity(0.85)), style: dashed)

            // A ping ring that spreads out as the sweep passes each peer.
            if let s = sweep {
                for n in nodes {
                    guard let p = g.points[n.peer.peerId] else { continue }
                    let turn: Double = (s - n.angle).truncatingRemainder(dividingBy: 360) + 360
                    let since: Double = turn.truncatingRemainder(dividingBy: 360) / 360
                    let k: Double = pow(1 - since, 3)
                    guard k > 0.02 else { continue }
                    let r: CGFloat = MeshGeometry.nodeRadius + 3 + 14 * CGFloat(1 - k)
                    ctx.stroke(Path(ellipseIn: CGRect(x: p.x - r, y: p.y - r, width: r * 2, height: r * 2)),
                               with: .color(MeshLayout.color(n.peer).opacity(0.55 * k)), lineWidth: 2)
                }
            }
        }
    }
}

/// One peer: a ringed circle with initials, its name and route underneath.
private struct MeshPeerNode: View {
    let peer: PeerInfo
    let unread: Int
    let open: () -> Void

    var body: some View {
        let r = MeshGeometry.nodeRadius
        let sub = MeshLayout.subtitle(peer)
        Button(action: open) {
            Circle()
                .fill(Color(nsColor: .controlBackgroundColor))
                .overlay(Circle().stroke(MeshLayout.color(peer), lineWidth: 2.5))
                .overlay(Text(MeshLayout.initials(peer.displayName)).font(.system(size: 15, weight: .bold)))
                .frame(width: r * 2, height: r * 2)
                .overlay(alignment: .topTrailing) {
                    UnreadBadge(count: unread, color: .red).offset(x: 8, y: -4)
                }
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .help("\(peer.displayName) · \(sub). Click to chat.")
        .contextMenu { PeerTrustMenu(peerId: peer.peerId) }
        .accessibilityLabel("\(peer.displayName), \(sub)")
    }
}

/// Name and route under a peer. The text gets a halo in the background colour, as on a map,
/// so route lines and the sweep don't run through it.
private struct MeshPeerLabel: View {
    let peer: PeerInfo
    let width: CGFloat
    let beside: Bool

    var body: some View {
        // A 1-pt anchor next to the node; the label hangs below it, or starts to its right.
        Color.clear
            .frame(width: 1, height: 1)
            .overlay(alignment: beside ? .leading : .top) {
                VStack(alignment: beside ? .leading : .center, spacing: 1) {
                    Text(peer.displayName).font(.caption.weight(.semibold)).lineLimit(1)
                    Text(MeshLayout.subtitle(peer)).font(.caption2).foregroundColor(.secondary).lineLimit(1)
                }
                .frame(width: width, alignment: beside ? .leading : .center)
                .shadow(color: MeshMapView.background, radius: 1)
                .shadow(color: MeshMapView.background, radius: 2)
                .shadow(color: MeshMapView.background, radius: 3)
                .offset(x: beside ? 2 : 0, y: beside ? 0 : 2)
            }
            .accessibilityHidden(true)
    }
}
