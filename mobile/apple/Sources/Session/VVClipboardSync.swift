import Foundation

/// Tracks host-originated pasteboard writes and `UIPasteboard.general.changeCount`
/// to prevent clipboard echo loops and avoid reading the pasteboard while backgrounded.
struct VVClipboardSyncGuard: Equatable {
    private(set) var lastHostText: String?
    private(set) var lastChangeCount: Int

    init(initialChangeCount: Int = 0) {
        self.lastChangeCount = initialChangeCount
    }

    mutating func recordHostWrite(_ text: String, changeCountAfterWrite: Int) {
        lastHostText = text
        lastChangeCount = changeCountAfterWrite
    }

    mutating func syncObservedChangeCount(_ changeCount: Int) {
        lastChangeCount = changeCount
    }

    /// Evaluates whether a local pasteboard change should be pushed to the host.
    /// Returns the UTF-8 text to send, or `nil` if suppressed (backgrounded, live sync off,
    /// unchanged `changeCount`, empty text, or identical to the last host-written text).
    mutating func shouldPushLocalChange(
        text: String?,
        changeCount: Int,
        isActive: Bool,
        liveSyncEnabled: Bool
    ) -> String? {
        guard isActive, liveSyncEnabled else { return nil }
        guard changeCount != lastChangeCount else { return nil }
        lastChangeCount = changeCount
        guard let text, !text.isEmpty, !text.utf8.contains(0) else { return nil }
        if text == lastHostText {
            return nil
        }
        lastHostText = nil
        return text
    }
}

extension VVSession {
    func setClipboardSync(_ enabled: Bool) {
        stream?.setClipboardSync(enabled)
    }

    func pullClipboard() async -> String? {
        guard let client = activeClient else { return nil }
        return try? await perform { [self] in
            guard activeClient == client, let ptr = vv_pull_clipboard(client) else { return nil }
            defer { vv_free_string(ptr) }
            let text = String(cString: ptr)
            return text.isEmpty ? nil : text
        }
    }

    func pushClipboardStandalone(device: VVDevice, text: String) async -> Bool {
        guard !text.isEmpty, !text.utf8.contains(0) else { return false }
        return (try? await perform {
            guard let stored = try VVKeychain.devices().first(where: { $0.id == device.id }),
                  !stored.requiresPairing, VVEnrollment.validKey(stored.id) else { return false }
            let id = try VVKeychain.openIdentity(allowCreation: false)
            defer { vv_destroy_identity(id.handle) }
            for endpoint in stored.candidateAddresses() {
                if vv_clipboard_push_once(id.handle, endpoint, stored.id, text) == 0 {
                    return true
                }
            }
            return false
        }) ?? false
    }

    func pullClipboardStandalone(device: VVDevice) async -> String? {
        return try? await perform {
            guard let stored = try VVKeychain.devices().first(where: { $0.id == device.id }),
                  !stored.requiresPairing, VVEnrollment.validKey(stored.id) else { return nil }
            let id = try VVKeychain.openIdentity(allowCreation: false)
            defer { vv_destroy_identity(id.handle) }
            for endpoint in stored.candidateAddresses() {
                if let ptr = vv_clipboard_pull_once(id.handle, endpoint, stored.id) {
                    defer { vv_free_string(ptr) }
                    let text = String(cString: ptr)
                    if !text.isEmpty { return text }
                }
            }
            return nil
        }
    }
}
