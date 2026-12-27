import Foundation

/// One sheet owns one session. Rust's blocking FFI waits always run away from the main thread.
final class VVSession: @unchecked Sendable {
    private let worker = DispatchQueue(label: "vv.ipad.connection", qos: .userInitiated)
    let fileWorker = DispatchQueue(label: "vv.ipad.files", qos: .utility)
    let fileCache = VVStandaloneFileSessionCache()
    private let state = NSLock()
    private var current: UUID?
    private var identity: UInt64?
    private var playback: VVPlayback?
    private var diagnostics = false
    private var observing = false
    private var diagnosticClient: UInt64?  // worker queue only

    var onMetrics: ((VVStreamMetrics) -> Void)?
    var onCursor: ((VVCursorUpdate) -> Void)?
    var onClipboard: ((String) -> Void)?
    var onFileNotice: ((String) -> Void)?

    deinit { close() }

    func devices() async throws -> [VVDevice] {
        try await perform { try VVKeychain.devices() }
    }

    func updateDevice(_ updated: VVDevice) async throws {
        try await perform {
            try VVKeychain.update { list in
                if let idx = list.firstIndex(where: { $0.id == updated.id }) {
                    // A stale edit sheet cannot reauthorize a revoked device or overwrite discovery.
                    list[idx].name = updated.name
                    list[idx].address = updated.address
                    list[idx].meshAddress = updated.meshAddress
                    list[idx].macAddress = updated.macAddress
                }
            }
        }
    }

    func syncPairedAddresses(with found: [VVLanHost]) async -> [VVDevice]? {
        guard !found.isEmpty else { return nil }
        let hosts = Dictionary(found.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return try? await perform {
            var changed: [VVDevice]?
            try VVKeychain.update { list in
                var dirty = false
                for i in list.indices where !list[i].requiresPairing {
                    guard let hit = hosts[list[i].id],
                          list[i].lanAddress != hit.endpoint ||
                            list[i].virtualDisplayCapable != hit.virtualDisplayCapable else { continue }
                    // Discovery can suggest a candidate, never replace trust or the last paired endpoint.
                    list[i].lanAddress = hit.endpoint
                    list[i].virtualDisplayCapable = hit.virtualDisplayCapable
                    dirty = true
                }
                if dirty { changed = list }
            }
            return changed
        }
    }

    func forget(_ device: VVDevice) async throws {
        try await perform {
            try VVKeychain.update { $0.removeAll { $0.id == device.id } }
            VVDeviceOptions.forget(device.id)
        }
    }

    func prewarm(_ devices: [VVDevice], reachableMeshIPs: Set<String> = []) {
        worker.async {
            for device in devices where !device.requiresPairing && VVEnrollment.validKey(device.id) {
                for endpoint in device.candidateAddresses(reachableMeshIPs: reachableMeshIPs).prefix(2) {
                    _ = vv_prewarm_mesh(endpoint, device.id)
                }
            }
        }
    }

    func pair(address: String, pin: String, name: String, replacingId: String? = nil) async throws -> VVDevice {
        try await enroll(VVEnrollment(address: address, pin: pin), name: name, meshIP: nil, replacingId: replacingId)
    }

    func pair(uri: String, name: String, meshIP: String? = nil, replacingId: String? = nil) async throws -> VVDevice {
        try await enroll(VVEnrollment(uri: uri), name: name, meshIP: meshIP, replacingId: replacingId)
    }

    private func enroll(_ request: VVEnrollment, name: String, meshIP: String?, replacingId: String?) async throws -> VVDevice {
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
            var device = VVDevice(id: fingerprint, address: request.address,
                                  name: label.isEmpty ? request.address : label)
            if let meshIP, VVMeshInvitation.isValidEasyTierIPv4(meshIP) {
                device.meshAddress = request.address
            }
            try VVKeychain.update { list in
                if let existing = list.first(where: { $0.id == fingerprint }) {
                    device.lanAddress = device.lanAddress ?? existing.lanAddress
                    device.meshAddress = device.meshAddress ?? existing.meshAddress
                    device.macAddress = existing.macAddress
                    device.hdrCapable = existing.hdrCapable
                    device.virtualDisplayCapable = existing.virtualDisplayCapable
                }
                list.removeAll { $0.id == fingerprint || $0.id == replacingId?.lowercased() }
                list.append(device)
            }
            if let replaced = replacingId?.lowercased(), replaced != fingerprint { VVDeviceOptions.forget(replaced) }
            return device
        }
    }

    private struct Launch {
        let deviceID: String
        var settings: VVStreamSettings
        var catalog: String
        let supportsAV1: Bool
        let clipboardSync: Bool
        let meshIPs: Set<String>
        let lanConfirmed: Bool
        let sink: VVMediaSink
        let health: (VVLinkHealth) -> Void
        let route: (Bool, Int) -> Void
        let disconnected: (Error) -> Void
    }

    func connect(_ device: VVDevice, settings: VVStreamSettings,
                 supportsAV1: Bool = false, clipboardSync: Bool = false,
                 reachableMeshIPs: Set<String> = [], lanConfirmed: Bool = false, sink: VVMediaSink,
                 onHealth: @escaping (VVLinkHealth) -> Void = { _ in },
                 onRouteTier: @escaping (Bool, Int) -> Void = { _, _ in },
                 onDisconnect: @escaping (Error) -> Void) async throws {
        try await withIdentity(allowCreation: false) { [self] token, identity, _ in
            let catalog = try settings.catalog(supportsHEVC: VVMediaPlayer.supportsHEVC,
                                               supportsAV1: supportsAV1)
            let launch = Launch(deviceID: device.id, settings: settings, catalog: catalog, supportsAV1: supportsAV1,
                                clipboardSync: clipboardSync, meshIPs: reachableMeshIPs, lanConfirmed: lanConfirmed,
                                sink: sink, health: onHealth, route: onRouteTier, disconnected: onDisconnect)
            try startStream(launch, token: token, identity: identity)
        }
    }

    private func startStream(_ launch: Launch, token: UUID, identity: UInt64) throws {
        guard let stored = try VVKeychain.devices().first(where: { $0.id == launch.deviceID }),
              !stored.requiresPairing, VVEnrollment.validKey(stored.id)
        else { throw VVSessionError.authorizationDenied }
        let s = launch.settings
        let candidates = stored.candidateAddresses(reachableMeshIPs: launch.meshIPs, lanConfirmed: launch.lanConfirmed)
        var rescanned = false
        var selected = candidates.first ?? stored.address
        var handle: Int64 = 0
        if !candidates.isEmpty {
            try check(token)
            // Rust races candidate transports and resolves lanProfile/p2pProfile/relayProfile before launch.
            handle = vv_connect_any(identity, Self.encodeCandidatesJSON(candidates), stored.id,
                                    UInt32(s.width), UInt32(s.height), UInt32(s.fps),
                                    UInt32(s.bitrateKbps), launch.catalog)
        }
        if handle <= 0 {
            try check(token)
            let reason = VVSessionError.connection(handle)
            if (reason == .unreachable || reason == .disconnected),
               let hit = VVLanDiscovery.scanBlocking(timeoutMs: 320).first(where: {
                   $0.id == stored.id && !candidates.contains($0.endpoint)
               }) {
                rescanned = true
                selected = hit.endpoint
                try check(token)
                handle = vv_connect_any(identity, Self.encodeCandidatesJSON([hit.endpoint]), stored.id,
                                        UInt32(s.width), UInt32(s.height), UInt32(s.fps),
                                        UInt32(s.bitrateKbps), launch.catalog)
            }
        }
        guard handle > 0 else {
            try check(token)
            let reason = VVSessionError.connection(handle)
            if reason == .authorizationDenied {
                try VVKeychain.update { list in
                    if let i = list.firstIndex(where: { $0.id == stored.id }) {
                        list[i].requiresPairing = true
                    }
                }
            }
            throw reason
        }
        let client = UInt64(handle)
        do {
            try check(token)
            let codec = try VVCodec(negotiated: vv_codec(client))
            let stream = VVPlayback(client: client, codec: codec, settings: s, address: selected,
                                    clipboardSync: launch.clipboardSync, sink: launch.sink)
            // Reject delayed callbacks from previous transports even within the same sheet.
            let post: (@escaping (VVSession) -> Void) -> Void = { [weak self] effect in
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.activeClient == client else { return }
                    effect(self)
                }
            }
            stream.onMetrics = { m in post { $0.onMetrics?(m) } }
            stream.onCursor = { c in post { $0.onCursor?(c) } }
            stream.onClipboard = { text in post { $0.onClipboard?(text) } }
            stream.onFileNotice = { notice in post { $0.onFileNotice?(notice) } }
            stream.onHealth = { health in post { _ in launch.health(health) } }
            stream.onRouteTier = { lan, kbps in post { _ in launch.route(lan, kbps) } }
            try state.withLock {
                guard current == token else { throw CancellationError() }
                stream.setObservation(observing)
                playback = stream
            }
            stream.start { [weak self] error in
                self?.worker.async { [weak self] in
                    self?.handleDisconnect(launch, token: token, client: client, error: error)
                }
            }
            if state.withLock({ diagnostics }) { setObservability(true) }
            if rescanned {
                try? VVKeychain.update { list in
                    if let i = list.firstIndex(where: { $0.id == stored.id }) {
                        list[i].lanAddress = selected
                    }
                }
            }
        } catch {
            vv_close(client)
            throw error
        }
    }

    private func fail(_ launch: Launch, token: UUID, error: Error) {
        DispatchQueue.main.async { [weak self] in
            if self?.close(ifCurrent: token) == true { launch.disconnected(error) }
        }
    }

    private func handleDisconnect(_ launch: Launch, token: UUID, client: UInt64, error: VVSessionError) {
        guard error.shouldAutoReconnect else { fail(launch, token: token, error: error); return }
        let previous: VVPlayback? = state.withLock {
            guard current == token, playback?.client == client else { return nil }
            defer { playback = nil }
            return playback
        }
        guard let previous else { return }
        var updated = launch
        updated.settings = previous.currentSettings
        if let offer = try? updated.settings.catalog(supportsHEVC: VVMediaPlayer.supportsHEVC, supportsAV1: updated.supportsAV1) {
            updated.catalog = offer
        }
        let launch = updated
        let updating = error == .hostUpdating
        DispatchQueue.main.async { [weak self] in
            guard let self, (try? self.check(token)) != nil else { return }
            launch.health(.reconnecting(hostUpdating: updating))
        }
        // A transport owns its input sequence numbers, decoder feedback and every
        // pending callback. Drain it before reusing the same media player.
        previous.stop(abrupt: true) { [weak self] in
            self?.worker.async { [weak self] in
                guard let self, (try? self.check(token)) != nil else { return }
                (launch.sink as? VVMediaPlayer)?.resetForReconnect()
                let deadline = DispatchTime.now() + .seconds(updating ? 90 : 12)
                self.worker.asyncAfter(deadline: .now() + .seconds(updating ? 3 : 0)) { [weak self] in
                    self?.resume(launch, token: token, deadline: deadline, lastError: error)
                }
            }
        }
    }

    private func resume(_ launch: Launch, token: UUID, deadline: DispatchTime, lastError: VVSessionError) {
        guard (try? check(token)) != nil else { return }
        guard DispatchTime.now() < deadline else { fail(launch, token: token, error: lastError); return }
        do {
            let opened = try VVKeychain.openIdentity(allowCreation: false)
            defer { vv_destroy_identity(opened.handle) }
            try startStream(launch, token: token, identity: opened.handle)
        } catch let error as VVSessionError where error.shouldAutoReconnect {
            worker.asyncAfter(deadline: .now() + .milliseconds(1200)) { [weak self] in
                self?.resume(launch, token: token, deadline: deadline, lastError: error)
            }
        } catch {
            fail(launch, token: token, error: error)
        }
    }

    // Consume the handle exactly once. Destroying a pending identity unblocks
    // wait: PIN in the core, while a late connect result is explicitly torn down.
    func close(completion: (() -> Void)? = nil) { _ = close(ifCurrent: nil, completion: completion) }

    private func close(ifCurrent token: UUID?, completion: (() -> Void)? = nil) -> Bool {
        if token == nil { closeFileSession() }
        let resources: (UInt64?, VVPlayback?)? = state.withLock {
            guard let current, token == nil || token == current else { return nil }
            let old = (identity, playback)
            self.current = nil
            diagnostics = false
            observing = false
            identity = nil
            playback = nil
            return old
        }
        guard let resources else { completion?(); return false }
        if let id = resources.0 { vv_destroy_identity(id) }
        if let old = resources.1 { old.stop(completion: completion) } else { completion?() }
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
    var activeClient: UInt64? { state.withLock { playback?.client } }

    func setObservability(_ enabled: Bool) {
        state.withLock { diagnostics = enabled }
        guard let client = activeClient else { return }
        worker.async { [weak self] in
            guard let self, self.activeClient == client, self.state.withLock({ self.diagnostics == enabled }) else { return }
            guard (self.diagnosticClient == client) != enabled else { return }
            if vv_set_observability(client, enabled ? 1 : 0, 15) == 0 {
                self.diagnosticClient = enabled ? client : nil
            }
        }
    }

    func setObservation(_ value: Bool) {
        let current = state.withLock { () -> VVPlayback? in
            observing = value
            return playback
        }
        current?.setObservation(value)
    }

    func setPresentationPaused(_ value: Bool) { stream?.setPresentationPaused(value) }
    func requestRepair() { stream?.requestRepair() }
    func resetInput() { stream?.input.reset() }
    func tapKeys(_ chord: [UInt16]) { stream?.input.tapKeys(chord) }
    func pointer(x: Double, y: Double, buttons: UInt32, wheel: Int = 0, horizontal: Int = 0) {
        stream?.input.pointer(x: x, y: y, buttons: buttons, wheel: wheel, horizontal: horizontal)
    }
    func relativePointer(dx: Int32, dy: Int32, buttons: UInt32, wheel: Int = 0, horizontal: Int = 0) {
        stream?.input.relativePointer(dx: dx, dy: dy, buttons: buttons, wheel: wheel, horizontal: horizontal)
    }
    func key(_ vk: UInt16, down: Bool) { stream?.input.key(vk, down: down) }
    func text(_ text: String) { stream?.input.text(text) }
    func touch(id: UInt32, phase: UInt32, x: Double, y: Double) {
        stream?.input.touch(id: id, phase: phase, x: x, y: y)
    }
    func touchContacts(_ contacts: [VVTouchPoint], timestampUs: UInt64) {
        stream?.input.touchContacts(contacts, timestampUs: timestampUs)
    }
    func gamepad(slot: UInt8, buttons: UInt32, lt: UInt8, rt: UInt8,
                 lx: Int16, ly: Int16, rx: Int16, ry: Int16) {
        stream?.input.gamepad(slot: slot, buttons: buttons, lt: lt, rt: rt, lx: lx, ly: ly, rx: rx, ry: ry)
    }

    // Live in-stream session controls (executed off the main thread).
    func notifyNetworkHandover(generation: UInt64, epoch: UInt32, newAddress: String? = nil) {
        guard let client = activeClient else { return }
        let addr = newAddress
        worker.async {
            if let addr { _ = vv_notify_handover(client, generation, epoch, addr) }
            else { _ = vv_notify_handover(client, generation, epoch, nil) }
        }
    }

    func setRelayConsent(allowed: Bool, maxKbps: UInt32 = 12_000) async -> UInt32? {
        guard let client = activeClient else { return nil }
        return try? await perform { [self] in
            var cap: UInt32 = 0
            guard vv_set_relay_policy(client, allowed ? 1 : 0, maxKbps, &cap) == 0,
                  activeClient == client else { return nil }
            return cap
        }
    }

    func applyExperiments(mask: UInt32, restartVideo: Bool = false) async -> Int64 {
        guard let client = activeClient else { return -1 }
        let req = (mask & VVStreamSettings.clientExperiments) | (restartVideo ? 0x100 : 0)
        return (try? await perform { [self] in
            guard let stream, stream.client == client else { return Int64(-1) }
            let result = vv_apply_experiments(client, req)
            if result >= 0 { stream.setAcceptedExperiments(mask) }
            return result
        }) ?? -1
    }

    func applyVideo(_ edit: VVLiveVideo) async -> Bool {
        guard let stream, await stream.applyVideo(edit) else { return false }
        return activeClient == stream.client
    }

    func setCursorEnabled(_ enabled: Bool) async -> Bool {
        guard let stream else { return false }
        return (try? await perform { [self] in
            guard activeClient == stream.client, vv_set_cursor_mode(stream.client, enabled ? 1 : 0) == 0,
                  activeClient == stream.client else { return false }
            stream.setCursorEnabled(enabled)
            return true
        }) ?? false
    }

    func queryDisplayScale() async -> VVHostScaleState? {
        guard let client = activeClient else { return nil }
        return try? await perform {
            VVHostScaleState.unpack(vv_display_scale(client, VVHostScaleState.query, 0))
        }
    }

    func setDisplayScale(percent: Int32, output: UInt32) async -> VVHostScaleState? {
        guard let client = activeClient else { return nil }
        return try? await perform {
            VVHostScaleState.unpack(vv_display_scale(client, percent, output))
        }
    }

    func setAudioOutputMode(_ mode: VVAudioOutputMode) async -> Bool {
        guard let stream else { return false }
        return (try? await perform {
            guard vv_set_audio_output_mode(stream.client, UInt32(mode.rawValue)) == 0 else { return false }
            stream.setAudioMode(mode)
            return true
        }) ?? false
    }

    func setPrivacyCurtain(_ enabled: Bool) async -> Bool {
        guard let client = activeClient else { return false }
        return (try? await perform { vv_set_privacy_curtain(client, enabled ? 1 : 0) == 0 }) ?? false
    }

    func setPrivacyScreen(_ enabled: Bool, restoreCurtain: Bool) async -> Bool {
        guard let client = activeClient else { return false }
        return (try? await perform { vv_set_privacy_screen(client, enabled ? 1 : 0, restoreCurtain ? 1 : 0) == 0 }) ?? false
    }

    func sendClipboard(_ text: String) {
        guard let client = activeClient, !text.isEmpty, !text.utf8.contains(0) else { return }
        worker.async { _ = vv_send_clipboard(client, text) }
    }
}
