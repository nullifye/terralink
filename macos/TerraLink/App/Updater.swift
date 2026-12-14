import AppKit
import Foundation

/// Checks GitHub Releases for a newer TerraLink and downloads the DMG to ~/Downloads.
/// The app is sandboxed, so it can't replace itself: it opens the DMG and the user drags the new
/// TerraLink into Applications.
@MainActor
final class Updater: NSObject, ObservableObject {
    static let repo = "nullifye/terralink"
    private static let api = URL(string: "https://api.github.com/repos/\(repo)/releases/latest")!
    private static let checkInterval: TimeInterval = 24 * 60 * 60

    struct Release: Equatable, Codable {
        let version: String
        let notes: String
        let pageURL: URL
        let dmgURL: URL
        let dmgName: String
        let size: Int64
    }

    enum State: Equatable {
        case idle
        case checking
        case upToDate(String)
        case available(Release)
        case downloading(Release, Double)
        case downloaded(Release, URL)
        case failed(String, Release?)

        var release: Release? {
            switch self {
            case .available(let r), .downloading(let r, _), .downloaded(let r, _): return r
            case .failed(_, let r): return r
            default: return nil
            }
        }
    }

    @Published private(set) var state: State = .idle
    @Published var showSheet = false
    @Published var autoCheck: Bool = UserDefaults.standard.object(forKey: "updates.auto") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(autoCheck, forKey: "updates.auto")
            if autoCheck { checkIfDue() }
        }
    }
    /// Version whose toolbar button the user dismissed (Settings and the menu still offer it).
    @Published private(set) var dismissed: String = UserDefaults.standard.string(forKey: "updates.dismissed") ?? ""

    var currentVersion: String { DeviceInfo.appVersion }

    private var task: Task<Void, Never>?
    private var download: URLSessionDownloadTask?
    private var progressObservation: NSKeyValueObservation?

    // MARK: - Checking

    /// Quiet check at most every 24 h; failures (e.g. off-grid) are ignored.
    func checkIfDue() {
        guard autoCheck, task == nil, download == nil else { return }
        switch state {
        case .idle, .upToDate, .failed: break
        default: return
        }
        let last = UserDefaults.standard.double(forKey: "updates.lastCheck")
        if Date().timeIntervalSince1970 - last < Self.checkInterval {
            restoreCached()
            return
        }
        check(manual: false)
    }

    /// "Check for Updates…": always shows the result.
    func check(manual: Bool = true) {
        guard task == nil, download == nil else { return }
        if manual { state = .checking }
        task = Task { [weak self] in
            guard let self else { return }
            defer { self.task = nil }
            do {
                let release = try await Self.fetchLatest()
                UserDefaults.standard.set(Date().timeIntervalSince1970, forKey: "updates.lastCheck")
                if let release, let data = try? JSONEncoder().encode(release) {
                    UserDefaults.standard.set(data, forKey: "updates.latest")
                } else {
                    UserDefaults.standard.removeObject(forKey: "updates.latest")
                }
                self.state = self.state(for: release)
                NSLog("TerraLinkUpdater: latest=%@ current=%@", release?.version ?? "none", self.currentVersion)
            } catch {
                NSLog("TerraLinkUpdater: check failed: %@", String(describing: error))
                self.state = manual ? .failed(Self.describe(error), nil) : .idle
            }
        }
    }

    func dismiss(_ version: String) {
        dismissed = version
        UserDefaults.standard.set(version, forKey: "updates.dismissed")
    }

    private func restoreCached() {
        guard state == .idle,
              let data = UserDefaults.standard.data(forKey: "updates.latest"),
              let release = try? JSONDecoder().decode(Release.self, from: data) else { return }
        state = state(for: release)
    }

    private func state(for release: Release?) -> State {
        guard let r = release else { return .upToDate(currentVersion) }
        guard Self.compare(r.version, currentVersion) > 0 else { return .upToDate(r.version) }
        if let file = Self.downloadedFile(r) { return .downloaded(r, file) }
        return .available(r)
    }

    private static func fetchLatest() async throws -> Release? {
        var req = URLRequest(url: api, timeoutInterval: 15)
        req.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        req.setValue("TerraLink-macOS", forHTTPHeaderField: "User-Agent")
        let (data, response) = try await URLSession.shared.data(for: req)
        switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
        case 200: break
        case 404: return nil // no release published yet
        case 403, 429: throw UpdateError("GitHub is rate-limiting update checks; try again later")
        case let code: throw UpdateError("GitHub returned HTTP \(code)")
        }
        return try parse(data)
    }

    nonisolated static func parse(_ data: Data) throws -> Release? {
        struct Asset: Decodable { let name: String; let browser_download_url: URL; let size: Int64 }
        struct Payload: Decodable { let tag_name: String; let body: String?; let html_url: URL; let assets: [Asset] }
        let p = try JSONDecoder().decode(Payload.self, from: data)
        let version = p.tag_name.hasPrefix("v") ? String(p.tag_name.dropFirst()) : p.tag_name
        guard !version.isEmpty, let dmg = p.assets.first(where: { $0.name.hasSuffix("-macOS.dmg") }) else { return nil }
        return Release(version: version, notes: (p.body ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                       pageURL: p.html_url, dmgURL: dmg.browser_download_url, dmgName: dmg.name, size: dmg.size)
    }

    /// Compares dotted numeric versions ("0.4.10" > "0.4.9"); missing parts count as 0.
    nonisolated static func compare(_ a: String, _ b: String) -> Int {
        func parts(_ v: String) -> [Int] {
            let s = v.hasPrefix("v") ? String(v.dropFirst()) : v
            return s.split(whereSeparator: { ".-+".contains($0) }).map { Int($0.prefix(while: \.isNumber)) ?? 0 }
        }
        let x = parts(a), y = parts(b)
        for i in 0..<max(x.count, y.count) {
            let l = i < x.count ? x[i] : 0, r = i < y.count ? y[i] : 0
            if l != r { return l < r ? -1 : 1 }
        }
        return 0
    }

    // MARK: - Downloading

    nonisolated private static var downloadsDir: URL {
        FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)[0]
    }

    nonisolated private static func downloadedFile(_ r: Release) -> URL? {
        let url = downloadsDir.appendingPathComponent(r.dmgName)
        let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.int64Value
        return size == r.size ? url : nil
    }

    func startDownload() {
        guard let release = state.release, download == nil else { return }
        state = .downloading(release, 0)
        let t = URLSession.shared.downloadTask(with: release.dmgURL) { [weak self] tmp, response, error in
            // Move the file before this callback returns (the temp file is deleted afterwards).
            let result: Result<URL, Error>
            if let error {
                result = .failure(error)
            } else if let tmp, (response as? HTTPURLResponse)?.statusCode == 200 {
                do {
                    let dest = Self.downloadsDir.appendingPathComponent(release.dmgName)
                    try? FileManager.default.removeItem(at: dest)
                    try FileManager.default.moveItem(at: tmp, to: dest)
                    let size = (try FileManager.default.attributesOfItem(atPath: dest.path)[.size] as? NSNumber)?.int64Value
                    if release.size > 0, size != release.size { throw UpdateError("Download was incomplete") }
                    result = .success(dest)
                } catch {
                    result = .failure(error)
                }
            } else {
                result = .failure(UpdateError("Download failed (HTTP \((response as? HTTPURLResponse)?.statusCode ?? 0))"))
            }
            Task { @MainActor in self?.finishDownload(release, result) }
        }
        progressObservation = t.progress.observe(\.fractionCompleted) { [weak self] p, _ in
            let f = p.fractionCompleted
            Task { @MainActor in
                guard let self, case .downloading(let r, let old) = self.state, f - old >= 0.01 || f >= 1 else { return }
                self.state = .downloading(r, f)
            }
        }
        download = t
        t.resume()
    }

    private func finishDownload(_ release: Release, _ result: Result<URL, Error>) {
        progressObservation = nil
        download = nil
        switch result {
        case .success(let file):
            state = .downloaded(release, file)
            // Show the install steps; "Quit & Open Installer" there opens the DMG and quits.
            showSheet = true
        case .failure(let error):
            state = .failed(Self.describe(error), release)
        }
    }

    func cancelDownload() {
        download?.cancel()
    }

    /// Mounts the DMG in Finder so the user can drag TerraLink into Applications.
    func openInstaller() {
        guard case .downloaded(_, let file) = state else { return }
        NSWorkspace.shared.open(file)
    }

    func revealInFinder() {
        guard case .downloaded(_, let file) = state else { return }
        NSWorkspace.shared.activateFileViewerSelecting([file])
    }

    private static func describe(_ error: Error) -> String {
        if let e = error as? UpdateError { return e.message }
        let ns = error as NSError
        if ns.domain == NSURLErrorDomain {
            switch ns.code {
            case NSURLErrorNotConnectedToInternet, NSURLErrorCannotFindHost, NSURLErrorDNSLookupFailed:
                return "No internet connection. Updates need internet; messaging doesn't."
            case NSURLErrorTimedOut: return "GitHub didn't answer in time"
            case NSURLErrorCancelled: return "Download cancelled"
            default: break
            }
        }
        return ns.localizedDescription
    }
}

struct UpdateError: Error {
    let message: String
    init(_ message: String) { self.message = message }
}
