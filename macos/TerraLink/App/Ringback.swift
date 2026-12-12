import AVFoundation
import os

/// The tone a caller hears while the other device rings: 425 Hz, 1 s on and 4 s off (the
/// European ringback cadence, the same one Android's tone generator plays), looping until stopped.
@MainActor
final class Ringback {
    private var player: AVAudioPlayer?
    private let log = Logger(subsystem: "my.rfhn.app.terralink", category: "call")

    func start() {
        guard player == nil else { return }
        do {
            let p = try AVAudioPlayer(data: Self.cycle)
            p.numberOfLoops = -1
            p.volume = 0.5
            p.play()
            player = p
        } catch {
            log.error("no ringback tone: \(error.localizedDescription, privacy: .public)")
        }
    }

    func stop() {
        player?.stop()
        player = nil
    }

    /// One 5 s cycle as a 16-bit mono WAV file.
    private static let cycle: Data = {
        let rate = 8000
        let on = rate, total = rate * 5
        let fade = rate / 100  // 10 ms ramps, so the tone starts and stops without a click
        var samples = [Int16](repeating: 0, count: total)
        for i in 0..<on {
            let ramp = min(1, Double(min(i, on - 1 - i)) / Double(fade))
            samples[i] = Int16(sin(2 * .pi * 425 * Double(i) / Double(rate)) * 12_000 * ramp)
        }
        var d = Data()
        func put<T: FixedWidthInteger>(_ v: T) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        let bytes = total * 2
        d.append(contentsOf: Array("RIFF".utf8)); put(UInt32(36 + bytes))
        d.append(contentsOf: Array("WAVE".utf8))
        d.append(contentsOf: Array("fmt ".utf8)); put(UInt32(16)); put(UInt16(1)); put(UInt16(1))
        put(UInt32(rate)); put(UInt32(rate * 2)); put(UInt16(2)); put(UInt16(16))
        d.append(contentsOf: Array("data".utf8)); put(UInt32(bytes))
        samples.forEach { put($0) }
        return d
    }()
}
