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

    private func start(_ format: AVAudioFormat) -> Bool {
        let audio = AVAudioSession.sharedInstance()
        do {
            try audio.setCategory(.playback, mode: .default)
            try? audio.setPreferredSampleRate(48_000)
            try? audio.setPreferredIOBufferDuration(0.005)
            try audio.setActive(true)
            let engine = AVAudioEngine()
            let player = AVAudioPlayerNode()
            engine.attach(player)
            engine.connect(player, to: engine.mainMixerNode, format: format)
            engine.prepare()
            try engine.start()
            self.player = player
            self.engine = engine
            return true
        } catch {
            try? audio.setActive(false, options: .notifyOthersOnDeactivation)
            return false
        }
    }

    private func shutdown() {
        guard let engine else { return }
        player?.stop()
        engine.stop()
        self.engine = nil
        player = nil
        queuedFrames = 0
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    func stop() {
        Self.queue.async { [self] in
            stopped = true
            shutdown()
            decoder = nil
            free.removeAll()
        }
    }
}
