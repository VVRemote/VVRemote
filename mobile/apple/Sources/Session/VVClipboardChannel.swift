import Foundation

/// A foreground lifetime, bound to one authenticated transport or one paired
/// card. Never substitute a different client after a reconnect.
final class VVClipboardChannel: @unchecked Sendable {
    private let session: VVSession
    let target: VVTransferTarget
    private let lock = NSLock()
    private var cancelled = false

    init(_ session: VVSession, target: VVTransferTarget) {
        self.session = session
        self.target = target
    }

    var active: Bool {
        guard !lock.withLock({ cancelled }) else { return false }
        switch target {
        case .stream(let peer, let client):
            return client != nil && session.activeClient(for: peer) == client
        case .standalone: return true
        }
    }

    func stop() {
        lock.withLock { cancelled = true }
        // Disable only signals a local wakeup, even if a subscription handshake
        // or a blocking wait has not returned. Never await the network here.
        if case .stream(_, let client?) = target { _ = vv_clipboard_subscribe(client, 0) }
    }

    /// Called on one serial event worker. Old subscriptions always finish
    /// before a new one starts on the same handle.
    func listen(_ event: (String) -> Void) {
        guard case .stream(_, let client?) = target, active,
              vv_clipboard_subscribe(client, 1) == 0 else { return }
        defer { _ = vv_clipboard_subscribe(client, 0) }
        while active, let ptr = vv_poll_clipboard(client) {
            let text = String(cString: ptr)
            vv_free_string(ptr)
            if active { event(text) }
        }
    }

    /// Explicit receive uses the one-shot request, never a blocking event read.
    func exchange(_ text: String?) throws -> String? {
        guard active else { throw VVSessionError.disconnected }
        if let text, !VVClipboardPolicy.valid(text) { throw VVSessionError.unavailable }
        switch target {
        case .stream(_, let client):
            guard let client else { throw VVSessionError.disconnected }
            if let text {
                guard vv_send_clipboard(client, text) == 0 else { throw VVSessionError.unavailable }
                return nil
            }
            guard let ptr = vv_read_clipboard(client) else { throw VVSessionError.unavailable }
            defer { vv_free_string(ptr) }
            return String(cString: ptr)
        case .standalone(let peer, _):
            return try VVSession.withPairedIdentity(peer) { identity, device, _ in
                for address in device.candidateAddresses() {
                    guard active else { throw CancellationError() }
                    var reply: UnsafeMutablePointer<CChar>?
                    defer { if let reply { vv_free_string(reply) } }
                    let status: Int32
                    if let text { status = vv_clipboard_once(identity, address, device.id, text, &reply) }
                    else { status = vv_clipboard_once(identity, address, device.id, nil, &reply) }
                    if status == -1 { continue }
                    guard status == 0 else { throw VVSessionError.unavailable }
                    if let reply { return String(cString: reply) }
                    guard text != nil else { throw VVSessionError.unavailable }
                    return nil
                }
                throw VVSessionError.unreachable
            }
        }
    }
}
