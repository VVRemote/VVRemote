import Foundation

/// No Swift frame queue. The VSP receive gate and decoder retain ownership
/// of dependency ordering and backpressure.
final class VVPlayback {
    let input: VVInput
    private let client: UInt64
    private let codec: VVCodec
    private let audio: Bool
    private let sink: VVMediaSink
    private let feedback = DispatchQueue(label: "vv.ipad.feedback", qos: .userInitiated)
    private let state = NSLock()
    private var running = true
    private var submitted = false
    private var lastRepair: UInt64?
    private var marks = [UInt32?](repeating: nil, count: 4)

    init(client: UInt64, codec: VVCodec, audio: Bool, sink: VVMediaSink) {
        self.client = client
        self.input = VVInput(client: client)
        self.codec = codec
        self.audio = audio
        self.sink = sink
        sink.onStage = { [weak self] id, phase in self?.report(frame: id, phase: phase) }
    }

    func start(onDisconnect: @escaping (VVSessionError) -> Void) {
        DispatchQueue(label: "vv.ipad.video", qos: .userInteractive).async { [self] in
            if let reason = readVideo(), active { onDisconnect(reason) }
        }
        if audio {
            DispatchQueue(label: "vv.ipad.audio", qos: .userInitiated).async { [self] in readAudio() }
        }
    }

    func stop() {
        let close = state.withLock {
            let wasRunning = running
            running = false
            return wasRunning
        }
        if close { input.finish() }
    }

    private var active: Bool { state.withLock { running } }

    func requestRepair() {
        let now = DispatchTime.now().uptimeNanoseconds
        let send = state.withLock {
            guard running, lastRepair.map({ now > $0 + 200_000_000 }) ?? true else { return false }
            lastRepair = now
            return true
        }
        if send { feedback.async { [client] in vv_repair(client) } }
    }

    private func report(frame: UInt32, phase: VVVideoStage) {
        // Decoder and display callbacks are allowed on different queues.
        // Only an actual decode can acknowledge an LTR reference.
        feedback.async { [self] in
            guard active else { return }
            switch phase {
            case .decoded(let microseconds):
                vv_video_stage(client, frame, 1, microseconds)
                let mark: Int? = state.withLock {
                    guard let i = marks.firstIndex(of: frame) else { return nil }
                    marks[i] = nil
                    return i
                }
                if let mark { vv_ltr_decoded(client, frame, UInt8(mark)) }
            case .submitted:
                state.withLock { submitted = true }
                vv_video_stage(client, frame, 2, 0)
            case .discarded:
                vv_video_stage(client, frame, 3, 0)
            }
        }
    }

    private func readVideo() -> VVSessionError? {
        // MAX_STREAM_VIDEO_FRAME_BYTES in dgram_video.rs.
        let capacity = 4 * 1024 * 1024
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: capacity)
        defer { buffer.deallocate() }
        var packet = VVVideoUnit()
        let started = DispatchTime.now().uptimeNanoseconds
        var nextRepair = started + 1_500_000_000
        while active {
            let count = vv_pop_video(client, buffer, capacity, &packet)
            if count < 0 { return .connection(Int64(count)) }
            if !state.withLock({ submitted }) {
                let now = DispatchTime.now().uptimeNanoseconds
                if now >= started + 10_000_000_000 { return .firstFrame }
                if now >= nextRepair {
                    requestRepair()
                    nextRepair = now + 1_500_000_000
                }
            }
            if count == 0 {
                // The core probes an unresponsive link. A healthy static screen
                // can stay unchanged indefinitely after the first submission.
                let status = vv_wait_video(client)
                if status < 0 { return .connection(Int64(status)) }
                continue
            }
            guard packet.track == 0, active else { continue }
            if packet.slot >= 0 && packet.slot < 4 {
                state.withLock { marks[Int(packet.slot)] = packet.id }
            }
            let accepted = autoreleasepool {
                sink.video(UnsafeRawBufferPointer(start: buffer, count: count), codec: codec,
                           frameID: packet.id, keyframe: packet.keyframe != 0)
            }
            if !accepted { requestRepair() }
        }
        return nil
    }

    private func readAudio() {
        let size = 4096
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: size)
        defer { buffer.deallocate() }
        var channels: UInt16 = 0
        while active {
            let count = vv_pop_audio(client, buffer, size, &channels)
            if count < 0 { return }
            if count == 0 {
                if vv_wait_audio(client) < 0 { return }
            } else if channels == 2, active {
                autoreleasepool {
                    sink.audio(UnsafeRawBufferPointer(start: buffer, count: count), channels: channels)
                }
            }
        }
    }
}
