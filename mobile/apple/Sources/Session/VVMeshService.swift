import Combine
import Foundation
import UIKit

struct VVMeshPeer: Identifiable, Equatable, Decodable {
    let peer_id: UInt32
    let hostname: String
    let virtual_ipv4: String
    let ula_endpoint: String?
    let route_kind: String?
    let rtt_us: UInt64?
    let tunnel_proto: String?
    var underlay_lan_ipv4: String? = nil

    var id: UInt32 { peer_id }
    // Media cost also classifies direct TCP as metered. Use topology for the UI.
    var isRelay: Bool { route_kind == "Relay" }
    var isDirect: Bool { route_kind == "Direct" }
    var rttMs: Double? { rtt_us.map { Double($0) / 1000.0 } }
}

struct VVMeshStatus: Equatable, Decodable {
    var running = false
    var bootstrap_connected = false
    var connected_server_count = 0
    var server_rtt_us: [String: UInt64] = [:]
    var local_virtual_ipv4 = ""
    var stun_nat_type = ""
    var error_msg = ""
    var my_peer_id: UInt32 = 0
    var strict_p2p_only = false
    var reachable_peers: [VVMeshPeer] = []

    var reachableIPv4Set: Set<String> {
        let local = local_virtual_ipv4.split(separator: "/").first.map(String.init) ?? ""
        return Set(reachable_peers.map(\.virtual_ipv4).filter { !$0.isEmpty && $0 != local })
    }
}

/// Owns the EasyTier pipe handle strictly on a serial worker queue with zero `DispatchQueue.main.sync`.
private final class VVMeshPipeWorker: @unchecked Sendable {
    private let queue = DispatchQueue(label: "vv.ipad.easytier", qos: .userInitiated)
    private var handle: UInt64 = 0

    func refreshRoutes() {
        queue.async { _ = vv_mesh_refresh_routes() }
    }

    func reconcile(config: VVMeshConfig, hostname: String,
                   completion: @escaping @Sendable (VVMeshStatus, Bool) -> Void) {
        queue.async { [self] in
            if handle != 0 {
                _ = vv_mesh_stop(handle)
                handle = 0
            }
            guard config.enabled else {
                completion(VVMeshStatus(), false)
                return
            }
            do {
                let json = try config.pipeConfigJSON(hostname: hostname)
                guard vv_mesh_validate_json(json) == 0 else {
                    let err = Self.lastNativeError() ?? VVSessionError.invalidSettings.localizedDescription
                    completion(VVMeshStatus(error_msg: err), false)
                    return
                }
                let started = vv_mesh_start_json(json)
                if started > 0 {
                    handle = UInt64(started)
                    completion(Self.queryStatus(handle: handle), true)
                } else {
                    let err = Self.lastNativeError() ?? VVSessionError.meshJoinFailed.localizedDescription
                    completion(VVMeshStatus(error_msg: err), false)
                }
            } catch {
                completion(VVMeshStatus(error_msg: error.localizedDescription), false)
            }
        }
    }

    func pollStatus(completion: @escaping @Sendable (VVMeshStatus) -> Void) {
        queue.async { [self] in
            guard handle != 0 else {
                completion(VVMeshStatus())
                return
            }
            completion(Self.queryStatus(handle: handle))
        }
    }

    private static func queryStatus(handle: UInt64) -> VVMeshStatus {
        var rawPtr: UnsafePointer<CChar>?
        let rc = vv_mesh_status_json(handle, &rawPtr)
        defer { if let rawPtr { vv_mesh_free_string(rawPtr) } }
        guard rc == 0, let rawPtr else { return VVMeshStatus(running: false) }
        let data = Data(String(cString: rawPtr).utf8)
        return (try? JSONDecoder().decode(VVMeshStatus.self, from: data)) ?? VVMeshStatus(error_msg: VVSessionError.meshJoinFailed.localizedDescription)
    }

    private static func lastNativeError() -> String? {
        var errPtr: UnsafePointer<CChar>?
        vv_mesh_last_error(&errPtr)
        defer { if let errPtr { vv_mesh_free_string(errPtr) } }
        guard let errPtr else { return nil }
        let msg = String(cString: errPtr)
        return msg.isEmpty ? nil : msg
    }
}

@MainActor
final class VVMeshService: ObservableObject {
    static let shared = VVMeshService()

    @Published private(set) var config = VVMeshConfig()
    @Published private(set) var status = VVMeshStatus()
    @Published private(set) var busy = false

    private let worker: VVMeshPipeWorker
    private let pollInterval: TimeInterval
    private let pollStatusOverride: ((@escaping @Sendable (VVMeshStatus) -> Void) -> Void)?
    private let reconcileOverride: ((VVMeshConfig, String, @escaping @Sendable (VVMeshStatus, Bool) -> Void) -> Void)?
    private var pollTimer: Timer?
    private var scheduledPoll: Task<Void, Never>?
    private(set) var generation: UInt64 = 0
    private var joiningInvitation = false
    private var pollingActive = false

    var isPollingScheduled: Bool { pollTimer != nil }

    private init() {
        self.worker = VVMeshPipeWorker()
        self.pollInterval = 2.0
        self.pollStatusOverride = nil
        self.reconcileOverride = nil
        _ = vv_mesh_init_diagnostics(2)
        do {
            config = try VVMeshConfig.load()
            if config.enabled { activate(config) }
        } catch {
            status = VVMeshStatus(error_msg: error.localizedDescription)
        }
    }

    init(config: VVMeshConfig,
         status: VVMeshStatus = VVMeshStatus(),
         pollInterval: TimeInterval = 2.0,
         pollStatus: @escaping (@escaping @Sendable (VVMeshStatus) -> Void) -> Void,
         reconcile: ((VVMeshConfig, String, @escaping @Sendable (VVMeshStatus, Bool) -> Void) -> Void)? = nil) {
        self.worker = VVMeshPipeWorker()
        self.pollInterval = pollInterval
        self.pollStatusOverride = pollStatus
        self.reconcileOverride = reconcile
        self.config = config
        self.status = status
    }

    func setPollingActive(_ active: Bool) {
        guard pollingActive != active else { return }
        pollingActive = active
        if !active {
            stopPolling()
            return
        }
        guard config.enabled, !busy, !joiningInvitation else { return }
        startPolling()
        requestPoll()
    }

    private func requestPoll() {
        guard pollingActive, config.enabled, !busy, !joiningInvitation, scheduledPoll == nil else { return }
        scheduledPoll = Task { @MainActor [weak self] in
            guard let self, !Task.isCancelled else { return }
            _ = await self.pollOnce()
            if !Task.isCancelled { self.scheduledPoll = nil }
        }
    }

    func apply(_ next: VVMeshConfig) {
        guard !joiningInvitation, !busy else { return }
        var checked = next
        checked.removeMissingRules()
        do {
            if checked.enabled { _ = try checked.pipeConfigJSON(hostname: UIDevice.current.name) }
            try checked.save()
        } catch {
            status.error_msg = error.localizedDescription
            return
        }
        if config != checked || !status.running { activate(checked) }
    }

    func activate(_ next: VVMeshConfig) {
        stopPolling()
        generation &+= 1
        let token = generation
        config = next
        status = VVMeshStatus()
        busy = true
        let hostLabel = UIDevice.current.name
        let completion: @Sendable (VVMeshStatus, Bool) -> Void = { [weak self] snap, shouldPoll in
            Task { @MainActor [weak self] in
                guard let self, self.generation == token else { return }
                self.status = snap
                self.busy = false
                if shouldPoll, self.pollingActive { self.startPolling() }
            }
        }
        if let reconcileOverride {
            reconcileOverride(next, hostLabel, completion)
        } else {
            worker.reconcile(config: next, hostname: hostLabel, completion: completion)
        }
    }

    func refreshRoutes() {
        worker.refreshRoutes()
    }

    func joinAndPair<T>(invitation: VVMeshInvitation,
                        pair: @escaping (String) async throws -> T) async throws -> T {
        guard !joiningInvitation, !busy else { throw VVSessionError.busy }
        joiningInvitation = true
        defer { joiningInvitation = false }

        let previous = config
        let needsChange = !invitation.matches(previous)
        let invitedConfig = needsChange ? invitation.appliedConfig() : previous
        let restart = needsChange || !status.running
        var pairedSuccess = false
        defer {
            if !pairedSuccess && needsChange { activate(previous) }
            else if status.running && pollingActive && pollTimer == nil { startPolling() }
        }

        if restart {
            stopPolling()
            generation &+= 1
            status = VVMeshStatus()
            config = invitedConfig
            busy = true
            let hostLabel = UIDevice.current.name
            let (initial, started) = await withCheckedContinuation { cont in
                worker.reconcile(config: invitedConfig, hostname: hostLabel) { snap, running in
                    cont.resume(returning: (snap, running))
                }
            }
            status = initial
            busy = false
            guard started else { throw VVSessionError.meshJoinFailed }
        }
        let deadline = ContinuousClock.now + .seconds(20)
        while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            let snap = await pollOnce()
            try Task.checkCancellation()
            if snap.reachableIPv4Set.contains(invitation.meshIP) {
                let outcome = try await pair(invitation.cleanRequestURI)
                if needsChange { try invitedConfig.save() }
                pairedSuccess = true
                return outcome
            }
            try await Task.sleep(for: .milliseconds(350))
        }
        throw VVSessionError.meshJoinFailed
    }

    private func startPolling() {
        pollTimer?.invalidate()
        guard pollingActive else {
            pollTimer = nil
            return
        }
        pollTimer = Timer.scheduledTimer(withTimeInterval: pollInterval, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.requestPoll() }
        }
    }

    private func stopPolling() {
        pollTimer?.invalidate()
        pollTimer = nil
        scheduledPoll?.cancel()
        scheduledPoll = nil
    }

    func pollOnce() async -> VVMeshStatus {
        let token = generation
        let snap = await withCheckedContinuation { (cont: CheckedContinuation<VVMeshStatus, Never>) in
            if let pollStatusOverride {
                pollStatusOverride { s in cont.resume(returning: s) }
            } else {
                worker.pollStatus { s in cont.resume(returning: s) }
            }
        }
        if generation == token, !Task.isCancelled, status != snap { status = snap }
        return snap
    }
}
