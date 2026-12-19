import SwiftUI

/// Groups hold up to this many people, this device included (a core limit).
private let maxGroupSize = 32

/// A group in the sidebar: its name, the newest message and the unread count.
/// A group's avatar in the style of SF Symbols' `person.crop.circle.fill` (a peer's avatar): a
/// filled circle with three people cut out of it, cropped by the circle at the shoulders. Sized by
/// `font` exactly as that symbol would be, so the two sit side by side at the same size.
struct GroupAvatar: View {
    var font: Font
    var color: Color = .accentColor

    var body: some View {
        Image(systemName: "person.crop.circle.fill")
            .font(font)
            .hidden()
            .overlay(
                Canvas { ctx, size in
                    // Measured from the symbol: its circle fills 84.7 % of the frame; a person is an
                    // oval head over a dome whose bottom follows a circle inset by 7.4 % (the rim).
                    let d = min(size.width, size.height) * 0.847
                    let o = CGPoint(x: (size.width - d) / 2, y: (size.height - d) / 2)
                    func oval(_ cx: CGFloat, _ cy: CGFloat, _ rx: CGFloat, _ ry: CGFloat) -> CGRect {
                        CGRect(x: o.x + (cx - rx) * d, y: o.y + (cy - ry) * d, width: 2 * rx * d, height: 2 * ry * d)
                    }
                    ctx.fill(Path(ellipseIn: oval(0.5, 0.5, 0.5, 0.5)), with: .color(color))
                    ctx.clip(to: Path(ellipseIn: oval(0.5, 0.5, 0.426, 0.426)))
                    // Head (centre, radii) over a body (top, half-width, height) at x = cx; `grow`
                    // widens it all for the rim that parts the front person from those behind.
                    func person(_ cx: CGFloat, head: (CGFloat, CGFloat, CGFloat), body: (CGFloat, CGFloat, CGFloat),
                                grow g: CGFloat = 0) -> Path {
                        var p = Path()
                        p.addEllipse(in: oval(cx, head.0, head.1 + g, head.2 + g))
                        p.addEllipse(in: oval(cx, body.0 + body.2, body.1 + g, body.2 + g))
                        return p
                    }
                    // In front, exactly the symbol's own person; behind it on each side, the same
                    // person at `k` of its size (head, gap to the shoulders and body all scaled).
                    let k: CGFloat = 0.65
                    let behind = [0.21, 0.79].map { x in
                        person(x, head: (0.37, 0.168 * k, 0.183 * k), body: (0.37 + 0.266 * k, 0.32 * k, 0.2 * k))
                    }
                    let front = { (g: CGFloat) in person(0.5, head: (0.401, 0.168, 0.183), body: (0.667, 0.32, 0.2), grow: g) }
                    // Cut out like the symbol, so the people show what is behind the avatar.
                    ctx.blendMode = .destinationOut
                    for p in behind { ctx.fill(p, with: .color(.black)) }
                    ctx.blendMode = .normal
                    // 7.2 % of the circle: about as wide as the rim at the bottom.
                    ctx.fill(front(0.072), with: .color(color))
                    ctx.blendMode = .destinationOut
                    ctx.fill(front(0), with: .color(.black))
                }
            )
            .accessibilityHidden(true)
    }
}

/// The group avatar's three people as one solid figure, for inside a tinted circle (the call
/// screen, the incoming-call panel), as `phone.fill` is for a 1:1 call. Same shapes and gap as
/// `GroupAvatar`, placed as in the avatar: give it the circle's frame and it sits in that circle
/// exactly where the avatar's people sit in theirs.
struct GroupFigure: View {
    var color: Color

    var body: some View {
        Canvas { ctx, size in
            let d = min(size.width, size.height)
            let o = CGPoint(x: (size.width - d) / 2, y: (size.height - d) / 2)
            func oval(_ cx: CGFloat, _ cy: CGFloat, _ rx: CGFloat, _ ry: CGFloat) -> CGRect {
                CGRect(x: o.x + (cx - rx) * d, y: o.y + (cy - ry) * d, width: 2 * rx * d, height: 2 * ry * d)
            }
            func person(_ cx: CGFloat, head: (CGFloat, CGFloat, CGFloat), body: (CGFloat, CGFloat, CGFloat),
                        grow g: CGFloat = 0) -> Path {
                var p = Path()
                p.addEllipse(in: oval(cx, head.0, head.1 + g, head.2 + g))
                p.addEllipse(in: oval(cx, body.0 + body.2, body.1 + g, body.2 + g))
                return p
            }
            ctx.clip(to: Path(ellipseIn: oval(0.5, 0.5, 0.426, 0.426)))
            let k: CGFloat = 0.65
            for x in [0.21, 0.79] as [CGFloat] {
                ctx.fill(person(x, head: (0.37, 0.168 * k, 0.183 * k), body: (0.37 + 0.266 * k, 0.32 * k, 0.2 * k)),
                         with: .color(color))
            }
            let front = { (g: CGFloat) in person(0.5, head: (0.401, 0.168, 0.183), body: (0.667, 0.32, 0.2), grow: g) }
            var cut = ctx
            cut.blendMode = .destinationOut
            cut.fill(front(0.072), with: .color(.black))
            ctx.fill(front(0), with: .color(color))
        }
        .accessibilityHidden(true)
    }
}

/// One person as a solid figure, for inside a tinted circle (a 1:1 call screen): the person of
/// `person.crop.circle.fill`, placed in the frame's circle exactly as in that symbol, so it matches
/// `GroupFigure` on a group call.
struct PersonFigure: View {
    var color: Color

    var body: some View {
        Canvas { ctx, size in
            let d = min(size.width, size.height)
            let o = CGPoint(x: (size.width - d) / 2, y: (size.height - d) / 2)
            func oval(_ cx: CGFloat, _ cy: CGFloat, _ rx: CGFloat, _ ry: CGFloat) -> CGRect {
                CGRect(x: o.x + (cx - rx) * d, y: o.y + (cy - ry) * d, width: 2 * rx * d, height: 2 * ry * d)
            }
            ctx.clip(to: Path(ellipseIn: oval(0.5, 0.5, 0.426, 0.426)))
            var p = Path()
            p.addEllipse(in: oval(0.5, 0.401, 0.168, 0.183))
            p.addEllipse(in: oval(0.5, 0.867, 0.32, 0.2))
            ctx.fill(p, with: .color(color))
        }
        .accessibilityHidden(true)
    }
}

/// Three people in outline, close together: one in front, two just behind. Drawn in the
/// foreground colour, at the size of the `person.2` symbol for the current font, to sit with the
/// outline route icons in the sidebar.
struct GroupGlyph: View {
    var body: some View {
        Image(systemName: "person.2")
            .hidden()
            .overlay(
                Canvas { ctx, size in
                    // A little inside the symbol's box, with its line weight, so it reads at the
                    // same size as the outline icons beside it.
                    let u = size.height * 0.84
                    let lw = max(1, u * 0.075)
                    let y0 = (size.height - u) / 2
                    // A head (circle) over shoulders (a dome with a flat base), centred on cx.
                    func person(_ cx: CGFloat, _ top: CGFloat, _ s: CGFloat) -> (head: Path, body: Path) {
                        let r = 0.19 * u * s
                        let head = Path(ellipseIn: CGRect(x: cx - r, y: top, width: 2 * r, height: 2 * r))
                        let bw = 0.4 * u * s, by = top + 2 * r + 0.1 * u * s, bottom = top + 0.97 * u * s - lw / 2
                        var body = Path()
                        // Rounded shoulders: half an ellipse from base to base (0.552: the Bézier
                        // control distance of a quarter ellipse).
                        let h = bottom - by, k: CGFloat = 0.552
                        body.move(to: CGPoint(x: cx - bw, y: bottom))
                        body.addCurve(to: CGPoint(x: cx, y: by),
                                      control1: CGPoint(x: cx - bw, y: bottom - h * k),
                                      control2: CGPoint(x: cx - bw * k, y: by))
                        body.addCurve(to: CGPoint(x: cx + bw, y: bottom),
                                      control1: CGPoint(x: cx + bw * k, y: by),
                                      control2: CGPoint(x: cx + bw, y: bottom - h * k))
                        body.closeSubpath()
                        return (head, body)
                    }
                    let mid = size.width / 2
                    let front = person(mid, y0 + lw / 2 + 0.04 * u, 0.96)
                    for dx in [-0.4 * u, 0.4 * u] {
                        let p = person(mid + dx, y0 + lw / 2, 0.8)
                        ctx.stroke(p.head, with: .foreground, lineWidth: lw)
                        ctx.stroke(p.body, with: .foreground, lineWidth: lw)
                    }
                    // Clear a thin gap around the front person, then draw it over the two behind.
                    var cut = ctx
                    cut.blendMode = .destinationOut
                    for part in [front.head, front.body] {
                        cut.fill(part, with: .color(.black))
                        cut.stroke(part, with: .color(.black), lineWidth: lw * 2.6)
                    }
                    ctx.stroke(front.head, with: .foreground, lineWidth: lw)
                    ctx.stroke(front.body, with: .foreground, lineWidth: lw)
                }
            )
            .accessibilityHidden(true)
    }
}

struct GroupRow: View {
    @EnvironmentObject private var model: AppModel
    let group: GroupInfo

    private var selected: Bool { model.selection == .group(group.groupId) }

    var body: some View {
        HStack(spacing: 8) {
            // An outline glyph at text size, like the route icons on peer rows.
            GroupGlyph()
                // .primary follows the selection highlight (white on blue, dark on grey).
                .foregroundColor(selected ? .primary : group.left ? .secondary : .accentColor)
                .frame(width: 18)
            VStack(alignment: .leading, spacing: 2) {
                Text(group.name).font(.headline).lineLimit(1)
                Text(preview)
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .lineLimit(1)
            }
            Spacer()
            UnreadBadge(count: model.unread[Channel.group(group.groupId).key] ?? 0, inverted: selected)
        }
        .padding(.vertical, 3)
        .help(group.left ? "You're no longer in this group" : "\(group.members.count) members")
    }

    /// "Aina: on my way", a call entry, or the member count when the group has no messages yet.
    private var preview: String {
        guard let m = model.groupLast[group.groupId] else {
            return group.left ? "You're no longer in this group" : memberCount(group.members.count)
        }
        if let call = m.call {
            let ptt = call.mode == .pushToTalk
            if call.outcome == .missed && !m.isOutgoing { return ptt ? "Missed group walkie-talkie" : "Missed group call" }
            return ptt ? "Group walkie-talkie" : "Group call"
        }
        let who = m.isOutgoing ? "You" : m.senderName
        return "\(who): \(messagePreview(m).replacingOccurrences(of: "\n", with: " "))"
    }
}

func memberCount(_ n: Int) -> String {
    n == 1 ? "1 member" : "\(n) members"
}

/// Green when a member (or candidate) is reachable now, grey otherwise.
private struct ReachableDot: View {
    let reachable: Bool

    var body: some View {
        Circle()
            .fill(reachable ? Color.green : Color.secondary.opacity(0.4))
            .frame(width: 7, height: 7)
            .help(reachable ? "In reach" : "Out of reach")
            .accessibilityLabel(reachable ? "In reach" : "Out of reach")
    }
}

/// A small grey or tinted capsule: "Admin", "You".
private struct MemberBadge: View {
    let text: String
    var color: Color = .secondary

    var body: some View {
        Text(text)
            .modifier(BadgeText())
            .background(color.opacity(0.18))
            .foregroundColor(color)
            .clipShape(Capsule())
    }
}

/// Checkbox list of trusted peers to add to a group, up to `limit` of them.
private struct MemberPicker: View {
    @EnvironmentObject private var model: AppModel
    let candidates: [SavedPeerRecord]
    @Binding var chosen: Set<String>
    let limit: Int

    private static let rowHeight: CGFloat = 27

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(candidates, id: \.peerId) { k in
                    let on = chosen.contains(k.peerId)
                    // Lines only between rows: the box's own border closes the list.
                    if k.peerId != candidates.first?.peerId { Divider() }
                    Toggle(isOn: Binding(
                        get: { on },
                        set: { if $0 { chosen.insert(k.peerId) } else { chosen.remove(k.peerId) } }
                    )) {
                        HStack(spacing: 6) {
                            Text(model.peerName(k.peerId)).lineLimit(1)
                            ReachableDot(reachable: model.peers[k.peerId] != nil)
                        }
                    }
                    .toggleStyle(.checkbox)
                    .disabled(!on && chosen.count >= limit)
                    .padding(.horizontal, 10)
                    .frame(maxWidth: .infinity, minHeight: Self.rowHeight - 1, maxHeight: Self.rowHeight - 1, alignment: .leading)
                }
            }
        }
        .frame(height: min(CGFloat(candidates.count) * Self.rowHeight, 8 * Self.rowHeight))
        .background(RoundedRectangle(cornerRadius: 8).fill(Color(nsColor: .controlBackgroundColor)))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color.primary.opacity(0.08)))
    }
}

/// "New group": a name and the trusted peers to add.
struct NewGroupSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var chosen: Set<String> = []

    private var trimmed: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let candidates = model.groupCandidates
        VStack(alignment: .leading, spacing: 12) {
            Text("New group").font(.headline)
            TextField("Group name", text: $name).textFieldStyle(.roundedBorder)
            if candidates.isEmpty {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "checkmark.shield").foregroundColor(.secondary)
                    Text("Mark peers as trusted to add them to a group. Right-click a peer in the sidebar, or open its info, and choose Trust.")
                        .font(.callout)
                        .foregroundColor(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } else {
                HStack {
                    Text("Members").font(.caption).foregroundColor(.secondary)
                    Spacer()
                    Text("\(chosen.count) chosen").font(.caption).foregroundColor(.secondary)
                }
                MemberPicker(candidates: candidates, chosen: $chosen, limit: maxGroupSize - 1)
            }
            Text("Messages reach members through the mesh, like the Emergency Channel, encrypted with a key only members hold. Only you can add, remove or rename. Up to \(maxGroupSize) people.")
                .font(.caption)
                .foregroundColor(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Create") {
                    if model.createGroup(name: trimmed, members: Array(chosen)) { dismiss() }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(trimmed.isEmpty || chosen.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 380)
    }
}

/// Group info sheet, opened from the group chat's header: members, and the admin's controls.
struct GroupInfoView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let groupId: String
    @State private var renaming = false
    @State private var newName = ""
    @State private var adding = false
    @State private var chosen: Set<String> = []
    @State private var removing: GroupMember?
    @State private var confirmLeave = false
    @State private var confirmDelete = false
    @State private var confirmDeleteChat = false

    private var group: GroupInfo? { model.groups[groupId] }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
            .padding([.horizontal, .top], 14)
            ScrollView {
                if let g = group {
                    VStack(alignment: .leading, spacing: 0) {
                        header(g)
                        members(g)
                        if g.isAdmin && !g.left { addMembers(g) }
                        leaveOrDelete(g)
                    }
                    .padding(.horizontal, 20)
                    .padding(.bottom, 20)
                } else {
                    Text("This group no longer exists here")
                        .foregroundColor(.secondary)
                        .padding(.top, 40)
                }
            }
        }
        .frame(width: 420, height: 560)
    }

    private func header(_ g: GroupInfo) -> some View {
        VStack(spacing: 6) {
            // The same round avatar as a peer's info sheet.
            GroupAvatar(font: .system(size: 64), color: g.left ? .secondary : .accentColor)
            if renaming {
                HStack {
                    TextField("Group name", text: $newName)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit(saveName)
                    Button("Save", action: saveName)
                        .disabled(newName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    Button("Cancel") { renaming = false }
                }
                .frame(maxWidth: 320)
            } else {
                HStack(spacing: 6) {
                    Text(g.name).font(.title2.weight(.semibold)).lineLimit(1)
                    if g.isAdmin && !g.left {
                        Button {
                            newName = g.name
                            renaming = true
                        } label: {
                            Image(systemName: "pencil")
                        }
                        .buttonStyle(.borderless)
                        .help("Rename the group")
                    }
                }
            }
            Text(g.left ? "You're no longer in this group" : memberCount(g.members.count))
                .font(.callout)
                .foregroundColor(.secondary)
        }
        .frame(maxWidth: .infinity)
    }

    private func saveName() {
        if model.renameGroup(groupId, newName) { renaming = false }
    }

    private func members(_ g: GroupInfo) -> some View {
        InfoSection("Members", footer: g.isAdmin && !g.left
                    ? "You created this group: only you can add, remove or rename."
                    : nil) {
            ForEach(g.members, id: \.peerId) { m in
                // Lines only between rows: the card's own border closes the list.
                if m.peerId != g.members.first?.peerId { Divider().padding(.leading, 12) }
                HStack(spacing: 8) {
                    ReachableDot(reachable: m.isMe || m.isReachable)
                    Text(m.isMe ? model.identity?.displayName ?? m.displayName : m.displayName).lineLimit(1)
                    if m.peerId == g.adminId { MemberBadge(text: "Admin", color: .accentColor) }
                    if m.isMe { MemberBadge(text: "You") }
                    Spacer(minLength: 8)
                    if g.isAdmin && !g.left && !m.isMe {
                        Button(role: .destructive) { removing = m } label: {
                            Image(systemName: "minus.circle.fill")
                                .font(.system(size: 16))
                                .foregroundColor(.red)
                        }
                        .buttonStyle(.borderless)
                        .help("Remove \(m.displayName)")
                        .accessibilityLabel("Remove \(m.displayName)")
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }
        }
        .alert(
            "Remove \(removing?.displayName ?? "member")?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            presenting: removing
        ) { m in
            Button("Remove", role: .destructive) { model.removeMember(groupId, m.peerId) }
            Button("Cancel", role: .cancel) {}
        } message: { m in
            Text("\(m.displayName) stops receiving this group's messages.")
        }
    }

    @ViewBuilder
    private func addMembers(_ g: GroupInfo) -> some View {
        let inGroup = Set(g.members.map(\.peerId))
        let candidates = model.groupCandidates.filter { !inGroup.contains($0.peerId) }
        let room = maxGroupSize - g.members.count
        InfoSection("Add members", footer: candidates.isEmpty
                    ? "Mark peers as trusted to add them to a group."
                    : room <= 0 ? "Groups hold up to \(maxGroupSize) people." : nil) {
            if adding && !candidates.isEmpty && room > 0 {
                MemberPicker(candidates: candidates, chosen: $chosen, limit: room)
                    .padding(8)
                HStack {
                    Spacer()
                    Button("Cancel") {
                        adding = false
                        chosen = []
                    }
                    Button("Add \(chosen.count == 1 ? "1 member" : "\(chosen.count) members")") {
                        if model.addMembers(groupId, Array(chosen)) {
                            adding = false
                            chosen = []
                        }
                    }
                    .disabled(chosen.isEmpty)
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 10)
            } else {
                HStack {
                    Button {
                        adding = true
                    } label: {
                        Label("Add members…", systemImage: "person.badge.plus")
                    }
                    .buttonStyle(.borderless)
                    .disabled(candidates.isEmpty || room <= 0)
                    Spacer()
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
            }
        }
    }

    private var hasMessages: Bool {
        let key = Channel.group(groupId).key
        return model.messages[key]?.isEmpty == false || model.hasEarlier[key] == true
    }

    /// Red rows in a card of their own, as on Android.
    private func leaveOrDelete(_ g: GroupInfo) -> some View {
        InfoSection("", footer: g.left ? "Deleting removes the group and its messages from this Mac."
                    : g.isAdmin ? "You created this group: leaving or deleting it ends it for everyone. Deleting the chat removes only its messages from this Mac."
                    : "Leaving keeps the messages on this Mac; deleting the group removes them too. Deleting the chat removes only the messages: you stay in the group.") {
            if !g.left {
                redRow("Leave group", symbol: "rectangle.portrait.and.arrow.right") { confirmLeave = true }
                Divider().padding(.leading, 12)
                redRow("Delete chat", symbol: "trash", enabled: hasMessages) { confirmDeleteChat = true }
                    .alert("Delete this chat?", isPresented: $confirmDeleteChat) {
                        Button("Delete", role: .destructive) { model.deleteChat(.group(groupId)) }
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text("The group's messages are removed from this device only. You stay in the group.")
                    }
                Divider().padding(.leading, 12)
            }
            redRow("Delete group", symbol: "trash") { confirmDelete = true }
                .alert("Delete \(g.name)?", isPresented: $confirmDelete) {
                    Button("Delete", role: .destructive) {
                        dismiss()
                        model.deleteGroup(groupId)
                    }
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text(g.deleteWarning)
                }
        }
        .padding(.top, 10)
        .alert(g.isAdmin ? "End this group?" : "Leave \(g.name)?", isPresented: $confirmLeave) {
            Button("Leave", role: .destructive) {
                if model.leaveGroup(groupId) { dismiss() }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(g.isAdmin
                 ? "You created this group, so leaving ends it for everyone. The chat history stays on each device."
                 : "You'll stop receiving its messages and calls. The chat history stays on this Mac.")
        }
    }

    /// Laid out like "Add members…": only the label takes the click.
    private func redRow(_ title: String, symbol: String, enabled: Bool = true, action: @escaping () -> Void) -> some View {
        HStack {
            Button(role: .destructive, action: action) { Label(title, systemImage: symbol) }
                .buttonStyle(.borderless)
                .foregroundColor(enabled ? .red : .secondary)
                .disabled(!enabled)
            Spacer()
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
    }
}

extension GroupInfo {
    /// What deleting the group does, for the confirmation.
    var deleteWarning: String {
        if left { return "The group and its messages are removed from this Mac." }
        return isAdmin
            ? "You created this group, so this ends it for everyone. Its messages are removed from this Mac."
            : "You'll leave the group, and its messages are removed from this Mac."
    }
}
