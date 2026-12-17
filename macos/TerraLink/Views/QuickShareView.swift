import SwiftUI

/// Quick Share: the same parts, in the same order and words, as in the Android and Windows apps.
struct QuickShareView: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                header
                if let t = share.transfer { TransferCard(t: t) }
                ReceiveCard()
                SendCard()
                HistoryCard()
            }
            .padding(20)
            .frame(maxWidth: 620)
            .frame(maxWidth: .infinity)
        }
        .alert("Quick Share", isPresented: Binding(get: { share.problem != nil }, set: { if !$0 { share.problem = nil } })) {
            Button("OK") { share.problem = nil }
        } message: {
            Text(share.problem ?? "")
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Quick Share").font(.title2.bold())
            Text("Send files to nearby phones and computers, or get files from them. They don't need TerraLink, and the files don't go over the internet.")
                .foregroundColor(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

// MARK: - Receive

private struct ReceiveCard: View {
    @EnvironmentObject private var share: QuickShareModel
    @State private var renaming = false
    @State private var newName = ""

    var body: some View {
        Card {
            HStack {
                Label("Receive", systemImage: "tray.and.arrow.down").font(.headline)
                Spacer()
                Toggle("Receive", isOn: Binding(get: { share.receivingUntil != nil }, set: { share.setReceiving($0) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
            }
            HStack(spacing: 4) {
                Text("This device's name:").foregroundColor(.secondary)
                Button {
                    newName = share.name
                    renaming = true
                } label: {
                    HStack(spacing: 4) {
                        Text(share.name).fontWeight(.medium)
                        Image(systemName: "pencil").font(.caption).foregroundColor(.secondary)
                    }
                }
                .buttonStyle(.plain)
                .help("Change the name other devices see")
                .disabled(share.busy)
                .popover(isPresented: $renaming, arrowEdge: .bottom) { renameForm }
            }
            if let until = share.receivingUntil {
                TimelineView(.periodic(from: .now, by: 10)) { now in
                    let minutes = max(1, Int((until.timeIntervalSince(now.date) / 60).rounded(.up)))
                    Text("Visible for \(minutes) more \(minutes == 1 ? "minute" : "minutes"). Anyone on the same Wi-Fi can see this name.")
                }
                .note()
                Text("On the other device, share a file, choose Quick Share and pick this name. You'll be asked before anything is saved to Downloads.")
                    .note()
            } else {
                Text("Turn on to let nearby devices find this one for 10 minutes.").note()
            }
        }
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

// MARK: - Send

private struct SendCard: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        Card {
            HStack {
                Label("Send", systemImage: "paperplane").font(.headline)
                Spacer()
                Button(share.picked.isEmpty ? "Choose Files…" : "Add Files…") { share.chooseFiles() }
                    .disabled(share.busy)
            }
            if share.picked.isEmpty {
                Text("Choose files first, up to 4 GB each. Then pick a device, or scan a code with it.").note()
            } else {
                files
                Divider()
                HStack(alignment: .top, spacing: 20) {
                    nearby.frame(maxWidth: .infinity, alignment: .leading)
                    if let code = share.code { scan(code) }
                }
            }
        }
    }

    private var files: some View {
        VStack(spacing: 4) {
            ForEach(share.picked) { f in
                HStack {
                    Image(systemName: "doc").foregroundColor(.secondary)
                    Text(f.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Text(size(f.size)).foregroundColor(.secondary).monospacedDigit()
                    Button { share.unpick(f) } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.plain)
                        .foregroundColor(.secondary)
                        .help("Remove")
                        .accessibilityLabel("Remove \(f.url.lastPathComponent)")
                        .disabled(share.busy)
                }
            }
        }
    }

    private var nearby: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Nearby devices").font(.subheadline.weight(.semibold))
            if share.devices.isEmpty {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Looking…").foregroundColor(.secondary)
                }
            }
            ForEach(share.devices, id: \.id) { d in
                Button { share.send(to: d) } label: {
                    HStack {
                        Image(systemName: d.kind.symbol).frame(width: 18)
                        Text(d.name).lineLimit(1)
                        Spacer()
                        Text("Send").foregroundColor(.accentColor)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(8)
                .background(Color.primary.opacity(0.05))
                .cornerRadius(6)
                .disabled(share.busy)
            }
            Text("Put both devices on the same Wi-Fi. Phones usually appear only after they scan the code.").note()
        }
    }

    private func scan(_ code: [[Bool]]) -> some View {
        VStack(spacing: 6) {
            QrCode(squares: code)
                .frame(width: 170, height: 170)
                .opacity(share.busy ? 0.2 : 1)
            Text("Scan with the phone's camera").font(.caption).foregroundColor(.secondary)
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

private struct TransferCard: View {
    @EnvironmentObject private var share: QuickShareModel
    let t: QuickShareModel.Transfer

    var body: some View {
        Card {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: t.kind.symbol).font(.title2).frame(width: 28)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.headline)
                    Text("\(fileNames(t.files.map(\.name))) · \(size(t.total))")
                        .foregroundColor(.secondary)
                        .lineLimit(2)
                }
                Spacer()
                if !t.active {
                    Button { share.dismissTransfer() } label: { Image(systemName: "xmark") }
                        .buttonStyle(.borderless)
                        .help("Close")
                        .accessibilityLabel("Close")
                }
            }
            switch t.step {
            case .connecting:
                HStack { ProgressView().controlSize(.small); Text("Connecting…"); Spacer(); cancel }
            case .asking:
                asking
            case .moving:
                ProgressView(value: Double(min(t.doneBytes, t.total)), total: Double(max(t.total, 1)))
                HStack {
                    Text(progress).monospacedDigit().foregroundColor(.secondary)
                    Spacer()
                    cancel
                }
            case .done:
                HStack {
                    Label(t.sending ? "Sent" : "Saved to Downloads", systemImage: "checkmark.circle.fill").foregroundColor(.green)
                    Spacer()
                    if !t.saved.isEmpty {
                        if t.saved.count == 1 { Button("Open") { share.openFile(t.saved[0]) } }
                        Button("Show in Finder") { share.show(t.saved) }
                    }
                }
            case .failed(let why):
                Label(why, systemImage: "exclamationmark.triangle.fill").foregroundColor(.orange)
            }
        }
    }

    @ViewBuilder
    private var asking: some View {
        HStack(alignment: .center) {
            if let code = t.code {
                VStack(alignment: .leading, spacing: 2) {
                    Text(code).font(.system(size: 26, weight: .semibold, design: .monospaced)).textSelection(.enabled)
                    Text("Check that the other device shows the same code.").note()
                }
            }
            Spacer()
            if t.sending {
                Text("Waiting for an answer…").foregroundColor(.secondary)
                cancel
            } else {
                Button("Decline") { share.answer(false) }
                Button("Accept") { share.answer(true) }.buttonStyle(.borderedProminent)
            }
        }
    }

    private var cancel: some View {
        Button("Cancel") { share.cancel() }
    }

    private var title: String {
        switch t.step {
        case .asking where !t.sending: return "\(t.device) wants to send you \(t.files.count == 1 ? "a file" : "\(t.files.count) files")"
        default: return t.sending ? "To \(t.device)" : "From \(t.device)"
        }
    }

    private var progress: String {
        var s = "\(size(t.doneBytes)) of \(size(t.total))"
        if t.bytesPerSec > 0 { s += " · \(size(t.bytesPerSec))/s" }
        return s
    }
}

/// Over the chat or map while Quick Share isn't showing, so a question isn't missed.
struct QuickShareBanner: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        if !share.open, let t = share.request {
            HStack(spacing: 10) {
                Image(systemName: t.kind.symbol)
                Text("\(t.device) wants to send you \(t.files.count == 1 ? "a file" : "\(t.files.count) files")").lineLimit(1)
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

// MARK: - History

private struct HistoryCard: View {
    @EnvironmentObject private var share: QuickShareModel

    var body: some View {
        if !share.history.isEmpty {
            Card {
                HStack {
                    Label("History", systemImage: "clock").font(.headline)
                    Spacer()
                    Button("Clear") { share.clearHistory() }
                }
                ForEach(share.history) { r in
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: r.sent ? "arrow.up" : "arrow.down").foregroundColor(.secondary).frame(width: 16)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(fileNames(r.files)).lineLimit(1).truncationMode(.middle)
                            Text("\(r.sent ? "To" : "From") \(r.device) · \(size(r.bytes)) · \(r.date.formatted(date: .abbreviated, time: .shortened))")
                                .font(.caption).foregroundColor(.secondary)
                            if let p = r.problem { Text(p).font(.caption).foregroundColor(.orange) }
                        }
                        Spacer()
                        if !r.saved.isEmpty {
                            Button { share.show(r.saved) } label: { Image(systemName: "folder") }
                                .buttonStyle(.borderless)
                                .help("Show in Finder")
                                .accessibilityLabel("Show in Finder")
                        }
                    }
                }
            }
        }
    }
}

// MARK: - Shared bits

private struct Card<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 10) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)
            .background(Color.primary.opacity(0.04))
            .cornerRadius(10)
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
        case .unknown: return "questionmark.circle"
        }
    }
}

private func size(_ bytes: UInt64) -> String {
    ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
}

private func fileNames(_ names: [String]) -> String {
    switch names.count {
    case 0: return "No files"
    case 1: return names[0]
    default: return "\(names[0]) and \(names.count - 1) more"
    }
}
