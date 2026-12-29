/// Transport health and the first submitted picture are independent. A static desktop
/// can recover without another decoded frame, and an old frame can arrive during a stall.
struct VVPlaybackLink {
    enum Event {
        case submitted
        case receivedMedia
        case wait(Int32, now: UInt64)
    }

    private(set) var submitted = false
    private(set) var health: VVLinkHealth?
    private var stalled = false
    private var retryAt: UInt64?

    /// Returns whether to request a new reference through the normal repair throttle.
    mutating func observe(_ event: Event) -> Bool {
        switch event {
        case .submitted:
            submitted = true
            retryAt = nil
            if !stalled { health = .healthy }
        case .receivedMedia:
            stalled = false
            retryAt = nil
            if submitted { health = .healthy }
        case .wait(2, _):
            guard !stalled else { return false }
            stalled = true
            health = .stalled
            retryAt = nil
            return true
        case .wait(0, let now):
            if stalled {
                stalled = false
                // Until first submission the existing startup timer owns repair.
                guard submitted else { return false }
                health = .healthy
                // Rust's finite feedback retries may have expired during the outage.
                // Send once on recovery and allow one more try if media stays silent.
                retryAt = now + 1_500_000_000
                return true
            }
            if let retryAt, now >= retryAt {
                self.retryAt = nil
                return true
            }
        case .wait:
            // 1 only signals a wakeup. Negative statuses belong to the session.
            break
        }
        return false
    }
}
