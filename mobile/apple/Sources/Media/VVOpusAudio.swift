import AVFoundation
import Darwin

/// The host sends raw stereo Opus packets at 48 kHz, normally 480 samples/channel.
/// The FFmpeg fallback can change packet duration. Read it from the RFC 6716 TOC.
final class VVOpusDecoder {
    let pcm: AVAudioFormat
    let frames: UInt32
    private let converter: AVAudioConverter
    private let packet: AVAudioCompressedBuffer
    private var firstPacket = true
    private static let maxPacketBytes = 4096

    static func samples(_ bytes: UnsafeRawBufferPointer) -> UInt32? {
        guard let toc = bytes.first, bytes.count <= maxPacketBytes else { return nil }
        let config = Int(toc >> 3)
        let perFrame: Int
        switch config {
        case 0...11: perFrame = [480, 960, 1920, 2880][config & 3]
        case 12...15: perFrame = 480 << (config & 1)
        default: perFrame = 120 << (config & 3)
        }
        let count: Int
        switch toc & 3 {
        case 0: count = 1
        case 3:
            guard bytes.count >= 2 else { return nil }
            count = Int(bytes[1] & 63)
        default: count = 2
        }
        let total = perFrame * count
        guard (120...2880).contains(total) else { return nil }
        return UInt32(total)
    }

    init?(frames: UInt32) {
        var asbd = AudioStreamBasicDescription(
            mSampleRate: 48_000, mFormatID: kAudioFormatOpus, mFormatFlags: 0,
            mBytesPerPacket: 0, mFramesPerPacket: frames, mBytesPerFrame: 0,
            mChannelsPerFrame: 2, mBitsPerChannel: 0, mReserved: 0)
        guard let source = AVAudioFormat(streamDescription: &asbd),
              let pcm = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2),
              let converter = AVAudioConverter(from: source, to: pcm) else { return nil }
        self.frames = frames
        self.pcm = pcm
        self.converter = converter
        packet = AVAudioCompressedBuffer(format: source, packetCapacity: 1,
                                         maximumPacketSize: Self.maxPacketBytes)
    }

    func decode(_ bytes: UnsafeRawBufferPointer, into buffer: AVAudioPCMBuffer) -> Bool {
        guard let address = bytes.baseAddress, !bytes.isEmpty, bytes.count <= Self.maxPacketBytes,
              buffer.frameCapacity == frames else { return false }
        packet.data.copyMemory(from: address, byteCount: bytes.count)
        packet.byteLength = UInt32(bytes.count)
        packet.packetCount = 1
        packet.packetDescriptions?.pointee = AudioStreamPacketDescription(
            mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: UInt32(bytes.count))
        var supplied = false
        var error: NSError?
        buffer.frameLength = 0
        let status = converter.convert(to: buffer, error: &error) { [packet] _, state in
            if supplied {
                state.pointee = .noDataNow
                return nil
            }
            supplied = true
            state.pointee = .haveData
            return packet
        }
        guard status != .error, supplied, buffer.frameLength > 0 else {
            converter.reset()
            firstPacket = true
            return false
        }
        if firstPacket {
            firstPacket = false
            Self.restoreOpusLeadIn(buffer)
        }
        return true
    }

    // Apple's Opus decoder can trim the low-delay encoder's 2.5 ms lookahead
    // even with primeMethod = .none. Keep the first packet on its 48 kHz
    // timeline without delaying playback to wait for a second UDP packet.
    static func restoreOpusLeadIn(_ buffer: AVAudioPCMBuffer) {
        let lead = 120
        let count = Int(buffer.frameLength)
        guard count > 0, count + lead == Int(buffer.frameCapacity),
              buffer.format.sampleRate == 48_000, !buffer.format.isInterleaved,
              buffer.format.channelCount == 2, let planes = buffer.floatChannelData else { return }
        for channel in 0..<2 {
            let pcm = planes[channel]
            memmove(pcm + lead, pcm, count * MemoryLayout<Float>.stride)
            memset(pcm, 0, lead * MemoryLayout<Float>.stride)
        }
        buffer.frameLength = buffer.frameCapacity
    }
}

/// Encodes 48 kHz mono PCM into VSP/1 v1.2 164-byte `"VM"` 16 kHz G.711 mu-law speech frames
/// using the shared 47-tap Type-I Blackman-Harris Q15 anti-aliasing FIR (`sum == 32768`, `> 56.6 dB` stopband).
enum VVMicEncoder {
    static let firTaps = 47
    static let firHistoryLen = 46
    static let frameBytes = 164
    private static let halfAndCenterQ15: [Int32] = [
        -11, -19, -19, -2, 35, 74, 77, 7, -124, -239, -226, -15,
        330, 603, 543, 24, -792, -1436, -1314, -31, 2324, 5111, 7367, 8234
    ]
    static let firQ15: [Int32] = {
        var taps = [Int32](repeating: 0, count: firTaps)
        for i in 0..<23 {
            taps[i] = halfAndCenterQ15[i]
            taps[firTaps - 1 - i] = halfAndCenterQ15[i]
        }
        taps[23] = halfAndCenterQ15[23]
        return taps
    }()

    static func linear16ToMuLaw(_ sample: Int16) -> UInt8 {
        let bias: Int32 = 0x84
        let clip: Int32 = 32635
        var pcm = Int32(sample)
        var sign: Int32 = 0
        if pcm < 0 {
            sign = 0x80
            pcm = -pcm
        }
        if pcm > clip { pcm = clip }
        pcm += bias
        var exponent: Int32 = 7
        var mask: Int32 = 0x4000
        while exponent > 0 && (pcm & mask) == 0 {
            exponent -= 1
            mask >>= 1
        }
        let mantissa = (pcm >> (exponent + 3)) & 0x0F
        return UInt8(truncatingIfNeeded: ~(sign | (exponent << 4) | mantissa))
    }

    static func packVm164(pcm480: [Int16], validSamples: Int = 480,
                          history46: inout [Int16]) -> (packet: [UInt8], vadSpeech: Bool) {
        if history46.count != firHistoryLen {
            history46 = [Int16](repeating: 0, count: firHistoryLen)
        }
        let clampedValid = max(0, min(validSamples, min(pcm480.count, 480)))
        let valid16k = min(160, (clampedValid + 2) / 3)
        var out = [UInt8](repeating: 0, count: frameBytes)
        out[0] = 0x56 // 'V'
        out[1] = 0x4D // 'M'
        out[2] = UInt8(clampedValid & 0xFF)
        out[3] = UInt8((clampedValid >> 8) & 0xFF)

        var energyAcc: Int64 = 0
        for i in 0..<valid16k {
            let centerIdx = i * 3
            var sum: Int64 = 0
            for tap in 0..<firTaps {
                let srcIdx = centerIdx - (firTaps - 1) + tap
                let s: Int32
                if srcIdx >= 0 {
                    s = srcIdx < clampedValid ? Int32(pcm480[srcIdx]) : 0
                } else {
                    let histIdx = firHistoryLen + srcIdx
                    s = (histIdx >= 0 && histIdx < firHistoryLen) ? Int32(history46[histIdx]) : 0
                }
                sum += Int64(s) * Int64(firQ15[tap])
            }
            let filtered = Int16(clamping: (sum + 16384) >> 15)
            energyAcc += Int64(filtered) * Int64(filtered)
            out[4 + i] = linear16ToMuLaw(filtered)
        }

        if clampedValid >= firHistoryLen {
            history46 = Array(pcm480[(clampedValid - firHistoryLen)..<clampedValid])
        } else if clampedValid > 0 {
            let keep = firHistoryLen - clampedValid
            history46 = Array(history46.suffix(keep)) + Array(pcm480.prefix(clampedValid))
        }
        let meanSq = valid16k > 0 ? energyAcc / Int64(valid16k) : 0
        return (out, meanSq > 45_000)
    }
}

final class VVOpusAudio {
    // Serialize session teardown with the next player's startup on an immediate reconnect.
    private static let queue = DispatchQueue(label: "VVRemote.audio", qos: .userInteractive)
    private var stopped = false
    private var decoder: VVOpusDecoder?
    private var engine: AVAudioEngine?
    private var player: AVAudioPlayerNode?
    private var free: [AVAudioPCMBuffer] = []
    private var queuedFrames: UInt32 = 0
    private var retryAfter: UInt64 = 0

    private var permissionRequest: UInt64 = 0
    private var micGeneration: UInt64 = 0
    private var micWanted = false
    private var micInstalled = false
    private var micConverter: AVAudioConverter?
    private var micAccum: [Int16] = []
    private var micFirHistory = [Int16](repeating: 0, count: VVMicEncoder.firHistoryLen)
    private var micSeq: UInt16 = 0
    private var micCallback: ((UInt16, Bool, Bool, [UInt8]) -> Void)?
    private var micReport: ((VVMicrophoneState) -> Void)?

    func play(_ bytes: UnsafeRawBufferPointer, channels: UInt16) {
        guard channels == 2, let frames = VVOpusDecoder.samples(bytes) else { return }
        Self.queue.sync {
            guard !stopped, DispatchTime.now().uptimeNanoseconds >= retryAfter else { return }
            if decoder?.frames != frames {
                decoder = VVOpusDecoder(frames: frames)
                free.removeAll()
            }
            guard let decoder else { return }
            if engine?.isRunning != true {
                shutdown()
                guard start(decoder.pcm) else {
                    retryAfter = DispatchTime.now().uptimeNanoseconds + 1_000_000_000
                    return
                }
            }
            guard let player, let buffer = free.popLast() ??
                    AVAudioPCMBuffer(pcmFormat: decoder.pcm, frameCapacity: frames) else { return }
            // Consume packets in order even under pressure, without extending the playout queue.
            guard decoder.decode(bytes, into: buffer), queuedFrames + buffer.frameLength <= 2880 else {
                free.append(buffer)
                return
            }
            let scheduled = buffer.frameLength
            queuedFrames += scheduled
            player.scheduleBuffer(buffer, completionCallbackType: .dataConsumed) { [weak self, weak player] _ in
                Self.queue.async { [weak self, weak player] in
                    guard let self, let player, self.player === player else { return }
                    self.queuedFrames -= scheduled
                    if self.decoder?.frames == frames { self.free.append(buffer) }
                }
            }
            if !player.isPlaying { player.play() }
        }
    }

    func setMicUplink(enabled: Bool, onFrame: ((UInt16, Bool, Bool, [UInt8]) -> Void)?,
                      report: ((VVMicrophoneState) -> Void)?) {
        Self.queue.async { [weak self] in
            guard let self, !self.stopped else { return }
            self.permissionRequest &+= 1
            guard enabled, let onFrame else {
                self.micWanted = false
                self.micCallback = nil
                self.micReport = nil
                self.reconcileMicTap()
                return
            }
            let request = self.permissionRequest
            AVAudioApplication.requestRecordPermission { [weak self] granted in
                Self.queue.async { [weak self] in
                    guard let self, !self.stopped, self.permissionRequest == request else { return }
                    self.micWanted = granted
                    self.micCallback = granted ? onFrame : nil
                    self.micReport = granted ? report : nil
                    self.reconcileMicTap()
                    if !granted { report?(.denied) }
                }
            }
        }
    }

    private func reconcileMicTap() {
        let format = decoder?.pcm ?? AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2)
        guard let format else { micFailed(); return }
        if micWanted != micInstalled {
            shutdown()
            let startingMic = micWanted
            guard startingMic || decoder != nil else { return }
            if !start(format), startingMic, decoder != nil { _ = start(format) }
        } else if micInstalled {
            micReport?(.capturing)
        }
    }

    private func micFailed() {
        micWanted = false
        micCallback = nil
        micReport?(.failed)
        micReport = nil
    }

    private func start(_ format: AVAudioFormat) -> Bool {
        let audio = AVAudioSession.sharedInstance()
        do {
            if micWanted {
                try audio.setCategory(.playAndRecord, mode: .voiceChat,
                                      options: [.defaultToSpeaker, .allowBluetoothHFP, .allowBluetoothA2DP])
            } else {
                try audio.setCategory(.playback, mode: .default)
            }
            try? audio.setPreferredSampleRate(48_000)
            try? audio.setPreferredIOBufferDuration(0.005)
            try audio.setActive(true)
            let engine = AVAudioEngine()
            // .voiceChat alone does not enable echo cancellation. Use the actual
            // voice processing state for this input route in the packet flags.
            if micWanted { try? engine.inputNode.setVoiceProcessingEnabled(true) }
            let player = AVAudioPlayerNode()
            engine.attach(player)
            engine.connect(player, to: engine.mainMixerNode, format: format)

            if micWanted {
                let input = engine.inputNode
                let hwFormat = input.outputFormat(forBus: 0)
                if hwFormat.sampleRate > 0, hwFormat.channelCount > 0,
                   let targetMono = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48_000,
                                                  channels: 1, interleaved: true),
                   let conv = AVAudioConverter(from: hwFormat, to: targetMono) {
                    micConverter = conv
                    micAccum.removeAll(keepingCapacity: true)
                    micFirHistory = [Int16](repeating: 0, count: VVMicEncoder.firHistoryLen)
                    let aec = input.isVoiceProcessingEnabled
                    let generation = micGeneration
                    input.installTap(onBus: 0, bufferSize: 480, format: hwFormat) { [weak self] buf, _ in
                        self?.consumeMicBuffer(buf, targetFormat: targetMono, generation: generation, aec: aec)
                    }
                    micInstalled = true
                } else {
                    micFailed()
                    try? audio.setActive(false, options: .notifyOthersOnDeactivation)
                    return false
                }
            }

            engine.prepare()
            try engine.start()
            self.player = player
            self.engine = engine
            if micInstalled { micReport?(.capturing) }
            return true
        } catch {
            micGeneration &+= 1
            micConverter = nil
            micInstalled = false
            if micWanted { micFailed() }
            try? audio.setActive(false, options: .notifyOthersOnDeactivation)
            return false
        }
    }

    private func consumeMicBuffer(_ input: AVAudioPCMBuffer, targetFormat: AVAudioFormat,
                                  generation: UInt64, aec: Bool) {
        Self.queue.async { [weak self] in
            guard let self, !self.stopped, self.micWanted, self.micGeneration == generation,
                  let converter = self.micConverter, let callback = self.micCallback else { return }
            let cap = AVAudioFrameCount(max(480, Double(input.frameLength) * 48_000.0 / max(1.0, input.format.sampleRate) + 32))
            guard let outBuf = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: cap) else { return }
            var supplied = false
            var err: NSError?
            let status = converter.convert(to: outBuf, error: &err) { _, state in
                if supplied {
                    state.pointee = .noDataNow
                    return nil
                }
                supplied = true
                state.pointee = .haveData
                return input
            }
            guard status != .error, outBuf.frameLength > 0, let channel = outBuf.int16ChannelData?[0] else { return }
            self.micAccum.append(contentsOf: UnsafeBufferPointer(start: channel, count: Int(outBuf.frameLength)))
            while self.micAccum.count >= 480 {
                let chunk = Array(self.micAccum.prefix(480))
                self.micAccum.removeFirst(480)
                let (vm164, speech) = VVMicEncoder.packVm164(pcm480: chunk, history46: &self.micFirHistory)
                self.micSeq &+= 1
                callback(self.micSeq, speech, aec, vm164)
            }
        }
    }

    private func shutdown() {
        micGeneration &+= 1
        guard let engine else { return }
        if micInstalled {
            engine.inputNode.removeTap(onBus: 0)
            micInstalled = false
            micConverter = nil
        }
        player?.stop()
        engine.stop()
        self.engine = nil
        player = nil
        queuedFrames = 0
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    func resetForReconnect() {
        // Enqueued before the next play or mic subscription on the same serial queue.
        reset(permanent: false)
    }

    func stop() { reset(permanent: true) }

    private func reset(permanent: Bool) {
        Self.queue.async { [self] in
            guard !stopped else { return }
            stopped = permanent
            permissionRequest &+= 1
            micSeq = 0
            retryAfter = 0
            micWanted = false
            micCallback = nil
            micReport = nil
            shutdown()
            decoder = nil
            free.removeAll()
            micAccum.removeAll()
        }
    }
}
