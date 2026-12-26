import Foundation

/// One sheet owns one session. Rust's blocking FFI waits always run away from the main thread.
// The only mutable slots (operation token, identity and playback handle) are
// accessed under state. Lifecycle and Keychain work is serialized by worker.
final class VVSession: @unchecked Sendable {
    private let worker = DispatchQueue(label: "vv.ipad.connection", qos: .userInitiated)
    private let state = NSLock()
    private var current: UUID?
    private var identity: UInt64?
    private var playback: VVPlayback?

    deinit { close() }

    func devices() async throws -> [VVDevice] {
        try await perform { try VVKeychain.devices() }
    }

    func forget(_ device: VVDevice) async throws {
        try await perform {
            try VVKeychain.update { $0.removeAll { $0.id == device.id } }
        }
    }

    func pair(address: String, pin: String, name: String) async throws -> VVDevice {
        try await enroll(VVEnrollment(address: address, pin: pin), name: name)
    }

    func pair(uri: String, name: String) async throws -> VVDevice {
        try await enroll(VVEnrollment(uri: uri), name: name)
    }

    private func enroll(_ request: VVEnrollment, name: String) async throws -> VVDevice {
        try await withIdentity(allowCreation: true) { [self] token, identity, uuid in
            var key: UnsafeMutablePointer<CChar>?
            defer { if let key { vv_free_string(key) } }
            let status: Int32
            switch request {
            case .pin(let address, let digits):
                status = vv_pair_pin(identity, uuid, address, "wait:" + digits, &key)
            case .invitation(_, let uri, _):
                status = vv_pair_uri(identity, uuid, uri, &key)
            }
            try check(token)
            guard status == 0, let key else { throw VVSessionError.pairing(status) }
            let fingerprint = String(cString: key).lowercased()
            guard VVEnrollment.validKey(fingerprint) else { throw VVSessionError.identityMismatch }
            if case .invitation(_, _, let pinned) = request, pinned != fingerprint {
                throw VVSessionError.identityMismatch
            }
            let label = String(name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(128))
            let device = VVDevice(id: fingerprint, address: request.address,
                                  name: label.isEmpty ? request.address : label)
            try VVKeychain.update { list in
                list.removeAll { $0.id == fingerprint }
                list.append(device)
            }
            return device
        }
    }

    func connect(_ device: VVDevice, settings: VVStreamSettings, sink: VVMediaSink,
                 onDisconnect: @escaping (Error) -> Void) async throws {
        try await withIdentity(allowCreation: false) { [self] token, identity, _ in
            guard let stored = try VVKeychain.devices().first(where: { $0.id == device.id }),
                  !stored.requiresPairing, VVEnrollment.validKey(stored.id)
            else { throw VVSessionError.authorizationDenied }
            let catalog = try settings.catalog(supportsHEVC: VVMediaPlayer.supportsHEVC)
            try check(token)
            let handle = vv_connect(identity, stored.address, stored.id,
                                    UInt32(settings.width), UInt32(settings.height),
                                    UInt32(settings.fps), UInt32(settings.bitrateKbps), catalog)
            guard handle > 0 else {
                try check(token)
                let reason = VVSessionError.connection(handle)
                if reason == .authorizationDenied {
                    try VVKeychain.update { list in
                        if let index = list.firstIndex(of: stored) { list[index].requiresPairing = true }
                    }
                }
                throw reason
            }
            let client = UInt64(handle)
            do {
                try check(token)
                let codec = try VVCodec(negotiated: vv_codec(client))
                let stream = VVPlayback(client: client, codec: codec, audio: settings.audio, sink: sink)
                try state.withLock {
                    guard current == token else { throw CancellationError() }
                    playback = stream
                }
                stream.start { [weak self] error in
                    DispatchQueue.main.async { [weak self] in
                        if self?.close(ifCurrent: token) == true { onDisconnect(error) }
                    }
                }
            } catch {
                vv_close(client)
                throw error
            }
        }
    }

    // Consume the handle exactly once. Destroying a pending identity unblocks
    // wait: PIN in the core, while a late connect result is explicitly torn down.
    func close() { _ = close(ifCurrent: nil) }

    private func close(ifCurrent token: UUID?) -> Bool {
        let resources: (UInt64?, VVPlayback?)? = state.withLock {
            guard let current, token == nil || token == current else { return nil }
            let old = (identity, playback)
            self.current = nil
            identity = nil
            playback = nil
            return old
        }
        guard let resources else { return false }
        if let id = resources.0 { vv_destroy_identity(id) }
        resources.1?.stop()
        return true
    }

    private func check(_ token: UUID) throws {
        guard state.withLock({ current == token }) else { throw CancellationError() }
    }

    private func withIdentity<T>(allowCreation: Bool,
                                 _ work: @escaping (UUID, UInt64, String) throws -> T) async throws -> T {
        try Task.checkCancellation()
        let token = UUID()
        try state.withLock {
            guard current == nil else { throw VVSessionError.busy }
            current = token
        }
        return try await withTaskCancellationHandler {
            try await perform { [self] in
                defer {
                    let id: UInt64? = state.withLock {
                        guard current == token else { return nil }
                        if playback == nil { current = nil }
                        let handle = identity
                        identity = nil
                        return handle
                    }
                    if let id { vv_destroy_identity(id) }
                }
                try check(token)
                let id = try VVKeychain.openIdentity(allowCreation: allowCreation)
                let attached = state.withLock {
                    guard current == token else { return false }
                    identity = id.handle
                    return true
                }
                guard attached else {
                    vv_destroy_identity(id.handle)
                    throw CancellationError()
                }
                return try work(token, id.handle, id.uuid)
            }
        } onCancel: {
            _ = self.close(ifCurrent: token)
        }
    }

    private func perform<T>(_ operation: @escaping () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            worker.async { continuation.resume(with: Result { try operation() }) }
        }
    }

    private var stream: VVPlayback? { state.withLock { playback } }
    func requestRepair() { stream?.requestRepair() }
    func resetInput() { stream?.input.reset() }
    func pointer(x: Double, y: Double, buttons: UInt32, wheel: Int = 0, horizontal: Int = 0) {
        stream?.input.pointer(x: x, y: y, buttons: buttons, wheel: wheel, horizontal: horizontal)
    }
    func key(_ vk: UInt16, down: Bool) { stream?.input.key(vk, down: down) }
    func text(_ text: String) { stream?.input.text(text) }
    func touch(id: UInt32, phase: UInt32, x: Double, y: Double) {
        stream?.input.touch(id: id, phase: phase, x: x, y: y)
    }
}
