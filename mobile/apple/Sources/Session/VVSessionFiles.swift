import Foundation

struct VVRemoteFileItem: Identifiable, Equatable {
    let name: String
    let fullPath: String
    let isDirectory: Bool
    let sizeBytes: UInt64
    let modifiedMs: UInt64

    var id: String { fullPath }
}

struct VVRemoteFileLocation: Decodable, Identifiable, Equatable {
    let kind: String?
    let label: String
    let path: String

    // Two Windows known folders can point to the same redirected directory.
    var id: String { (kind ?? "") + "\u{0}" + path }
}

struct VVRemoteDirectoryListing: Equatable {
    let mode: String
    let currentPath: String
    let parentPath: String
    let quickDirs: [VVRemoteFileLocation]
    let drives: [VVRemoteFileLocation]
    let entries: [VVRemoteFileItem]
}

private struct DirectoryReply: Decodable {
    struct Entry: Decodable {
        let name: String
        let fullPath: String?
        let isDir: Bool
        let size: UInt64
        let mtimeMs: UInt64
    }
    let ok: Bool
    let mode: String
    let path: String?
    let parent: String?
    let defaultReceiveDir: String?
    let quickDirs: [VVRemoteFileLocation]?
    let drives: [VVRemoteFileLocation]?
    let entries: [Entry]?
}

extension VVSession {
    // File operations never occupy the input, clipboard, playback or connection queues.
    // A missing stream is a disconnect, never permission to launch a separate transfer.
    private func performFile<T>(_ target: VVTransferTarget, job: VVTransferJob, listing: Bool = false,
                                _ run: @escaping (VVFileChannel) throws -> T) async throws -> T {
        try Task.checkCancellation()
        let generation = job.generation ?? VVFileGeneration(peer: target.peer)
        guard generation.peer == target.peer else { throw VVSessionError.authorizationDenied }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                fileWorker.async { [self] in
                    continuation.resume(with: Result {
                        try job.check()
                        guard generation.current else { throw VVSessionError.authorizationDenied }
                        switch target {
                        case .stream(let peer, let client):
                            guard let client, activeClient(for: peer) == client else {
                                throw VVSessionError.disconnected
                            }
                            _ = try Self.pairedFileDevice(peer)
                            let channel = VVFileChannel(handle: client, streaming: 1, peer: peer, job: job) {
                                generation.current && self.activeClient(for: peer) == client
                            }
                            try channel.check()
                            return try run(channel)
                        case .standalone(let peer, let route):
                            return try withFileBrowser(peer: peer, route: route, generation: generation,
                                                       job: job, listing: listing, run)
                        }
                    })
                }
            }
        } onCancel: {
            job.stop(discard: false)
        }
    }

    private static func pairedFileDevice(_ peer: String) throws -> VVDevice {
        // Reload trust for each action. A stale sheet or a discovery result cannot authorize an endpoint.
        guard VVEnrollment.validKey(peer), let device = try VVKeychain.devices().first(where: { $0.id == peer }),
              !device.requiresPairing else { throw VVSessionError.authorizationDenied }
        return device
    }

    static func withPairedIdentity<T>(_ peer: String, _ run: (UInt64, VVDevice, String) throws -> T) throws -> T {
        let device = try pairedFileDevice(peer)
        let identity = try VVKeychain.openIdentity(allowCreation: false)
        defer { vv_destroy_identity(identity.handle) }
        return try run(identity.handle, device, identity.uuid)
    }

    func listRemoteDirectory(path: String, target: VVTransferTarget) async throws -> VVRemoteDirectoryListing {
        guard !path.utf8.contains(0) else { throw VVSessionError.unavailable }
        return try await performFile(target, job: VVTransferJob(), listing: true) { channel in
            guard let ptr = vv_file_list_json(channel.handle, channel.streaming, path) else {
                throw VVSessionError.disconnected
            }
            defer { vv_free_string(ptr) }
            try channel.check()
            return try Self.parseDirectoryJSON(String(cString: ptr), requestedPath: path)
        }
    }

    func createRemoteFolder(baseDir: String, name: String, target: VVTransferTarget) async throws {
        guard Self.isFolderName(name) else { throw VVSessionError.unavailable }
        try await performFile(target, job: VVTransferJob()) { channel in
            try channel.mkdir(base: baseDir, relative: name)
        }
    }

    func downloadRemoteItem(_ item: VVRemoteFileItem, to directory: URL?, target: VVTransferTarget,
                            job: VVTransferJob) async throws -> URL {
        try await performFile(target, job: job) { channel in
            try channel.download(item, to: directory)
        }
    }

    func uploadLocalFile(_ source: URL, to base: String, target: VVTransferTarget,
                         job: VVTransferJob) async throws {
        try await performFile(target, job: job) { channel in
            job.beginItem()
            let staged = try VVFileStaging.copy(source)
            defer { VVFileStaging.discard(staged) }
            try channel.upload(staged, to: base)
            job.checkpoint.advanceItem()
        }
    }

    static func isFolderName(_ name: String) -> Bool {
        !name.isEmpty && name == name.trimmingCharacters(in: .whitespacesAndNewlines) &&
        name != "." && name != ".." && !name.contains("/") && !name.contains("\\") &&
        !name.contains(":") && !name.utf8.contains(where: { $0 < 32 })
    }

    static func parseDirectoryJSON(_ raw: String, requestedPath: String) throws -> VVRemoteDirectoryListing {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        guard let reply = try? decoder.decode(DirectoryReply.self, from: Data(raw.utf8)),
              reply.ok, ["roots", "dir", "offer"].contains(reply.mode)
        else { throw VVSessionError.unavailable }
        let current = reply.mode == "roots" ? "" : (reply.path ?? requestedPath)
        let parent = reply.parent ?? ""
        guard !current.utf8.contains(0), !parent.utf8.contains(0),
              reply.mode == "roots" || (!current.isEmpty && reply.entries != nil)
        else { throw VVSessionError.unavailable }

        func locations(_ rows: [VVRemoteFileLocation]?) -> [VVRemoteFileLocation] {
            var seen = Set<String>()
            return (rows ?? []).filter {
                !$0.path.isEmpty && !$0.path.utf8.contains(0) && seen.insert($0.id).inserted
            }
        }

        // Resolve names using the host's separators. Foundation URL paths are always POSIX here.
        let windows = !current.hasPrefix("/") && current.contains("\\")
        let sep = windows ? "\\" : "/"
        let prefix = current.hasSuffix(sep) ? current : current + sep
        var seen = Set<String>()
        let entries = (reply.entries ?? []).compactMap { row -> VVRemoteFileItem? in
            let name = row.name
            guard !name.isEmpty, name != ".", name != "..", !name.utf8.contains(0),
                  !name.contains("/"), !(windows && name.contains("\\")) else { return nil }
            let full = reply.mode == "offer" ? (row.fullPath ?? "") : prefix + name
            guard !full.isEmpty, !full.utf8.contains(0), seen.insert(full).inserted else { return nil }
            return VVRemoteFileItem(name: name, fullPath: full, isDirectory: row.isDir,
                                    sizeBytes: row.size, modifiedMs: row.mtimeMs)
        }
        var quick = locations(reply.quickDirs)
        if reply.mode == "roots", let receive = reply.defaultReceiveDir, !receive.isEmpty,
           !receive.utf8.contains(0), !quick.contains(where: { $0.path == receive }) {
            quick.insert(VVRemoteFileLocation(kind: "receive", label: "", path: receive), at: 0)
        }
        return VVRemoteDirectoryListing(mode: reply.mode, currentPath: current, parentPath: parent,
                                        quickDirs: quick, drives: locations(reply.drives),
                                        entries: entries)
    }
}
