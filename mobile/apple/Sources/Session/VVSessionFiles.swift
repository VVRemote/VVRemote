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
    let quickDirs: [VVRemoteFileLocation]?
    let drives: [VVRemoteFileLocation]?
    let entries: [Entry]?
}

extension VVSession {
    // Rust waits for the transfer in download_item_json. Never put that wait on
    // the input, playback, or connection queues. Bind queued work to one client.
    private func performFile<T>(for handle: UInt64?, _ operation: @escaping () throws -> T) async throws -> T {
        try Task.checkCancellation()
        return try await withCheckedThrowingContinuation { continuation in
            fileWorker.async { [self] in
                guard handle == activeClient else {
                    continuation.resume(throwing: VVSessionError.disconnected)
                    return
                }
                continuation.resume(with: Result { try operation() })
            }
        }
    }

    private func withFileHandle<T>(
        fallbackDevice: VVDevice?,
        _ operation: @escaping (UInt64, Int32) throws -> T
    ) async throws -> T {
        let client = activeClient
        return try await performFile(for: client) {
            if let client { return try operation(client, 1) }
            guard let fallbackDevice else { throw VVSessionError.disconnected }
            // The sheet may still hold an old device after unpairing or revocation.
            guard let stored = try VVKeychain.devices().first(where: { $0.id == fallbackDevice.id }),
                  !stored.requiresPairing, VVEnrollment.validKey(stored.id)
            else { throw VVSessionError.authorizationDenied }
            let id = try VVKeychain.openIdentity(allowCreation: false)
            defer { vv_destroy_identity(id.handle) }
            for endpoint in stored.candidateAddresses() {
                let fs = vv_file_connect(id.handle, endpoint, stored.id)
                guard fs != 0 else { continue }
                defer { vv_file_close(fs) }
                return try operation(fs, 0)
            }
            throw VVSessionError.unreachable
        }
    }

    func listRemoteDirectory(path: String, fallbackDevice: VVDevice? = nil) async throws -> VVRemoteDirectoryListing {
        guard !path.utf8.contains(0) else { throw VVSessionError.unavailable }
        return try await withFileHandle(fallbackDevice: fallbackDevice) { handle, isStream in
            guard let ptr = vv_file_list_json(handle, isStream, path) else { throw VVSessionError.disconnected }
            defer { vv_free_string(ptr) }
            return try Self.parseDirectoryJSON(String(cString: ptr), requestedPath: path)
        }
    }

    func createRemoteFolder(baseDir: String, name: String, fallbackDevice: VVDevice? = nil) async -> Bool {
        guard !baseDir.isEmpty, !baseDir.utf8.contains(0), Self.isFolderName(name) else { return false }
        return (try? await withFileHandle(fallbackDevice: fallbackDevice) { handle, isStream in
            vv_file_mkdir(handle, isStream, baseDir, name)
        }) == 0
    }

    static func isFolderName(_ name: String) -> Bool {
        !name.isEmpty && name == name.trimmingCharacters(in: .whitespacesAndNewlines) &&
        name != "." && name != ".." && !name.contains("/") && !name.contains("\\") &&
        !name.contains(":") && !name.utf8.contains(where: { $0 < 32 })
    }

    func downloadRemoteItem(
        path: String,
        isDirectory: Bool,
        fallbackDevice: VVDevice? = nil,
        cancelToken: VVTransferCancelToken? = nil,
        onProgress: ((VVTransferProgress) -> Void)? = nil
    ) async throws -> String {
        guard !path.isEmpty, !path.utf8.contains(0) else { throw VVSessionError.unavailable }
        return try await withFileHandle(fallbackDevice: fallbackDevice) { handle, isStream in
            let saveDir = VVPlayback.downloadsDirectoryPath()
            guard !saveDir.isEmpty else { throw VVSessionError.unavailable }
            return try VVFileTransfer.runChunkedDownload(
                handle: handle,
                isStream: isStream,
                remotePath: path,
                isDirectory: isDirectory,
                saveDir: saveDir,
                cancelToken: cancelToken,
                onProgress: onProgress
            )
        }
    }

    func uploadLocalItems(
        stagedURLs: [URL],
        remoteBaseDir: String,
        fallbackDevice: VVDevice? = nil,
        cancelToken: VVTransferCancelToken? = nil,
        onProgress: ((VVTransferProgress) -> Void)? = nil
    ) async throws -> Int {
        guard !stagedURLs.isEmpty, !remoteBaseDir.utf8.contains(0) else { throw VVSessionError.unavailable }
        return try await withFileHandle(fallbackDevice: fallbackDevice) { handle, isStream in
            try VVFileTransfer.runChunkedUpload(
                handle: handle,
                isStream: isStream,
                stagedURLs: stagedURLs,
                remoteBaseDir: remoteBaseDir,
                cancelToken: cancelToken,
                onProgress: onProgress
            )
        }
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
        return VVRemoteDirectoryListing(mode: reply.mode, currentPath: current, parentPath: parent,
                                        quickDirs: locations(reply.quickDirs), drives: locations(reply.drives),
                                        entries: entries)
    }
}
