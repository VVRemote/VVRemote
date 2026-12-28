import Foundation

/// The launch catalog and the actual plan are distinct. The base is the most recent
/// access unit submitted to VT, not the last network datagram or last visible overlay.
final class VVVideoReader {
    private let client: UInt64
    private let sink: VVMediaSink
    private let player: VVMediaPlayer?
    private let uploads: VVDesktopUploads?
    private let gate = NSLock()
    private var plan: UInt64
    private var codec: VVCodec
    private var base = VVDesktopBase()
    private var fpsX100: Int
    private var waitingForKeySince: UInt64?
    var repair: (() -> Void)?
    var onReceipt: ((VVDesktopBase.Receipt) -> Void)?

    init(client: UInt64, sink: VVMediaSink, codec: VVCodec, hdr: Bool, fpsX100: Int) {
        self.client = client
        self.sink = sink
        self.codec = codec
        self.plan = vv_performance_plan(client)
        self.fpsX100 = fpsX100
        let candidate = sink as? VVMediaPlayer
        let uploads = hdr ? nil : candidate?.desktopUploads
        self.uploads = uploads
        self.player = uploads == nil ? nil : candidate
    }

    var options: UInt32 { player == nil ? 7 : VVStreamSettings.clientExperiments }

    // The RPC runs off the presentation and input queues. Do not consume the new IDR
    // before Rust has switched its media epoch and installed the matching plan.
    func change(fpsX100: Int, _ operation: () -> Int32) -> Int32 {
        gate.withLock {
            let status = operation()
            if status >= 0 {
                self.fpsX100 = fpsX100
                update(vv_performance_plan(client), restart: false)
            }
            return status
        }
    }

    func apply(_ request: UInt32, onlyIfCentered: Bool = false) -> Int64 {
        gate.withLock {
            guard !onlyIfCentered || plan & 0x80 != 0 else { return -1 }
            let result = vv_apply_experiments(client, request & (options | 0x100))
            if result >= 0 { update(UInt64(result), restart: request & 0x100 != 0) }
            return result
        }
    }

    private func update(_ next: UInt64, restart: Bool) {
        let reset = restart || (next ^ plan) & 0x0000_ffff_ffff_ffff != 0
        plan = next
        guard reset else { return }
        base.replace()
        waitingForKeySince = DispatchTime.now().uptimeNanoseconds
        (sink as? VVMediaPlayer)?.resetVideo()
    }

    func confirm(_ receipt: VVDesktopBase.Receipt) {
        gate.withLock {
            guard plan & 64 != 0, base.consume(receipt) else { return }
            _ = vv_patch_presented(client, receipt.frame, receipt.serial)
        }
    }

    /// Positive means progress on either channel. Never call the blocking wait with gate held.
    func read(_ scratch: UnsafeMutablePointer<UInt8>, capacity: Int) -> Int {
        var delivery: (packet: VVDesktopPacket, ticket: UInt64, receipt: VVDesktopBase.Receipt?)?
        let result: Int = gate.withLock {
            var unit = VVVideoUnit()
            let started = DispatchTime.now().uptimeNanoseconds
            let bytes = vv_pop_video(client, scratch, capacity, &unit)
            guard bytes >= 0 else { return bytes }
            if bytes == 0 {
                if let since = waitingForKeySince, started - since >= 1_500_000_000 {
                    waitingForKeySince = started
                    repair?()
                }
                guard let player, let uploads, let frame = base.frame else { return 0 }
                let layout = VVDesktopLayout(plan: plan, fpsX100: fpsX100, started: started)
                let packet = uploads.receive(base: frame, layout: layout) { pointer, size, serial in
                    vv_pop_desktop_patch(client, frame, pointer, size, &serial)
                }
                guard let packet else { return 0 }
                let receipt = base.expect(serial: packet.serial)
                if let ticket = player.patchTicket { delivery = (packet, ticket, receipt) }
                return packet.count
            }
            guard unit.track == 0 else { return bytes }
            base.replace()
            let key = unit.keyframe != 0
            if key {
                plan = vv_performance_plan(client)
                codec = (try? VVCodec(negotiated: UInt8((plan >> 8) & 255))) ?? codec
                waitingForKeySince = nil
            } else if waitingForKeySince != nil {
                repair?()
                return bytes
            }
            let raw = UnsafeRawBufferPointer(start: scratch, count: bytes)
            let accepted: Bool
            if let player {
                let layout = VVDesktopLayout(plan: plan, fpsX100: fpsX100, started: started)
                accepted = player.video(raw, codec: codec, frameID: unit.id, keyframe: key, layout: layout)
                if accepted && !layout.centered { base.replace(with: unit.id) }
            } else {
                accepted = sink.video(raw, codec: codec, frameID: unit.id, keyframe: key)
            }
            if !accepted {
                waitingForKeySince = started
                repair?()
            }
            return bytes
        }
        // Ticket and receipt were captured in the same media epoch. Neither
        // the reader gate nor the decoder lock crosses into presentation.
        if let (packet, ticket, receipt) = delivery {
            player?.desktopPatch(packet, ticket: ticket) { [weak self] in
                if let receipt { self?.onReceipt?(receipt) }
            }
        }
        return result
    }
}
