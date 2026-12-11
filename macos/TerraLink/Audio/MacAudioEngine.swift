import AVFoundation

/// 16 kHz mono capture/playback wired straight to the Rust real-time C ABI.
/// Voice processing (echo cancellation) is enabled for full-duplex calls.
/// The render callback performs no allocation and takes no locks.
final class MacAudioEngine {
    private var engine: AVAudioEngine?
    private var source: AVAudioSourceNode?
    private let maxFrames = 8192
    private let playbackScratch: UnsafeMutablePointer<Int16>
    private let captureFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true)!
    private(set) var isRunning = false

    init() {
        playbackScratch = .allocate(capacity: maxFrames)
        playbackScratch.initialize(repeating: 0, count: maxFrames)
    }

    deinit {
        stop()
        playbackScratch.deallocate()
    }

    func start() throws {
        guard !isRunning else { return }
        do {
            try startEngine(voiceProcessing: true)
        } catch {
            // Voice processing (AEC) can fail to initialise on some device combinations;
            // a call without echo cancellation beats no call at all.
            NSLog("TerraLink: voice-processing audio failed (\(error)); retrying without it")
            teardown()
            try startEngine(voiceProcessing: false)
        }
    }

    private func startEngine(voiceProcessing: Bool) throws {
        let engine = AVAudioEngine()
        // The mixer/output nodes must exist before voice processing is enabled, otherwise
        // AUVoiceProcessing fails kAUInitialize (-10875) on macOS.
        _ = engine.mainMixerNode
        _ = engine.outputNode
        let input = engine.inputNode
        if voiceProcessing {
            try input.setVoiceProcessingEnabled(true)
        }

        let hwFormat = input.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            throw NSError(domain: "TerraLinkAudio", code: 1, userInfo: [NSLocalizedDescriptionKey: "No microphone input available"])
        }
        // With voice processing the input carries several channels: channel 0 is the
        // processed (echo-cancelled) voice, the rest are reference/raw signals. Take only
        // channel 0 rather than down-mixing them all.
        let monoFormat = AVAudioFormat(standardFormatWithSampleRate: hwFormat.sampleRate, channels: 1)!
        let useChannel0 = hwFormat.commonFormat == .pcmFormatFloat32 && !hwFormat.isInterleaved
        guard let converter = AVAudioConverter(from: useChannel0 ? monoFormat : hwFormat, to: captureFormat),
              let captureBuffer = AVAudioPCMBuffer(pcmFormat: captureFormat, frameCapacity: AVAudioFrameCount(maxFrames)),
              let monoBuffer = AVAudioPCMBuffer(pcmFormat: monoFormat, frameCapacity: AVAudioFrameCount(maxFrames))
        else {
            throw NSError(domain: "TerraLinkAudio", code: 2, userInfo: [NSLocalizedDescriptionKey: "Cannot convert microphone audio to 16 kHz"])
        }
        converter.downmix = true
        let cap = maxFrames

        // Capture: hardware rate → 16 kHz Int16 → Rust (re-framed to 20 ms there).
        input.installTap(onBus: 0, bufferSize: 960, format: hwFormat) { buffer, _ in
            var source = buffer
            if useChannel0, let src = buffer.floatChannelData, let dst = monoBuffer.floatChannelData {
                let n = min(Int(buffer.frameLength), cap)
                dst[0].update(from: src[0], count: n)
                monoBuffer.frameLength = AVAudioFrameCount(n)
                source = monoBuffer
            }
            var consumed = false
            captureBuffer.frameLength = 0
            var error: NSError?
            let status = converter.convert(to: captureBuffer, error: &error) { _, outStatus in
                if consumed {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                consumed = true
                outStatus.pointee = .haveData
                return source
            }
            guard status != .error, let channels = captureBuffer.int16ChannelData else { return }
            let frames = Int(captureBuffer.frameLength)
            if frames > 0 {
                terralink_audio_write_capture(channels[0], frames)
            }
        }

        // Playback: Rust jitter buffer (decode + FEC/PLC) → Float32 → mixer.
        let playFormat = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
        let scratch = playbackScratch
        let node = AVAudioSourceNode(format: playFormat) { _, _, frameCount, abl -> OSStatus in
            let total = Int(frameCount)
            let n = min(total, cap)
            terralink_audio_read_playback(scratch, n)
            for buf in UnsafeMutableAudioBufferListPointer(abl) {
                guard let out = buf.mData?.assumingMemoryBound(to: Float.self) else { continue }
                for i in 0..<n {
                    out[i] = Float(scratch[i]) * (1.0 / 32_768.0)
                }
                if total > n {
                    for i in n..<total { out[i] = 0 }
                }
            }
            return noErr
        }
        self.engine = engine
        self.source = node
        engine.attach(node)
        engine.connect(node, to: engine.mainMixerNode, format: playFormat)
        engine.prepare()
        try engine.start()
        isRunning = true
    }

    private func teardown() {
        guard let engine = engine else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        if let node = source {
            engine.detach(node)
        }
        source = nil
        self.engine = nil
        isRunning = false
    }

    func stop() {
        teardown()
    }
}
