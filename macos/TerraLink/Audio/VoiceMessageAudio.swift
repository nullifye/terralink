import AVFoundation
import Combine

/// Voice messages are 16 kHz mono PCM, 0.5–60 s (core limits).
enum VoiceClip {
    static let sampleRate = 16_000
    static let minSeconds = 0.5
    static let maxSeconds = 60.0
    static var maxSamples: Int { Int(maxSeconds) * sampleRate }

    /// "0:12".
    static func time(_ seconds: Int) -> String {
        "\(seconds / 60):\(pad2(UInt32(seconds % 60)))"
    }

    /// A message's length, rounded to the nearest second.
    static func duration(_ ms: UInt32) -> String {
        time(Int((Double(ms) / 1000).rounded()))
    }

    /// The samples as a 16-bit mono WAV file, for AVAudioPlayer.
    static func wav(_ pcm: [Int16]) -> Data {
        var d = Data(capacity: 44 + pcm.count * 2)
        func u32(_ v: UInt32) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        func u16(_ v: UInt16) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        let bytes = UInt32(pcm.count * 2)
        d.append(contentsOf: Array("RIFF".utf8)); u32(36 + bytes)
        d.append(contentsOf: Array("WAVE".utf8))
        d.append(contentsOf: Array("fmt ".utf8)); u32(16)
        u16(1); u16(1) // PCM, mono
        u32(UInt32(sampleRate)); u32(UInt32(sampleRate * 2))
        u16(2); u16(16)
        d.append(contentsOf: Array("data".utf8)); u32(bytes)
        pcm.withUnsafeBufferPointer { p in
            for s in p { withUnsafeBytes(of: s.littleEndian) { d.append(contentsOf: $0) } }
        }
        return d
    }
}

/// Samples collected by the microphone tap (on the audio thread) and read on the main thread.
private final class SampleStore {
    private let lock = NSLock()
    private var samples: [Int16] = []

    init() { samples.reserveCapacity(VoiceClip.maxSamples) }

    func append(_ p: UnsafePointer<Int16>, _ n: Int) {
        lock.lock()
        let room = VoiceClip.maxSamples - samples.count
        if room > 0 { samples.append(contentsOf: UnsafeBufferPointer(start: p, count: min(n, room))) }
        lock.unlock()
    }

    var count: Int {
        lock.lock(); defer { lock.unlock() }
        return samples.count
    }

    func take() -> [Int16] {
        lock.lock(); defer { lock.unlock() }
        let s = samples
        samples = []
        return s
    }
}

/// The microphone converted to 16 kHz mono Int16 (no voice processing: nothing plays meanwhile).
private final class VoiceCapture {
    private var engine: AVAudioEngine?
    let store = SampleStore()

    func start() throws {
        let engine = AVAudioEngine()
        let input = engine.inputNode
        let hwFormat = input.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            throw NSError(domain: "TerraLinkAudio", code: 1, userInfo: [NSLocalizedDescriptionKey: "No microphone input available"])
        }
        let outFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: Double(VoiceClip.sampleRate), channels: 1, interleaved: true)!
        // Several input channels: keep the first, as calls do, rather than mixing them.
        let monoFormat = AVAudioFormat(standardFormatWithSampleRate: hwFormat.sampleRate, channels: 1)!
        let useChannel0 = hwFormat.commonFormat == .pcmFormatFloat32 && !hwFormat.isInterleaved
        guard let converter = AVAudioConverter(from: useChannel0 ? monoFormat : hwFormat, to: outFormat) else {
            throw NSError(domain: "TerraLinkAudio", code: 2, userInfo: [NSLocalizedDescriptionKey: "Cannot convert microphone audio to 16 kHz"])
        }
        converter.downmix = true
        let store = self.store
        let ratio = Double(VoiceClip.sampleRate) / hwFormat.sampleRate
        input.installTap(onBus: 0, bufferSize: 4096, format: hwFormat) { buffer, _ in
            var source = buffer
            if useChannel0, let src = buffer.floatChannelData,
               let mono = AVAudioPCMBuffer(pcmFormat: monoFormat, frameCapacity: buffer.frameLength),
               let dst = mono.floatChannelData {
                dst[0].update(from: src[0], count: Int(buffer.frameLength))
                mono.frameLength = buffer.frameLength
                source = mono
            }
            let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 64
            guard let out = AVAudioPCMBuffer(pcmFormat: outFormat, frameCapacity: capacity) else { return }
            var consumed = false
            var error: NSError?
            let status = converter.convert(to: out, error: &error) { _, outStatus in
                if consumed {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                consumed = true
                outStatus.pointee = .haveData
                return source
            }
            guard status != .error, let ch = out.int16ChannelData, out.frameLength > 0 else { return }
            store.append(ch[0], Int(out.frameLength))
        }
        self.engine = engine
        engine.prepare()
        do {
            try engine.start()
        } catch {
            input.removeTap(onBus: 0)
            self.engine = nil
            throw error
        }
    }

    func stop() {
        guard let engine else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        self.engine = nil
    }
}

/// Records one voice message at a time, up to 60 s.
@MainActor
final class VoiceRecorder: ObservableObject {
    @Published private(set) var isRecording = false
    /// Seconds recorded so far.
    @Published private(set) var elapsed: Double = 0
    /// Called with the samples when the recording reaches 60 s and stops by itself.
    var onLimit: (([Int16]) -> Void)?

    private var capture: VoiceCapture?
    private var timer: Timer?

    func start() throws {
        guard !isRecording else { return }
        let c = VoiceCapture()
        try c.start()
        capture = c
        elapsed = 0
        isRecording = true
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
    }

    private func tick() {
        guard let c = capture else { return }
        elapsed = Double(c.store.count) / Double(VoiceClip.sampleRate)
        if c.store.count >= VoiceClip.maxSamples {
            let pcm = stop()
            onLimit?(pcm)
        }
    }

    /// Stops and returns what was recorded.
    @discardableResult
    func stop() -> [Int16] {
        timer?.invalidate()
        timer = nil
        guard let c = capture else { return [] }
        c.stop()
        capture = nil
        isRecording = false
        elapsed = 0
        return c.store.take()
    }

    func cancel() {
        stop()
    }
}

/// Plays voice messages, one at a time.
@MainActor
final class VoicePlayer: NSObject, ObservableObject, AVAudioPlayerDelegate {
    /// The message playing or paused.
    @Published private(set) var current: String?
    @Published private(set) var playing = false
    /// Seconds into `current`.
    @Published private(set) var position: Double = 0
    /// A clip being decoded.
    @Published private(set) var loading: String?
    var onError: ((String) -> Void)?

    private var player: AVAudioPlayer?
    private var timer: Timer?

    /// Plays, pauses or resumes a message's clip.
    func toggle(_ messageId: String) {
        if current == messageId, let p = player {
            if p.isPlaying {
                p.pause()
                playing = false
                stopTimer()
            } else {
                p.play()
                playing = true
                startTimer()
            }
            return
        }
        stop()
        loading = messageId
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try VoiceClip.wav(getVoiceClip(messageId: messageId)) }
            DispatchQueue.main.async { self.loaded(messageId, result) }
        }
    }

    private func loaded(_ messageId: String, _ result: Result<Data, Error>) {
        // Another clip was asked for meanwhile.
        guard loading == messageId else { return }
        loading = nil
        do {
            let p = try AVAudioPlayer(data: result.get())
            p.delegate = self
            p.prepareToPlay()
            player = p
            current = messageId
            position = 0
            p.play()
            playing = true
            startTimer()
        } catch {
            onError?("Can't play this voice message: \(describe(error))")
        }
    }

    func stop() {
        stopTimer()
        player?.stop()
        player = nil
        current = nil
        loading = nil
        playing = false
        position = 0
    }

    private func startTimer() {
        stopTimer()
        timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self, let p = self.player else { return }
                self.position = p.currentTime
            }
        }
    }

    private func stopTimer() {
        timer?.invalidate()
        timer = nil
    }

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        Task { @MainActor in
            if self.player === player { self.stop() }
        }
    }

    nonisolated func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: Error?) {
        Task { @MainActor in
            if self.player === player { self.stop() }
        }
    }
}
