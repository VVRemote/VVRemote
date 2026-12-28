import Foundation

struct VVGamepadFeatures: OptionSet, Sendable {
    let rawValue: UInt8
    static let rumble = Self(rawValue: 1)
    static let acceleration = Self(rawValue: 2)
    static let rotation = Self(rawValue: 4)
    static let motion: Self = [.acceleration, .rotation]
    static let removed: UInt8 = 8

    func allowed(by grant: Int32) -> Self {
        guard (0...7).contains(grant) else { return [] }
        return intersection(Self(rawValue: UInt8(grant)))
    }
}

struct VVGamepadPulse: Sendable {
    let low: UInt16
    let high: UInt16
    let deadline: UInt64

    init(low: UInt16, high: UInt16, milliseconds: UInt16, now: UInt64) {
        self.low = low
        self.high = high
        deadline = now + UInt64(min(500, milliseconds)) * 1_000_000
    }

    func remaining(now: UInt64) -> TimeInterval {
        guard now < deadline, low != 0 || high != 0 else { return 0 }
        return TimeInterval(deadline - now) / 1_000_000_000
    }
}

/// One focused attachment. A delayed response cannot be delivered to a replacement
/// controller in the same slot or to a subsequent stream.
final class VVGamepadChannel {
    let slot: UInt8
    let requested: VVGamepadFeatures
    private let lock = NSLock()
    private var cancelled = false
    var active: Bool { lock.withLock { !cancelled } }
    private let receive: @MainActor (VVGamepadFeatures, VVGamepadPulse?) -> Void
    private let disconnected: @MainActor () -> Void
    // Accessed only by the serial input queue.
    private(set) var granted: VVGamepadFeatures = []
    private var retries = 2
    private var retryAfter: UInt64?

    init(slot: UInt8, requested: VVGamepadFeatures,
         disconnected: @escaping @MainActor () -> Void = {},
         receive: @escaping @MainActor (VVGamepadFeatures, VVGamepadPulse?) -> Void) {
        self.slot = slot
        self.requested = requested
        self.disconnected = disconnected
        self.receive = receive
    }

    func cancel() { lock.withLock { cancelled = true } }

    func streamEnded() {
        guard lock.withLock({
            guard !cancelled else { return false }
            cancelled = true
            return true
        }) else { return }
        DispatchQueue.main.async { [disconnected] in disconnected() }
    }

    // A stationary controller may not produce another snapshot if its initial
    // datagram is lost. Never replay neutral over a user's button or axis input.
    func receivedInput() { retries = 0 }

    func shouldRetryNeutral(now: UInt64) -> Bool {
        guard retries > 0, granted.isEmpty, !requested.isEmpty, active else { return false }
        guard let retryAfter else { self.retryAfter = now + 250_000_000; return false }
        guard now >= retryAfter else { return false }
        retries -= 1
        self.retryAfter = now + 500_000_000
        return true
    }

    func update(grant: Int32, pulse: VVGamepadPulse? = nil) {
        let allowed = requested.allowed(by: grant)
        if !allowed.isEmpty { retries = 0 }
        let output = allowed.contains(.rumble) ? pulse : nil
        guard granted != allowed || output != nil else { return }
        granted = allowed
        DispatchQueue.main.async { [weak self] in
            guard let self, self.active else { return }
            self.receive(allowed, output)
        }
    }
}

/// Protected by VVInput.lock. A wakeup while the last read is still running
/// must schedule one more pass. Coalesce only work that has not started yet.
struct VVGamepadFeedbackGate {
    var enabled = false
    private var queued = false

    mutating func schedule() -> Bool {
        guard enabled, !queued else { return false }
        queued = true
        return true
    }

    mutating func begin() -> Bool {
        queued = false
        return enabled
    }
}
