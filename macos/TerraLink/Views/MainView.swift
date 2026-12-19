import SwiftUI

/// PRD §5.2 — Radar / Nearby Peers home screen with the chat detail pane.
struct MainView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var quickShare: QuickShareModel
    @EnvironmentObject private var alerts: AlertCenter
    @State private var showAddPeer = false
    @State private var showNewGroup = false

    var body: some View {
        NavigationView {
            RadarSidebar(showAddPeer: $showAddPeer, showNewGroup: $showNewGroup)
                .frame(minWidth: 270)
                // On the sidebar itself, so the toggle sits in the sidebar's part of the toolbar,
                // pushed to its right edge (also View › Toggle Sidebar, ⌃⌘S).
                .modifier(SidebarToggleToolbar(action: toggleSidebar))
            // The chat pane's own toolbar, so its flexible space spans only the chat pane's part.
            withToolbar(detail)
        }
        .background(UpdateToolbarHost())
        .sheet(isPresented: $showAddPeer) { AddPeerSheet() }
        // In a background so it doesn't clash with the sheet above (one .sheet per view on macOS 12).
        .background(EmptyView().sheet(isPresented: $showNewGroup) { NewGroupSheet().environmentObject(model) })
        .modifier(BlockConfirmation())
        .overlay(alignment: .bottom) { ErrorBanner().padding(.bottom, bottomBarHeight) }
        .overlay(alignment: .top) { QuickShareBanner() }
        // A chat opened from elsewhere, such as a notification, replaces Quick Share.
        .onChange(of: model.selection) {
            if $0 != nil {
                quickShare.open = false
                alerts.open = false
            }
        }
        .onChange(of: quickShare.open) { if $0 { alerts.open = false } }
    }

    /// On macOS 26+ the flexible spaces are the system's own (`ToolbarSpacer`), so the sidebar's
    /// space stays inside the sidebar's part of the toolbar and the shield and Beacons picker
    /// sit at the window's right edge. Older macOS uses a stretching view as the space. The
    /// macOS 26 code needs the macOS 26 SDK (Swift 6.2), so older Xcode builds leave it out.
    @ViewBuilder
    private func withToolbar<Content: View>(_ content: Content) -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26, *) {
            content.toolbar {
                titleItem
                ToolbarSpacer(.flexible)
                trailingItems
            }
        } else {
            legacyToolbar(content)
        }
        #else
        legacyToolbar(content)
        #endif
    }

    private func legacyToolbar<Content: View>(_ content: Content) -> some View {
        content.toolbar {
            titleItem
            // Flexible space: pushes the trust toggle and beacon picker to the trailing edge.
            ToolbarItem { Spacer() }
            trailingItems
        }
    }

    @ToolbarContentBuilder
    private var titleItem: some ToolbarContent {
        ToolbarItem(placement: .navigation) {
            HStack(spacing: 10) {
                // Matches the badge's trailing inset inside the toolbar's rounded item.
                AppTitle(size: 15).padding(.leading, 8)
                ConnectivityBadge(connectivity: model.connectivity)
            }
        }
    }

    @ToolbarContentBuilder
    private var trailingItems: some ToolbarContent {
        ToolbarItem {
            Toggle(isOn: Binding(get: { model.trustedOnly }, set: { model.setTrustedOnly($0) })) {
                Label { Text("Trusted Peers Only") } icon: { TrustShield(on: model.trustedOnly) }
            }
            .toggleStyle(.button)
            .tint(.green)
            .disabled(!model.isRunning)
            .help(model.trustedOnly
                  ? "Trusted Peers Only is on: strangers' messages arrive silently as requests and their calls are declined"
                  : "Trusted Peers Only: turn on to silence messages and calls from peers you haven't trusted")
        }
        ToolbarItem {
            Picker("Beacons", selection: $model.beaconMode) {
                ForEach(BeaconMode.allCases) { Text($0.label).tag($0) }
            }
            .pickerStyle(.menu)
            .help("Discovery beacon interval: Emergency for fastest discovery, Eco to save battery")
        }
    }

    /// The window's split view collapses or expands its sidebar (the same action as the menu item).
    private func toggleSidebar() {
        NSApp.keyWindow?.firstResponder?.tryToPerform(#selector(NSSplitViewController.toggleSidebar(_:)), with: nil)
    }

    @ViewBuilder
    private var detail: some View {
        if quickShare.open {
            QuickShareView()
        } else if alerts.open {
            SosView()
        } else if let sel = model.selection {
            // One view per chat: each opens at its newest message, with its own draft.
            ChatView(channel: sel).id(sel.key)
        } else {
            MeshMapView()
        }
    }
}

/// The sidebar's toolbar: a flexible space, then the hide/show sidebar button. On macOS 26+
/// the button is drawn bare, without the toolbar's round glass shape behind it.
private struct SidebarToggleToolbar: ViewModifier {
    let action: () -> Void

    // The macOS 26 code needs the macOS 26 SDK (Swift 6.2), so older Xcode builds leave it out.
    func body(content: Content) -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26, *) {
            content.toolbar {
                ToolbarSpacer(.flexible)
                ToolbarItem { button }
                    .sharedBackgroundVisibility(.hidden)
            }
        } else {
            legacy(content)
        }
        #else
        legacy(content)
        #endif
    }

    private func legacy(_ content: Content) -> some View {
        content.toolbar {
            ToolbarItem { Spacer() }
            ToolbarItem { button }
        }
    }

    private var button: some View {
        Button(action: action) {
            Label("Toggle Sidebar", systemImage: "sidebar.left")
        }
        .help("Hide or show the sidebar")
    }
}

/// The toolbar's Trusted Peers Only shield. While on, the button turns green and the shield
/// white. The toolbar draws template images in its own colour, so the "on" shield is a
/// non-template image coloured white here.
private struct TrustShield: View {
    let on: Bool

    var body: some View {
        if on, let image = Self.whiteShield {
            Image(nsImage: image)
        } else {
            Image(systemName: "shield.lefthalf.filled")
        }
    }

    private static let whiteShield: NSImage? = {
        // Toolbars draw symbols at the large scale of the body font; match it, or the "on"
        // shield comes out smaller than the "off" one.
        let config = NSImage.SymbolConfiguration(pointSize: NSFont.systemFontSize, weight: .regular, scale: .large)
            .applying(NSImage.SymbolConfiguration(paletteColors: [.white]))
        let image = NSImage(systemSymbolName: "shield.lefthalf.filled", accessibilityDescription: "Trusted Peers Only")?
            .withSymbolConfiguration(config)
        image?.isTemplate = false
        return image
    }()
}

/// "TerraLink" with the version as a small superscript.
struct AppTitle: View {
    let size: CGFloat

    var body: some View {
        let version = DeviceInfo.appVersion
        Text("TerraLink").font(.system(size: size, weight: .bold))
            + Text(version.isEmpty ? "" : " \(version)")
            .font(.system(size: max(9, size * 0.42), weight: .medium))
            .baselineOffset(size * 0.45)
            .foregroundColor(.secondary)
    }
}

struct ConnectivityBadge: View {
    let connectivity: Connectivity

    var body: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(connectivity.address != nil ? Color.green
                      : connectivity.mode == Connectivity.bluetoothOnly ? PeerTelemetry.bluetoothColor : Color.orange)
                .frame(width: 8, height: 8)
            Text(connectivity.mode).font(.callout.weight(.semibold))
            if let ip = connectivity.address {
                Text(ip).font(.callout.monospacedDigit()).foregroundColor(.secondary)
            }
        }
        .padding(.horizontal, 8)
    }
}

/// A sidebar row: the mesh map (shown whenever no chat is open), Quick Share, SOS or a chat channel.
enum SidebarItem: Hashable {
    case map
    case quickShare
    case sos
    case channel(Channel)
}

struct RadarSidebar: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var quickShare: QuickShareModel
    @EnvironmentObject private var alerts: AlertCenter
    @Binding var showAddPeer: Bool
    @Binding var showNewGroup: Bool
    @State private var showRename = false
    @State private var showAllKnown = false

    /// The map is "no chat selected", so it needs no state of its own.
    private var selection: Binding<SidebarItem?> {
        Binding(
            get: { quickShare.open ? .quickShare : alerts.open ? .sos : model.selection.map(SidebarItem.channel) ?? .map },
            set: { item in
                quickShare.open = item == .quickShare
                alerts.open = item == .sos
                if case .channel(let c) = item { model.selection = c } else { model.selection = nil }
            }
        )
    }

    var body: some View {
        List(selection: selection) {
            Section("Pinned") {
                HStack {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundColor(.red)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Emergency Broadcast").font(.headline)
                        Text("All reachable nodes").font(.caption).foregroundColor(.secondary)
                    }
                    Spacer()
                    UnreadBadge(count: model.unread[Channel.emergency.key] ?? 0, color: .red, inverted: model.selection == .emergency)
                }
                .padding(.vertical, 3)
                .tag(SidebarItem.channel(.emergency))
                HStack {
                    SosMark(side: 20)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("SOS").font(.headline)
                        Text(alerts.sos != nil ? "Active: click to see who answered" : "Siren on the devices of people you trust")
                            .font(.caption).foregroundColor(alerts.sos != nil ? .red : .secondary)
                    }
                }
                .padding(.vertical, 3)
                .tag(SidebarItem.sos)
                HStack {
                    Image(systemName: "point.3.connected.trianglepath.dotted")
                        .foregroundColor(selection.wrappedValue == .map ? .primary : .accentColor)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Mesh Map").font(.headline)
                        Text("Who's reachable and how").font(.caption).foregroundColor(.secondary)
                    }
                }
                .padding(.vertical, 3)
                .tag(SidebarItem.map)
                HStack {
                    Image(systemName: "arrow.up.arrow.down.circle")
                        .foregroundColor(quickShare.open ? .primary : .accentColor)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Quick Share").font(.headline)
                        Text(quickShare.busy ? "Sharing…"
                             : quickShare.receivingUntil != nil ? "Visible to nearby devices"
                             : "Files and text, to and from nearby devices")
                            .font(.caption).foregroundColor(.secondary)
                    }
                }
                .padding(.vertical, 3)
                .tag(SidebarItem.quickShare)
            }

            Section {
                ForEach(model.sortedGroups, id: \.groupId) { g in
                    GroupRow(group: g)
                        .tag(SidebarItem.channel(.group(g.groupId)))
                }
                if model.groups.isEmpty {
                    Button {
                        showNewGroup = true
                    } label: {
                        Label("New group", systemImage: "plus")
                    }
                    .buttonStyle(.borderless)
                    .font(.callout)
                    .padding(.vertical, 2)
                }
            } header: {
                HStack {
                    Text("Groups")
                    Spacer()
                    Button {
                        showNewGroup = true
                    } label: {
                        Image(systemName: "plus")
                    }
                    .buttonStyle(.borderless)
                    // A section header reaches nearly to the sidebar's edge; rows stop short of it.
                    // This lines the + up with the call buttons in the rows below.
                    .padding(.trailing, 18)
                    .help("New group")
                    .accessibilityLabel("New group")
                }
            }

            Section("Nearby (\(model.peers.count))") {
                if model.peers.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Scanning…").foregroundColor(.secondary)
                        Text("Peers on the same Wi-Fi, hotspot or Wi-Fi Direct group appear automatically.")
                            .font(.caption)
                            .foregroundColor(.secondary)
                    }
                    .padding(.vertical, 4)
                }
                ForEach(model.sortedPeers, id: \.peerId) { peer in
                    PeerRow(peer: peer)
                        .tag(SidebarItem.channel(.peer(peer.peerId)))
                        .contextMenu { PeerTrustMenu(peerId: peer.peerId) }
                }
            }

            let offline = model.offlineKnown
            if !offline.isEmpty {
                Section("Known Devices (\(offline.count))") {
                    ForEach(showAllKnown ? offline : Array(offline.prefix(8)), id: \.peerId) { k in
                        KnownPeerRow(record: k)
                            .tag(SidebarItem.channel(.peer(k.peerId)))
                            .contextMenu { PeerTrustMenu(peerId: k.peerId) }
                    }
                    if offline.count > 8 {
                        Button(showAllKnown ? "Show fewer" : "Show all \(offline.count)") { showAllKnown.toggle() }
                            .buttonStyle(.borderless)
                            .font(.caption)
                    }
                }
            }
        }
        .listStyle(.sidebar)
        .safeAreaInset(edge: .bottom) {
            VStack(alignment: .leading, spacing: 0) {
                Divider()
                HStack {
                    VStack(alignment: .leading, spacing: 1) {
                        Button {
                            showRename = true
                        } label: {
                            HStack(spacing: 4) {
                                Text(model.identity?.displayName ?? "").font(.caption.weight(.semibold))
                                Image(systemName: "pencil").font(.caption2).foregroundColor(.secondary)
                            }
                        }
                        .buttonStyle(.plain)
                        .help("Change your display name")
                        .popover(isPresented: $showRename, arrowEdge: .top) {
                            VStack(alignment: .leading, spacing: 8) {
                                Text("Display name").font(.headline)
                                Text("This is how you appear to nearby TerraLink devices.")
                                    .font(.caption).foregroundColor(.secondary)
                                RenameField(onDone: { showRename = false })
                            }
                            .padding(14)
                            .frame(width: 300)
                        }
                        Text(verbatim: "ID \(model.identity?.peerId.prefix(12) ?? "")… · port \(model.identity?.listenPort ?? 0)")
                            .font(.caption2.monospaced())
                            .foregroundColor(.secondary)
                    }
                    Spacer()
                    Button {
                        showAddPeer = true
                    } label: {
                        Image(systemName: "plus.circle")
                    }
                    .buttonStyle(.borderless)
                    .help("Connect to a peer by IP address")
                }
                .padding(.horizontal, 12)
                .frame(height: bottomBarHeight)
            }
            // Translucent, so the list blurs behind it instead of showing through the text.
            .background(.regularMaterial)
        }
    }
}

struct HopBadge: View {
    let hops: UInt8
    /// Direct over a Bluetooth link.
    var bluetooth = false
    /// Direct over a LoRa radio.
    var lora = false
    /// The route crosses LoRa.
    var slow = false
    /// Solid style for rows drawn on a selection highlight, where the tinted style disappears.
    var solid = false

    init(hops: UInt8, bluetooth: Bool = false, lora: Bool = false, slow: Bool = false, solid: Bool = false) {
        (self.hops, self.bluetooth, self.lora, self.slow, self.solid) = (hops, bluetooth, lora, slow, solid)
    }

    /// The badge for a peer.
    init(peer p: PeerInfo, solid: Bool = false) {
        self.init(hops: p.hopCount, bluetooth: p.status.route == .bluetooth, lora: p.status.route == .lora,
                  slow: p.slowRoute, solid: solid)
    }

    private var label: String {
        lora ? "LoRa" : hops > 1 ? (slow ? "\(hops) hops via LoRa" : "\(hops) hops") : bluetooth ? "Bluetooth" : "Direct"
    }

    /// A small coloured icon: Wi-Fi (direct), Bluetooth, LoRa, or the mesh symbol with the hop count.
    var body: some View {
        let color = lora || (hops > 1 && slow) ? PeerTelemetry.loraColor
            : hops > 1 ? Color.orange : bluetooth ? PeerTelemetry.bluetoothColor : Color.green
        HStack(spacing: 2) {
            if lora {
                Image(systemName: "antenna.radiowaves.left.and.right")
            } else if hops > 1 {
                Image(systemName: "point.3.connected.trianglepath.dotted")
                Text("\(hops)")
            } else if bluetooth {
                BluetoothGlyph().frame(width: 7, height: 10)
            } else {
                Image(systemName: "wifi")
            }
        }
        .modifier(BadgeText())
        .frame(minHeight: 15)
        .background(solid ? color : color.opacity(0.2))
        .foregroundColor(solid ? .white : color)
        .clipShape(Capsule())
        .help(label)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}

/// 0–3 bars for how well a peer is reached (worked out by the core from its route).
struct SignalBars: View {
    let bars: UInt8
    /// Drawn on a selection highlight: filled bars follow the highlight's text colour.
    var onHighlight = false

    var body: some View {
        let color: Color = bars >= 3 ? .green : bars == 2 ? .orange : bars == 1 ? .red : .secondary
        HStack(alignment: .bottom, spacing: 1.5) {
            ForEach(1...3, id: \.self) { i in
                RoundedRectangle(cornerRadius: 1)
                    .fill(i <= Int(bars) ? (onHighlight ? Color.primary : color) : Color.secondary.opacity(0.3))
                    .frame(width: 3, height: CGFloat(3 + i * 3))
            }
        }
        .frame(height: 12, alignment: .bottom)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Signal \(bars) of 3")
    }
}

/// A relayed peer's hop count, for list rows whose icon already shows the route.
struct HopCountBadge: View {
    let peer: PeerInfo
    var solid = false

    var body: some View {
        let color = peer.slowRoute ? PeerTelemetry.loraColor : Color.orange
        let label = peer.slowRoute ? "\(peer.hopCount) hops via LoRa" : "\(peer.hopCount) hops"
        Text("\(peer.hopCount)")
            .modifier(BadgeText())
            .background(solid ? color : color.opacity(0.2))
            .foregroundColor(solid ? .white : color)
            .clipShape(Capsule())
            .help(label)
            .accessibilityLabel(label)
    }
}

/// The Bluetooth rune, which SF Symbols doesn't include. Drawn in the foreground colour.
struct BluetoothGlyph: View {
    var body: some View {
        GeometryReader { g in
            let w = g.size.width, h = g.size.height
            Path { p in
                p.move(to: CGPoint(x: 0, y: h * 0.27))
                p.addLine(to: CGPoint(x: w, y: h * 0.73))
                p.addLine(to: CGPoint(x: w * 0.5, y: h))
                p.addLine(to: CGPoint(x: w * 0.5, y: 0))
                p.addLine(to: CGPoint(x: w, y: h * 0.27))
                p.addLine(to: CGPoint(x: 0, y: h * 0.73))
            }
            .stroke(style: StrokeStyle(lineWidth: 1.3, lineCap: .round, lineJoin: .round))
        }
    }
}

struct UnreadBadge: View {
    let count: Int
    var color: Color = .accentColor
    /// Inverted (white capsule, coloured text) for rows on a selection highlight.
    var inverted = false

    var body: some View {
        if count > 0 {
            Text("\(count)")
                .modifier(BadgeText())
                .foregroundColor(inverted ? color : .white)
                .background(inverted ? Color.white : color)
                .clipShape(Capsule())
        }
    }
}

struct PeerRow: View {
    @EnvironmentObject private var model: AppModel
    let peer: PeerInfo

    private var selected: Bool { model.selection == .peer(peer.peerId) }

    /// "realme · Android 16 · ~3 m" (falls back to the address for peers on older versions).
    private var subtitle: String { peer.status.subtitle }

    var body: some View {
        HStack(spacing: 8) {
            // A profile icon takes the route icon's place; the route then shows as a badge.
            ProfileAvatar(avatar: peer.avatar, size: 18) {
                Group {
                    switch peer.status.route {
                    case .bluetooth: BluetoothGlyph().frame(width: 9, height: 13)
                    case .lora: Image(systemName: "antenna.radiowaves.left.and.right")
                    case .wifi: Image(systemName: "dot.radiowaves.left.and.right")
                    case .mesh, .meshLora: Image(systemName: "point.3.connected.trianglepath.dotted")
                    }
                }
                // .primary follows the selection highlight (white on blue, dark on grey).
                .foregroundColor(selected ? .primary : MeshLayout.color(peer))
            }
            .frame(width: 18)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(peer.displayName).font(.headline).lineLimit(1)
                    if model.knownPeer(peer.peerId)?.isTrusted == true {
                        Image(systemName: "checkmark.shield.fill")
                            .font(.caption)
                            .foregroundColor(selected ? .primary : .green)
                            .help("Trusted peer")
                    }
                    // The row icon shows the route; the badge adds only a relayed peer's hop count.
                    if peer.avatar != 0 {
                        HopBadge(peer: peer, solid: selected)
                    } else if peer.hopCount > 1 && peer.status.route != .lora {
                        HopCountBadge(peer: peer, solid: selected)
                    }
                    SignalBars(bars: peer.signalBars, onHighlight: selected)
                        .help(peer.status.routeQuality)
                    BatteryIndicator(peer: peer, onHighlight: selected)
                    SoundIndicator(peer: peer, onHighlight: selected)
                }
                Text(subtitle)
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .lineLimit(1)
            }
            Spacer()
            if let k = model.knownPeer(peer.peerId), k.hasRequest, !k.isTrusted {
                TrustBadges(record: k, onHighlight: selected)
            }
            let unread = model.unread[peer.peerId] ?? 0
            Button {
                model.selection = .peer(peer.peerId)
            } label: {
                // The unread count, in white, inside the chat bubble.
                Image(systemName: "bubble.left.fill")
                    .font(.system(size: 16))
                    .foregroundColor(selected ? .primary : .accentColor)
                    .overlay {
                        if unread > 0 {
                            let text = unread > 99 ? "99+" : "\(unread)"
                            Text(text)
                                .font(.system(size: text.count > 2 ? 7 : text.count == 2 ? 9 : 10, weight: .bold))
                                .foregroundColor(selected ? .accentColor : .white)
                                .fixedSize()
                                .offset(y: -1) // the bubble's body sits above its tail
                        }
                    }
            }
            .buttonStyle(.borderless)
            .help(unread > 0 ? "Message · \(unread) unread" : "Message")
            let callable = peer.status.canCall && model.call == nil
            Menu {
                Button("Voice Call (full duplex)") { model.placeCall(to: peer.peerId, mode: .fullDuplex) }
                Button("Walkie-Talkie (push-to-talk)") { model.placeCall(to: peer.peerId, mode: .pushToTalk) }
            } label: {
                Image(systemName: "phone.fill")
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .disabled(!callable)
            // A pull-down that goes from disabled to enabled can keep drawing grey: a new one draws
            // its state afresh.
            .id(callable)
            .help(peer.status.callHint)
        }
        .padding(.vertical, 3)
    }
}

struct AddPeerSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var ip = ""
    @State private var port = String(AppModel.listenPort)
    @State private var keep = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Connect by IP address").font(.headline)
            Text("Use this when multicast discovery is blocked, e.g. on some hotspots.")
                .font(.caption)
                .foregroundColor(.secondary)
            HStack {
                TextField("192.168.49.1", text: $ip).textFieldStyle(.roundedBorder)
                TextField("Port", text: $port).textFieldStyle(.roundedBorder).frame(width: 80)
            }
            Toggle("Keep reconnecting (a device across a long-range Wi-Fi link)", isOn: $keep)
                .toggleStyle(.checkbox)
                .font(.callout)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Connect") {
                    let ip = ip.trimmingCharacters(in: .whitespaces)
                    let port = UInt16(port) ?? AppModel.listenPort
                    if keep {
                        if model.pinSite(ip: ip, port: port, label: "") { dismiss() }
                    } else {
                        model.addPeer(ip: ip, port: port)
                        dismiss()
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(ip.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 360)
    }
}

struct ErrorBanner: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        if let err = model.lastError {
            HStack {
                Image(systemName: "exclamationmark.circle.fill").foregroundColor(.orange)
                Text(err).font(.callout)
                Spacer()
                Button {
                    model.lastError = nil
                } label: {
                    Image(systemName: "xmark")
                }
                .buttonStyle(.borderless)
            }
            .padding(10)
            .background(.regularMaterial)
            .cornerRadius(8)
            .padding()
        }
    }
}

/// Shared pill-badge sizing (10 pt semibold, ~16 pt tall), matching the Android app's badges.
struct BadgeText: ViewModifier {
    func body(content: Content) -> some View {
        content
            .font(.system(size: 10, weight: .semibold))
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 1.5)
            .fixedSize()
    }
}
