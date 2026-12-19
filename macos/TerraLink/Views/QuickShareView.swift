import SwiftUI
import UniformTypeIdentifiers

/// Quick Share, one step at a time: the same steps and words as in the Android and Windows apps.
struct QuickShareView: View {
    @EnvironmentObject private var share: QuickShareModel
    @State private var dropping = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                header
                page
            }
            .padding(24)
            .frame(maxWidth: 780)
            .frame(maxWidth: .infinity)
        }
        .overlay { if dropping { DropHint().padding(10) } }
        .onDrop(of: sendable, isTargeted: $dropping) { items in
            take(items, for: share)
            return true
        }
        // ⌘V and Edit › Paste. During a transfer there is nothing to paste into.
        .background(PasteCatcher(enabled: !share.busy, share: share))
        .alert("Quick Share", isPresented: Binding(get: { share.problem != nil }, set: { if !$0 { share.problem = nil } })) {
            Button("OK") { share.problem = nil }
        } message: {
            Text(share.problem ?? "")
        }
    }

    @ViewBuilder
    private var page: some View {
        if let t = share.transfer {
            Group {
                switch t.step {
                case .connecting, .asking: AskPage(t: t)
                // A text is there at once, so a page for that would only flash by.
                case .moving: if t.text != nil { AskPage(t: t) } else { MovingPage(t: t) }
                case .done: if !t.sending, let text = t.content { TextPage(device: t.device, text: text) } else { DonePage(t: t) }
                case .failed(let why, let network): FailedPage(t: t, why: why, network: network)
                }
            }
            .frame(maxWidth: 460)
            .frame(maxWidth: .infinity)
        } else if share.ready {
            SendPage()
        } else {
            StartPage()
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            if let back {
                Button(action: back) { Image(systemName: "arrow.left").font(.body.weight(.semibold)) }
                    .buttonStyle(Big(look: .soft, small: true))
                    .help("Back")
                    .accessibilityLabel("Back")
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.title.bold())
                if share.transfer == nil && !share.ready {
                    Text("Works with any phone or computer that has Quick Share. Nothing goes over the internet.").note()
                }
            }
        }
    }

    private var title: String {
        guard let t = share.transfer else { return share.ready ? "Send" : "Quick Share" }
        if t.step == .moving { return t.sending ? "Sending" : "Receiving" }
        return t.sending ? "Send" : "Receive"
    }

    /// nil where there is nothing to go back to: a running transfer goes on when another page is opened.
    private var back: (() -> Void)? {
        if let t = share.transfer {
            if t.active { return nil }
            return { share.dismissTransfer() }
        }
        if !share.ready { return nil }
        return { share.clearPicked() }
    }
}

/// What can be pasted or dropped.
private let sendable: [UTType] = [.fileURL, .url, .utf8PlainText, .image]

/// Pasted or dropped: each item can come in several forms.
private func take(_ items: [NSItemProvider], for share: QuickShareModel) {
    Task { @MainActor in
        var urls: [URL] = []
        for item in items {
            if let url = await load(URL.self, from: item) { urls.append(url) }
        }
        let files = urls.filter(\.isFileURL)
        var text = urls.first?.absoluteString
        var picture: Data?
        if files.isEmpty {
            for item in items {
                if text == nil { text = await load(String.self, from: item) }
                if picture == nil { picture = await loadPicture(item) }
            }
        }
        share.take(files: files, text: text, picture: picture)
    }
}

private func load<T: _ObjectiveCBridgeable>(_ type: T.Type, from item: NSItemProvider) async -> T?
    where T._ObjectiveCType: NSItemProviderReading {
    guard item.canLoadObject(ofClass: type) else { return nil }
    return await withCheckedContinuation { done in
        _ = item.loadObject(ofClass: type) { value, _ in done.resume(returning: value) }
    }
}

private func loadPicture(_ item: NSItemProvider) async -> Data? {
    let types = item.registeredTypeIdentifiers.filter { UTType($0)?.conforms(to: .image) == true }
    guard let type = types.first(where: { $0 == UTType.png.identifier }) ?? types.first else { return nil }
    return await withCheckedContinuation { done in
        _ = item.loadDataRepresentation(forTypeIdentifier: type) { data, _ in done.resume(returning: data) }
    }
}

/// Gets Paste when nothing else in the window wants it, such as a text field. It sits behind the
/// window in the order AppKit asks, so it doesn't need, or take away, the keyboard focus.
private struct PasteCatcher: NSViewRepresentable {
    let enabled: Bool
    let share: QuickShareModel

    func makeNSView(context: Context) -> Catcher { Catcher() }

    func updateNSView(_ view: Catcher, context: Context) {
        view.last.enabled = enabled
        view.last.share = share
    }

    final class Catcher: NSView {
        let last = Last()

        override func viewWillMove(toWindow new: NSWindow?) {
            super.viewWillMove(toWindow: new)
            if let window, window.nextResponder === last { window.nextResponder = last.nextResponder }
            last.nextResponder = nil
            if let new {
                last.nextResponder = new.nextResponder
                new.nextResponder = last
            }
        }
    }

    final class Last: NSResponder, NSMenuItemValidation {
        var enabled = false
        weak var share: QuickShareModel?

        @objc func paste(_ sender: Any?) {
            let from = NSPasteboard.general
            let files = from.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
            share?.take(files: files, text: from.string(forType: .string), picture: from.data(forType: .png) ?? from.data(forType: .tiff))
        }

        func validateMenuItem(_ item: NSMenuItem) -> Bool {
            item.action != #selector(paste(_:)) || enabled && NSPasteboard.general.availableType(from: [.fileURL, .string, .png, .tiff]) != nil
        }
    }
}

private struct DropHint: View {
    var body: some View {
        RoundedRectangle(cornerRadius: 18)
            .fill(Color.accentColor.opacity(0.12))
            .overlay(RoundedRectangle(cornerRadius: 18).strokeBorder(Color.accentColor, style: StrokeStyle(lineWidth: 3, dash: [10, 7])))
            .overlay(
                Text("Drop to send").font(.title2.bold()).padding(.horizontal, 22).padding(.vertical, 12)
                    .background(.regularMaterial, in: Capsule())
            )
            .allowsHitTesting(false)
    }
}

// MARK: - Start

private struct StartPage: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 270), spacing: 16)], spacing: 16) {
            SendTile()
            ReceiveTile()
        }
        if !share.history.isEmpty {
            HStack {
                Text("Recent").font(.headline)
                Spacer()
                Button("Clear") { share.clearHistory() }.buttonStyle(.plain).foregroundColor(.accentColor)
            }
            .padding(.top, 6)
            Card {
                Rows(items: share.history) { RecentRow(r: $0) }
            }
        }
    }
}

private let tileHeight: CGFloat = 210

private struct SendTile: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Image(systemName: "arrow.up").font(.system(size: 34, weight: .semibold))
            Spacer(minLength: 12)
            Text("Send").font(.title2.bold())
            Text("Drop files here, or paste what you copied")
            HStack(spacing: 8) {
                Button("Choose Files…") { share.chooseFiles() }.buttonStyle(Big(look: .onColor, small: true))
                // The system's own button: macOS asks for permission when an app reads what was copied in another way.
                PasteButton(supportedContentTypes: sendable) { take($0, for: share) }
            }
            .padding(.top, 8)
        }
        .foregroundColor(.white)
        .padding(20)
        .frame(maxWidth: .infinity, minHeight: tileHeight, alignment: .leading)
        .background(Color.accentColor, in: RoundedRectangle(cornerRadius: 16))
    }
}

private struct ReceiveTile: View {
    @EnvironmentObject private var share: QuickShareModel
    @State private var renaming = false
    @State private var newName = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top) {
                Image(systemName: "arrow.down").font(.system(size: 34, weight: .semibold)).foregroundColor(.accentColor)
                Spacer()
                if let until = share.receivingUntil { countdown(until) }
            }
            Spacer(minLength: 12)
            Text(share.receivingUntil == nil ? "Receive" : "Receiving is on").font(.title2.bold())
            if share.receivingUntil == nil {
                Text("Be visible to nearby devices for 10 minutes").foregroundColor(.secondary)
            } else {
                Text("Others on this Wi-Fi see this computer as").foregroundColor(.secondary)
                nameButton
            }
            HStack(spacing: 8) {
                if share.receivingUntil == nil {
                    Button("Turn On") { share.setReceiving(true) }.buttonStyle(Big(look: .soft, small: true))
                } else {
                    Button("Stop") { share.setReceiving(false) }.buttonStyle(Big(look: .plain, small: true))
                    Button("Add 10 minutes") { share.addTime() }.buttonStyle(Big(look: .soft, small: true))
                }
            }
            .padding(.top, 8)
        }
        .padding(20)
        .frame(maxWidth: .infinity, minHeight: tileHeight, alignment: .leading)
        .background(cardColor, in: RoundedRectangle(cornerRadius: 16))
        .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Color.primary.opacity(0.1)))
    }

    private func countdown(_ until: Date) -> some View {
        TimelineView(.periodic(from: .now, by: 1)) { now in
            let left = max(0, Int(until.timeIntervalSince(now.date).rounded(.up)))
            VStack(alignment: .trailing, spacing: 0) {
                Text("\(left / 60):\(String(format: "%02d", left % 60))").font(.system(size: 28, weight: .bold)).monospacedDigit()
                Text("minutes left").font(.callout).foregroundColor(.secondary)
            }
        }
    }

    private var nameButton: some View {
        Button {
            newName = share.name
            renaming = true
        } label: {
            HStack(spacing: 5) {
                Text(share.name).fontWeight(.semibold).lineLimit(1)
                Image(systemName: "pencil").foregroundColor(.accentColor)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Change the name other devices see")
        .popover(isPresented: $renaming, arrowEdge: .bottom) { renameForm }
    }

    private var renameForm: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Name in Quick Share").font(.headline)
            Text("Separate from your TerraLink name.").note()
            HStack {
                TextField("Name", text: $newName).onSubmit(save)
                Button("Save", action: save).keyboardShortcut(.defaultAction)
            }
        }
        .padding(14)
        .frame(width: 300)
    }

    private func save() {
        share.rename(newName)
        renaming = false
    }
}

private struct RecentRow: View {
    @EnvironmentObject private var share: QuickShareModel
    let r: QuickShareModel.Record

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: r.problem != nil ? "exclamationmark.triangle" : r.sent ? "arrow.up" : "arrow.down")
                .font(.body.weight(.semibold))
                .foregroundColor(.white)
                .frame(width: 34, height: 34)
                .background(r.problem != nil ? bad : r.sent ? Color(red: 0, green: 0.38, blue: 0.8) : good, in: RoundedRectangle(cornerRadius: 8))
                .accessibilityLabel(r.sent ? "Sent" : "Received")
            VStack(alignment: .leading, spacing: 1) {
                Text(fileNames(r.files)).lineLimit(1).truncationMode(.middle)
                Text("\(r.sent ? "To" : "From") \(r.device) · \(r.date.formatted(date: .abbreviated, time: .shortened))")
                    .font(.callout).foregroundColor(.secondary).lineLimit(1)
                if let p = r.problem { Text(p).font(.callout).foregroundColor(.orange).lineLimit(2) }
            }
            Spacer(minLength: 8)
            if r.sent, r.sources?.isEmpty == false || r.text != nil {
                button(r.problem == nil ? "Resend" : "Retry") { share.resend(r) }
            } else if r.text != nil {
                button("Show") { share.showText(r) }
            } else if r.saved.count == 1 {
                button("Open") { share.openFile(r.saved[0]) }
            } else if !r.saved.isEmpty {
                button("Show in Finder") { share.show(r.saved) }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
    }

    private func button(_ text: String, action: @escaping () -> Void) -> some View {
        Button(text, action: action).buttonStyle(Big(look: .soft, small: true)).fixedSize()
    }
}

// MARK: - Send

private struct SendPage: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        if let text = share.pickedText { TextCard(text: text) } else { files }
        HStack(alignment: .top, spacing: 16) {
            devices
            if let code = share.code { scan(code) }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private var files: some View {
        Card {
            Rows(items: share.picked) { f in
                HStack(spacing: 12) {
                    Text(f.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 8)
                    Text(size(f.size)).foregroundColor(.secondary).monospacedDigit()
                    Button { share.unpick(f) } label: { Image(systemName: "xmark").padding(4).contentShape(Rectangle()) }
                        .buttonStyle(.plain)
                        .foregroundColor(.secondary)
                        .help("Remove")
                        .accessibilityLabel("Remove \(f.url.lastPathComponent)")
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
            }
            Divider()
            HStack {
                Text("\(count(share.picked.count)) · \(size(share.picked.reduce(0) { $0 + $1.size }))").fontWeight(.semibold)
                Spacer()
                Button("Add Files…") { share.chooseFiles() }.buttonStyle(.plain).foregroundColor(.accentColor)
            }
            .padding(14)
        }
    }

    private var devices: some View {
        Card {
            VStack(alignment: .leading, spacing: 16) {
                HStack(spacing: 8) {
                    Text("Click a device").font(.headline)
                    Spacer()
                    ProgressView().controlSize(.small)
                    Text("Looking…").foregroundColor(.secondary)
                }
                if share.devices.isEmpty {
                    Text("Devices on the same Wi-Fi appear here. On a computer, turn on receiving first.").note()
                }
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 96), alignment: .top)], spacing: 16) {
                    ForEach(share.devices, id: \.id) { d in
                        Button { share.send(to: d) } label: {
                            VStack(spacing: 8) {
                                DeviceCircle(kind: d.kind, side: 68)
                                Text(d.name).fontWeight(.medium).lineLimit(2).multilineTextAlignment(.center)
                            }
                            .frame(maxWidth: .infinity)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Send to \(d.name)")
                    }
                }
                Spacer(minLength: 0)
                Text("Both devices need the same Wi-Fi.").note()
            }
            .padding(18)
            .frame(maxHeight: .infinity, alignment: .top)
        }
    }

    private func scan(_ code: [[Bool]]) -> some View {
        Card {
            VStack(spacing: 6) {
                QrCode(squares: code).frame(width: 180, height: 180).padding(.bottom, 4)
                Text("Sending to a phone?").font(.headline)
                Text("Scan this with its camera. Phones usually appear only after that.").note().multilineTextAlignment(.center)
            }
            .padding(18)
            .frame(maxHeight: .infinity, alignment: .top)
        }
        .frame(width: 236)
    }
}

/// The text to send: how it starts, and all of it to change.
private struct TextCard: View {
    @EnvironmentObject private var share: QuickShareModel
    let text: String
    @State private var editing = false

    var body: some View {
        let about = quickShareDescribe(text: text)
        Card {
            HStack(spacing: 12) {
                Image(systemName: about.link ? "link" : "text.alignleft")
                    .font(.title3)
                    .foregroundColor(.secondary)
                    .frame(width: 40, height: 40)
                    .background(Color.primary.opacity(0.07), in: RoundedRectangle(cornerRadius: 9))
                VStack(alignment: .leading, spacing: 1) {
                    Text(about.link ? about.title : "Text").fontWeight(.semibold).lineLimit(1).truncationMode(.middle)
                    Text(about.link ? "Link" : about.title).font(.callout).foregroundColor(.secondary)
                }
                Spacer(minLength: 8)
                Button(editing ? "Done" : "Edit") { editing.toggle() }.buttonStyle(.plain).foregroundColor(.accentColor)
            }
            .padding(14)
            Divider()
            if editing {
                TextEditor(text: Binding(get: { text }, set: { share.editText($0) }))
                    .font(.body)
                    .frame(height: 150)
                    .padding(10)
                    .accessibilityLabel("Text to send")
            } else {
                Text(start(of: text.trimmingCharacters(in: .whitespacesAndNewlines), 1_000)).lineLimit(5).padding(14)
            }
        }
    }
}

/// Always dark on white, with the empty border that scanners need.
private struct QrCode: View {
    let squares: [[Bool]]

    var body: some View {
        Canvas { context, area in
            let border = 3
            let side = min(area.width, area.height) / CGFloat(squares.count + 2 * border)
            var dark = Path()
            for (y, row) in squares.enumerated() {
                for (x, on) in row.enumerated() where on {
                    dark.addRect(CGRect(x: CGFloat(x + border) * side, y: CGFloat(y + border) * side, width: side, height: side))
                }
            }
            // One path, so no hairlines show between squares.
            context.fill(dark, with: .color(.black))
        }
        .background(Color.white)
        .cornerRadius(6)
        .accessibilityLabel("Quick Share QR code")
    }
}

// MARK: - A transfer

/// Connecting, then the code: the same on both sides, with other buttons.
private struct AskPage: View {
    @EnvironmentObject private var share: QuickShareModel
    let t: QuickShareModel.Transfer

    var body: some View {
        VStack(spacing: 0) {
            DeviceCircle(kind: t.kind, side: 84)
            BigTitle(t.sending ? "Sending to \(t.device)" : "\(t.device) wants to send you \(whatIsSent(t))")
            Text(t.text?.title ?? "\(fileNames(t.files.map(\.name))) · \(size(t.total))")
                .foregroundColor(.secondary).multilineTextAlignment(.center).lineLimit(3).padding(.top, 6)
            if let code = t.code {
                HStack(spacing: 10) {
                    ForEach(Array(code.enumerated()), id: \.offset) { _, digit in
                        Text(String(digit)).font(.system(size: 36, weight: .bold))
                            .frame(width: 54, height: 68)
                            .background(cardColor, in: RoundedRectangle(cornerRadius: 12))
                            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.primary.opacity(0.1)))
                    }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Code \(code)")
                .padding(.top, 26)
                Text("Continue only if the other device shows the same code.").multilineTextAlignment(.center).padding(.top, 14)
            }
            Group {
                if t.sending || t.step == .moving {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(status).foregroundColor(.secondary)
                    }
                    Button("Cancel") { share.cancel() }.buttonStyle(Big(look: .plain)).padding(.top, 14)
                } else {
                    HStack(spacing: 10) {
                        Button("Decline") { share.answer(false) }.buttonStyle(Big(look: .plain))
                        Button("Accept") { share.answer(true) }.buttonStyle(Big(look: .main))
                    }
                }
            }
            .padding(.top, 26)
        }
    }

    private var status: String {
        switch t.step {
        case .moving: return t.sending ? "Sending…" : "Receiving…"
        case .connecting: return "Connecting…"
        default: return "Waiting for an answer…"
        }
    }
}

private struct MovingPage: View {
    @EnvironmentObject private var share: QuickShareModel
    let t: QuickShareModel.Transfer

    var body: some View {
        VStack(spacing: 0) {
            Text("\(t.sending ? "To" : "From") \(t.device)").font(.headline).multilineTextAlignment(.center)
            ZStack {
                Ring(part: t.part)
                VStack(spacing: 0) {
                    // Rounded down: 100% only when all of it is there.
                    Text("\(Int(t.part * 100))%").font(.system(size: 44, weight: .bold)).monospacedDigit()
                    Text("\(size(t.doneBytes)) of \(size(t.total))").font(.callout).foregroundColor(.secondary).monospacedDigit()
                }
            }
            .frame(width: 200, height: 200)
            .padding(.top, 16)
            Text(t.timeLeft ?? "Starting…").font(.title3.weight(.semibold)).padding(.top, 16)
            if t.bytesPerSec > 0 { Text("\(size(t.bytesPerSec))/s").foregroundColor(.secondary).monospacedDigit() }
            if t.slowWifi { Text(slowWifiHint).note().multilineTextAlignment(.center).padding(.top, 6) }
            FileList(names: t.files.map(\.name)) { i in
                let done = t.filesDone
                Text(i < done ? "Done" : i == done ? "Now" : "Next")
                    .fontWeight(.medium)
                    .foregroundColor(i < done ? .green : i == done ? .accentColor : .secondary)
            }
            Text("You can leave this page.").note().padding(.top, 18)
            Button("Cancel") { share.cancel() }.buttonStyle(Big(look: .plain)).padding(.top, 10)
        }
    }
}

private struct DonePage: View {
    @EnvironmentObject private var share: QuickShareModel
    let t: QuickShareModel.Transfer

    var body: some View {
        VStack(spacing: 0) {
            BigMark(symbol: "checkmark", color: good)
            BigTitle(t.sending ? "Sent" : "Saved to Downloads")
            Text("\(t.text == nil ? "\(count(t.files.count)) · \(size(t.total))" : summary(t)) · \(t.sending ? "To" : "From") \(t.device)")
                .foregroundColor(.secondary).multilineTextAlignment(.center).padding(.top, 6)
            FileList(names: t.sending ? t.files.map(\.name) : t.saved.map(\.name)) { i in
                if !t.sending, t.saved.indices.contains(i) {
                    Button("Open") { share.openFile(t.saved[i].place) }
                        .buttonStyle(.plain).foregroundColor(.accentColor)
                        .accessibilityLabel("Open \(t.saved[i].name)")
                }
            }
            HStack(spacing: 10) {
                if t.sending {
                    Button("Send to another device") { share.sendToAnother() }.buttonStyle(Big(look: .soft))
                } else {
                    Button("Show in Finder") { share.show(t.saved.map(\.place)) }.buttonStyle(Big(look: .soft))
                }
                Button("Done") { share.dismissTransfer() }.buttonStyle(Big(look: .main)).keyboardShortcut(.defaultAction)
            }
            .padding(.top, 22)
        }
    }
}

/// A received text or link: nothing is copied or opened before the person says so.
private struct TextPage: View {
    @EnvironmentObject private var share: QuickShareModel
    let device: String
    let text: String
    @State private var copied = false
    /// More would only make the page slow.
    private let most = 20_000

    var body: some View {
        let link = quickShareDescribe(text: text).link
        let whole = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let shown = start(of: whole, most)
        VStack(spacing: 0) {
            BigTitle("\(link ? "Link" : "Text") from \(device)")
            Card {
                Text(MessageLinks.detect(shown).text).font(.title3).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true).padding(18)
            }
            .padding(.top, 20)
            if shown.count < whole.count {
                Text("Only the beginning is shown. Copy takes all of it.").note().padding(.top, 8)
            }
            HStack(spacing: 10) {
                Button(copied ? "Copied" : "Copy") {
                    MessageLinks.copy(link ? whole : text)
                    copied = true
                }
                .buttonStyle(Big(look: link ? .soft : .main))
                if link { Button("Open link") { open(whole) }.buttonStyle(Big(look: .main)) }
            }
            .padding(.top, 22)
            Button("Done") { share.dismissTransfer() }.buttonStyle(Big(look: .plain)).keyboardShortcut(.cancelAction).padding(.top, 10)
        }
    }

    private func open(_ address: String) {
        if let url = URL(string: address), NSWorkspace.shared.open(url) { return }
        share.problem = "This address can't be opened. Copy it instead."
    }
}

private struct FailedPage: View {
    @EnvironmentObject private var share: QuickShareModel
    let t: QuickShareModel.Transfer
    let why: String
    let network: Bool

    var body: some View {
        VStack(spacing: 0) {
            BigMark(symbol: network ? "wifi.slash" : "exclamationmark", color: bad)
            BigTitle(what)
            if let more { Text(more).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true).padding(.top, 8) }
            if network {
                Card {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("What helps").font(.headline)
                        Text("Keep both devices on the same Wi-Fi, closer to the router.")
                        if t.slowWifi { Text(slowWifiHint).fixedSize(horizontal: false, vertical: true) }
                    }
                    .padding(16)
                }
                .padding(.top, 22)
            }
            Group {
                if t.sending {
                    Button("Try again") { share.retry() }
                } else {
                    Button("Done") { share.dismissTransfer() }
                }
            }
            .buttonStyle(Big(look: .main))
            .keyboardShortcut(.defaultAction)
            .padding(.top, 22)
        }
    }

    /// The first sentence says what happened, the rest what to do.
    private var what: String {
        let first = why.range(of: ". ").map { String(why[..<$0.lowerBound]) } ?? why
        return first.hasSuffix(".") ? String(first.dropLast()) : first
    }

    private var more: String? {
        let percent = Int(t.part * 100)
        if t.text == nil, 1..<100 ~= percent { return "It stopped at \(percent)%, so the files have to be sent again from the beginning." }
        return why.range(of: ". ").map { String(why[$0.upperBound...]) }
    }
}

private let slowWifiHint = "This Mac is on slower 2.4 GHz Wi-Fi. A 5 GHz network is faster for big files."

/// Over the chat or map while Quick Share isn't showing, so a question isn't missed.
struct QuickShareBanner: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        if !share.open, let t = share.request {
            HStack(spacing: 10) {
                Image(systemName: t.kind.symbol)
                Text("\(t.device) wants to send you \(whatIsSent(t))").lineLimit(1)
                Button("Show") { share.open = true }.buttonStyle(.borderedProminent)
            }
            .padding(10)
            .background(.regularMaterial)
            .cornerRadius(8)
            .shadow(radius: 4)
            .padding()
        }
    }
}

// MARK: - Shared bits

/// White on these reads well in both themes.
private let good = Color(red: 0.12, green: 0.48, blue: 0.22)
private let bad = Color(red: 0.70, green: 0.28, blue: 0)
private let cardColor = Color(nsColor: .controlBackgroundColor)

private struct Big: ButtonStyle {
    enum Look { case main, soft, plain, onColor }
    let look: Look
    var small = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(small ? .body.weight(.semibold) : .title3.weight(.semibold))
            .foregroundColor(look == .main ? .white : look == .plain ? .primary : .accentColor)
            .padding(.horizontal, small ? 14 : 16)
            .padding(.vertical, small ? 7 : 11)
            .frame(maxWidth: small ? nil : .infinity)
            .background(fill, in: RoundedRectangle(cornerRadius: small ? 8 : 11))
            .contentShape(Rectangle())
            .opacity(configuration.isPressed ? 0.7 : 1)
    }

    private var fill: Color {
        switch look {
        case .main: return .accentColor
        case .soft: return .accentColor.opacity(0.15)
        case .plain: return .primary.opacity(0.1)
        case .onColor: return .white
        }
    }
}

private struct BigTitle: View {
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text).font(.title2.bold()).multilineTextAlignment(.center).lineLimit(4)
            .fixedSize(horizontal: false, vertical: true).padding(.top, 16)
    }
}

private struct BigMark: View {
    let symbol: String
    let color: Color

    var body: some View {
        Image(systemName: symbol).font(.system(size: 42, weight: .semibold)).foregroundColor(.white)
            .frame(width: 96, height: 96).background(color, in: Circle()).accessibilityHidden(true)
    }
}

private struct DeviceCircle: View {
    let kind: QuickShareKind
    let side: CGFloat

    var body: some View {
        Image(systemName: kind.symbol).font(.system(size: side * 0.4)).foregroundColor(.accentColor)
            .frame(width: side, height: side).background(Color.accentColor.opacity(0.14), in: Circle()).accessibilityHidden(true)
    }
}

/// `part` from 0 to 1, clockwise from the top.
private struct Ring: View {
    let part: Double

    var body: some View {
        ZStack {
            Circle().fill(cardColor)
            Circle().strokeBorder(Color.accentColor.opacity(0.18), lineWidth: 14)
            Circle().inset(by: 7).trim(from: 0, to: part)
                .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 14, lineCap: .round))
                .rotationEffect(.degrees(-90))
                .opacity(part > 0 ? 1 : 0)
                .animation(.linear(duration: 0.25), value: part)
        }
    }
}

private struct Card<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(cardColor, in: RoundedRectangle(cornerRadius: 14))
            .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Color.primary.opacity(0.1)))
    }
}

/// With a line between each two.
private struct Rows<Item: Identifiable, Row: View>: View {
    let items: [Item]
    @ViewBuilder let row: (Item) -> Row

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(items) { item in
                if item.id != items.first?.id { Divider() }
                row(item)
            }
        }
    }
}

private struct FileList<Trailing: View>: View {
    /// Hundreds of rows would only slow the page down.
    private let most = 50
    let names: [String]
    @ViewBuilder let trailing: (Int) -> Trailing

    var body: some View {
        if !names.isEmpty {
            Card {
                ForEach(Array(names.prefix(most).enumerated()), id: \.offset) { i, name in
                    if i > 0 { Divider() }
                    HStack {
                        Text(name).lineLimit(1).truncationMode(.middle)
                        Spacer(minLength: 8)
                        trailing(i)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                }
                if names.count > most { Text("and \(names.count - most) more").note().padding(14) }
            }
            .padding(.top, 20)
        }
    }
}

private extension View {
    func note() -> some View {
        font(.callout).foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
    }
}

private extension QuickShareKind {
    var symbol: String {
        switch self {
        case .phone: return "iphone"
        case .tablet: return "ipad"
        case .laptop: return "laptopcomputer"
        case .unknown: return "questionmark"
        }
    }
}

/// "1 file" or "3 files".
private func count(_ n: Int) -> String { n == 1 ? "1 file" : "\(n) files" }

private func size(_ bytes: UInt64) -> String {
    ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
}

private func start(of text: String, _ most: Int) -> String { String(text.prefix(most)) }
