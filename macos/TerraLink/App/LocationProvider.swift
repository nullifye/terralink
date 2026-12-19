import CoreLocation

/// The Mac's position, for "Share my location" in the Emergency Channel. A Mac has no GPS: Core
/// Location works it out from nearby Wi-Fi, which usually needs the internet, so off-grid it may
/// have no answer. Location is asked for only when someone taps the pin.
@MainActor
final class LocationProvider: NSObject, CLLocationManagerDelegate {
    static let shared = LocationProvider()

    enum Failure: Error {
        case denied, unavailable, cancelled
    }

    private let manager = CLLocationManager()
    private var waiting: CheckedContinuation<CLLocation, Error>?
    private var timeout: Task<Void, Never>?
    private var lastFix: CLLocation?

    enum Access { case allowed, ask, denied }
    var onAccessChange: (() -> Void)?

    var access: Access {
        switch manager.authorizationStatus {
        case .notDetermined: return .ask
        case .denied, .restricted: return .denied
        default: return .allowed
        }
    }

    func ask() { manager.requestWhenInUseAuthorization() }

    override private init() {
        super.init()
        manager.delegate = self
        manager.desiredAccuracy = kCLLocationAccuracyBest
    }

    /// A fix no older than 10 minutes, for "1.2 km NE of you". Never asks.
    var recent: CLLocation? {
        guard let l = lastFix ?? authorizedCached, -l.timestamp.timeIntervalSinceNow <= 600 else { return nil }
        return l
    }

    private var authorized: Bool { access == .allowed }

    private var authorizedCached: CLLocation? { authorized ? manager.location : nil }

    /// A good fix from the last two minutes, without waiting for one.
    var fresh: CLLocation? {
        guard let l = authorizedCached, -l.timestamp.timeIntervalSinceNow <= 120,
              l.horizontalAccuracy >= 0, l.horizontalAccuracy <= 100 else { return nil }
        return l
    }

    /// A current fix: a fresh, accurate cached one, or a new one within 30 seconds.
    func current() async throws -> CLLocation {
        if let l = fresh {
            lastFix = l
            return l
        }
        finish(.failure(.cancelled))
        return try await withCheckedThrowingContinuation { c in
            waiting = c
            timeout = Task { [weak self] in
                try? await Task.sleep(nanoseconds: 30_000_000_000)
                if !Task.isCancelled { self?.finish(.failure(.unavailable)) }
            }
            proceed()
        }
    }

    func cancel() {
        finish(.failure(.cancelled))
    }

    private func proceed() {
        switch manager.authorizationStatus {
        case .notDetermined: manager.requestWhenInUseAuthorization()
        case .denied, .restricted: finish(.failure(.denied))
        default: manager.requestLocation()
        }
    }

    private func finish(_ result: Result<CLLocation, Failure>) {
        timeout?.cancel()
        timeout = nil
        guard let c = waiting else { return }
        waiting = nil
        if case .success(let l) = result { lastFix = l }
        c.resume(with: result.mapError { $0 as Error })
    }

    nonisolated func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        Task { @MainActor in
            self.onAccessChange?()
            if self.waiting != nil && manager.authorizationStatus != .notDetermined { self.proceed() }
        }
    }

    nonisolated func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard let l = locations.last else { return }
        Task { @MainActor in self.finish(.success(l)) }
    }

    nonisolated func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
        let denied = (error as? CLError)?.code == .denied
        Task { @MainActor in self.finish(.failure(denied ? .denied : .unavailable)) }
    }
}
