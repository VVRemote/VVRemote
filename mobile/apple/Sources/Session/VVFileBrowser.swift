import Foundation

/// Short-lived hints captured by the presenting sheet. No room secrets, local
/// credentials or grants are stored with the route.
struct VVFileRoute: Equatable {
    let sheet: UUID
    let network: UInt64
    let mesh: UInt64
    let meshIPs: Set<String>
    let lanConfirmed: Bool
}

struct VVFileScope: Equatable {
    let route: VVFileRoute
    let peer: String
    let controller: String
    let addresses: [String]
    var pairingEpoch: UUID?
}

/// Access is serialized on VVSession.fileWorker. Only the standalone file ALPN
/// is retained. Each operation must first reload the saved peer and identity.
final class VVFileBrowser: @unchecked Sendable {
    private let state: (UInt64) -> Int32
    private let release: (UInt64) -> Void
    private var current: (scope: VVFileScope, handle: UInt64)?
    private(set) var revision: UInt64 = 0

    init(state: @escaping (UInt64) -> Int32 = { vv_file_state($0) },
         release: @escaping (UInt64) -> Void = { vv_file_close($0) }) {
        self.state = state
        self.release = release
    }

    deinit { close() }

    func close(sheet: UUID? = nil) {
        guard let old = current, sheet == nil || old.scope.route.sheet == sheet else { return }
        current = nil
        release(old.handle)
    }

    func use<T>(scope: VVFileScope, listing: Bool, open: () throws -> UInt64,
                perform: (UInt64) throws -> T) throws -> T {
        revision &+= 1
        if current?.scope != scope { close() }
        if let cached = current {
            let status = state(cached.handle)
            if status > 0 {
                do { return try perform(cached.handle) }
                catch {
                    let after = state(cached.handle)
                    close()
                    // Never repeat a write or a directory error on a live
                    // connection. Only a stale read can reconnect once.
                    if after < 0 { throw VVSessionError.connection(Int64(after)) }
                    guard listing, after == 0, !(error is CancellationError) else { throw error }
                }
            } else {
                close()
                if status < 0 { throw VVSessionError.connection(Int64(status)) }
            }
        }
        let handle = try open()
        guard handle > 0 else { throw VVSessionError.unreachable }
        current = (scope, handle)
        do { return try perform(handle) }
        catch {
            let status = state(handle)
            close()
            if status < 0 { throw VVSessionError.connection(Int64(status)) }
            throw error
        }
    }
}

extension VVSession {
    func closeFileBrowser(sheet: UUID? = nil) {
        fileWorker.async { [fileBrowser] in fileBrowser.close(sheet: sheet) }
    }

    func withFileBrowser<T>(peer: String, route: VVFileRoute?, generation: VVFileGeneration,
                            job: VVTransferJob, listing: Bool,
                            _ perform: (VVFileChannel) throws -> T) throws -> T {
        do {
            return try Self.withPairedIdentity(peer) { identity, device, controller in
                let addresses = device.candidateAddresses(reachableMeshIPs: route?.meshIPs ?? [],
                                                          lanConfirmed: route?.lanConfirmed ?? false)
                guard !addresses.isEmpty else { throw VVSessionError.unreachable }
                func open() throws -> UInt64 {
                    try job.check()
                    guard generation.current else { throw VVSessionError.authorizationDenied }
                    if addresses.count == 1 {
                        let handle = vv_file_connect(identity, addresses[0], device.id)
                        guard handle != 0 else { throw VVSessionError.unreachable }
                        return handle
                    }
                    let encoded = try JSONEncoder().encode(addresses)
                    let handle = vv_file_connect_any(identity, String(decoding: encoded, as: UTF8.self), device.id)
                    guard handle > 0 else { throw VVSessionError.connection(handle) }
                    return UInt64(handle)
                }
                func run(_ handle: UInt64) throws -> T {
                    try job.check()
                    guard generation.current else { throw VVSessionError.authorizationDenied }
                    return try perform(VVFileChannel(handle: handle, streaming: 0, peer: peer,
                                                     job: job, current: { generation.current }))
                }
                guard let route else {
                    let handle = try open()
                    defer { vv_file_close(handle) }
                    return try run(handle)
                }
                let scope = VVFileScope(route: route, peer: peer, controller: controller,
                                        addresses: addresses, pairingEpoch: generation.epoch)
                let result = try fileBrowser.use(scope: scope, listing: listing, open: open, perform: run)
                let expected = fileBrowser.revision
                fileWorker.asyncAfter(deadline: .now() + .seconds(20)) { [weak fileBrowser] in
                    if fileBrowser?.revision == expected { fileBrowser?.close() }
                }
                return result
            }
        } catch {
            fileBrowser.close(sheet: route?.sheet)
            throw error
        }
    }
}
