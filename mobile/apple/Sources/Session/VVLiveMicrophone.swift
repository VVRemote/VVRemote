import Foundation

enum VVMicrophoneState: Equatable {
    case off, unavailable, requesting, denied, capturing, suspended, failed
}

protocol VVMicrophoneSource: AnyObject {
    func setMicUplink(enabled: Bool, onFrame: ((UInt16, Bool, Bool, [UInt8]) -> Void)?,
                      report: ((VVMicrophoneState) -> Void)?)
}

extension VVMediaPlayer: VVMicrophoneSource {}

/// One negotiated microphone belongs to one transport. The audio worker and
/// the input queue both check the generation before using a captured packet.
final class VVLiveMicrophone {
    private let lock = NSLock()
    private var authorized: Bool
    var negotiated: Bool { lock.withLock { authorized } }
    private weak var player: VVMicrophoneSource?
    private weak var input: VVInput?
    private var running = false
    private var stopped = false
    private var observing = false
    private var requested: Bool
    private var generation: UInt64 = 0
    private var current: VVMicrophoneState = .off
    var state: VVMicrophoneState { lock.withLock { current } }

    init(player: VVMicrophoneSource?, input: VVInput, requested: Bool, negotiated: Bool) {
        self.player = player
        self.input = input
        self.requested = requested
        self.authorized = negotiated && requested
    }

    func start() {
        lock.withLock {
            guard !running, !stopped else { return }
            running = true
            reconcile()
        }
    }

    func setObservation(_ value: Bool) {
        lock.withLock {
            guard observing != value, !stopped else { return }
            observing = value
            if running { reconcile() }
        }
    }

    func setRequested(_ enabled: Bool) -> Bool {
        lock.withLock {
            guard running, !stopped, !enabled || (authorized && !observing) else { return false }
            requested = enabled
            reconcile()
            return true
        }
    }

    func revoke() {
        lock.withLock {
            guard authorized else { return }
            authorized = false
            reconcile()
        }
    }

    func stop() {
        lock.withLock {
            stopped = true
            running = false
            reconcile()
        }
    }

    // Called under lock. setMicUplink queues all permission and engine work.
    private func reconcile() {
        generation &+= 1
        let token = generation
        guard running, requested, authorized, !observing, let player else {
            if current == .capturing || current == .requesting {
                player?.setMicUplink(enabled: false, onFrame: nil, report: nil)
            }
            if !running || !requested { current = .off }
            else if !authorized || player == nil { current = .unavailable }
            else { current = .suspended }
            return
        }
        current = .requesting
        player.setMicUplink(enabled: true, onFrame: { [weak self] seq, speech, aec, packet in
            guard let self, self.canSend(token) else { return }
            self.input?.sendMicVm(seq: seq, speech: speech, hwAec: aec, packet: packet, authorized: { [weak self] in
                self?.canSend(token) == true
            }, revoked: { [weak self] in self?.revoke() })
        }, report: { [weak self] next in
            guard let self else { return }
            self.lock.withLock {
                if self.generation == token { self.current = next }
            }
        })
    }

    private func canSend(_ token: UInt64) -> Bool {
        lock.withLock { generation == token && current == .capturing && running && !observing && requested && authorized }
    }
}
