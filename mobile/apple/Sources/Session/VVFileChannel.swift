import CryptoKit
import Foundation

enum VVTransferTarget: Equatable {
    case stream(peer: String, client: UInt64?)
    case standalone(peer: String, route: VVFileRoute? = nil)

    var peer: String {
        switch self {
        case .standalone(let peer, _), .stream(let peer, _): return peer
        }
    }
}

/// A generation can invalidate a file action but never authorize one.
/// Capture before queueing so forgetting and quickly pairing the same key
/// cannot revive an old request or reuse its file-only connection.
struct VVFileGeneration: Equatable, Sendable {
    private final class Registry: @unchecked Sendable {
        let lock = NSLock()
        var epochs = [String: UUID]()
    }

    private static let registry = Registry()
    let peer: String
    let epoch: UUID

    init(peer: String) {
        self.peer = peer
        epoch = Self.registry.lock.withLock {
            if let current = Self.registry.epochs[peer] { return current }
            let fresh = UUID()
            Self.registry.epochs[peer] = fresh
            return fresh
        }
    }

    var current: Bool { Self.registry.lock.withLock { Self.registry.epochs[peer] == epoch } }

    static func invalidateLostPeers(from previous: [VVDevice], to devices: [VVDevice]) {
        let trusted = Set(devices.filter { !$0.requiresPairing }.map(\.id))
        registry.lock.withLock {
            for device in previous where !device.requiresPairing && !trusted.contains(device.id) {
                registry.epochs[device.id] = nil
            }
        }
    }
}

struct VVTransferProgress {
    let done: UInt64
    let total: UInt64
}

/// One serial file worker owns the selection. Its bounded stream workers
/// share cancellation and logical byte counts, never individual file handles.
final class VVTransferJob: @unchecked Sendable {
    private let lock = NSLock()
    private var stopRequested: Bool?
    private let reporting = NSLock()
    private let progress: (VVTransferProgress) -> Void
    private var lastUpdate: TimeInterval = -.infinity
    private var lastDone: UInt64?
    private var bytes: UInt64 = 0
    private var committed: UInt64 = 0
    let checkpoint: VVUploadCheckpoint
    let generation: VVFileGeneration?

    init(checkpoint: VVUploadCheckpoint = VVUploadCheckpoint(), generation: VVFileGeneration? = nil,
         progress: @escaping (VVTransferProgress) -> Void = { _ in }) {
        self.checkpoint = checkpoint
        self.generation = generation
        self.progress = progress
    }

    var discarding: Bool { lock.withLock { stopRequested == true } }

    func stop(discard: Bool) {
        lock.withLock {
            if stopRequested == nil { stopRequested = discard }
        }
    }

    func check() throws {
        if lock.withLock({ stopRequested != nil }) { throw CancellationError() }
        if generation?.current == false { throw VVSessionError.authorizationDenied }
    }

    func beginItem() {
        reporting.withLock {
            lastUpdate = -.infinity
            lastDone = nil
            bytes = 0
            committed = 0
        }
    }

    var committedBytes: UInt64 { reporting.withLock { committed } }

    func didCommit(_ size: UInt64) {
        reporting.withLock { committed += size }
    }

    func report(done: UInt64, total: UInt64) {
        reporting.withLock {
            bytes = done
            emit(done: done, total: total)
        }
    }

    func advance(_ count: UInt64, total: UInt64) {
        reporting.withLock {
            bytes += count
            emit(done: bytes, total: total)
        }
    }

    // Keep notifications ordered without holding the cancellation lock.
    private func emit(done: UInt64, total: UInt64) {
        let now = ProcessInfo.processInfo.systemUptime
        guard done != lastDone, done == total || now - lastUpdate >= 0.1 else { return }
        lastDone = done
        lastUpdate = now
        progress(VVTransferProgress(done: done, total: total))
    }
}

struct VVFileMeta: Codable {
    var accepted_offset: UInt64?
    var total_bytes: UInt64?
    var effective_offset: UInt64?
    var fp_hex: String?
    var restarted: Bool?
    var mtime_ms: UInt64?
}

struct VVFileChannel {
    let handle: UInt64
    let streaming: Int32
    let peer: String
    let job: VVTransferJob
    let current: () -> Bool

    static let chunk = 64 * 1024

    func check() throws {
        try job.check()
        guard current() else { throw VVSessionError.disconnected }
    }

    static func validate(relative: String, root: String) throws {
        let parts = relative.components(separatedBy: "/")
        guard parts.first == root, parts.allSatisfy(VVSession.isFolderName) else {
            throw VVSessionError.unavailable
        }
    }

    func mkdir(base: String, relative: String) throws {
        try check()
        guard !base.isEmpty, !base.utf8.contains(0), base == base.trimmingCharacters(in: .whitespacesAndNewlines),
              !relative.isEmpty, relative.components(separatedBy: "/").allSatisfy(VVSession.isFolderName),
              vv_file_mkdir(handle, streaming, base, relative) == 0 else {
            throw VVSessionError.unavailable
        }
        try check()
    }

    /// Every successful open must have exactly one end, even for malformed
    /// metadata, local disk errors, cancellation or a replaced connection.
    func transfer(upload: Bool, spec: [String: Any], size: UInt64, fingerprint: String = "",
                  io: (UInt64, VVFileMeta) throws -> Void) throws {
        try check()
        guard let expected = Int64(exactly: size) else { throw VVSessionError.unavailable }
        let json = try JSONSerialization.data(withJSONObject: spec)
        var raw: UnsafeMutablePointer<CChar>?
        let result = vv_file_open(handle, streaming, upload ? 1 : 0, String(decoding: json, as: UTF8.self),
                                  expected, fingerprint, &raw)
        defer { if let raw { vv_free_string(raw) } }
        guard result > 0 else { throw VVSessionError.unavailable }
        let stream = UInt64(result)
        var ended = false
        defer {
            if !ended, let ptr = vv_file_end(stream, 0, job.discarding ? 1 : 0) { vv_free_string(ptr) }
        }
        try check()
        guard let raw, let meta = try? JSONDecoder().decode(VVFileMeta.self, from: Data(String(cString: raw).utf8))
        else { throw VVSessionError.unavailable }
        try io(stream, meta)
        try check()
        ended = true
        guard let reply = vv_file_end(stream, 1, 0) else { throw VVSessionError.unavailable }
        vv_free_string(reply)
    }

    static func hex(_ digest: SHA256.Digest) -> String {
        digest.map { String(format: "%02x", $0) }.joined()
    }

    static func add(_ left: UInt64, _ right: UInt64) throws -> UInt64 {
        let (total, overflow) = left.addingReportingOverflow(right)
        guard !overflow else { throw VVSessionError.unavailable }
        return total
    }
}
