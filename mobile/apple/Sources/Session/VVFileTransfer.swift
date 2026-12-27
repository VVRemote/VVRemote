import Foundation

struct VVTransferProgress: Equatable, Sendable {
    let isUpload: Bool
    let currentFileName: String
    let fileIndex: Int
    let fileCount: Int
    let bytesTransferred: UInt64
    let totalBytes: UInt64

    var fraction: Double {
        guard totalBytes > 0 else { return 0 }
        return min(1.0, max(0.0, Double(bytesTransferred) / Double(totalBytes)))
    }
}

final class VVTransferCancelToken: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false

    var isCancelled: Bool { lock.withLock { cancelled } }

    func cancel() {
        lock.withLock { cancelled = true }
    }
}

struct VVUploadPlanItem: Equatable {
    let localURL: URL
    let relPath: String
    let sizeBytes: UInt64
}

enum VVFileTransfer {
    static let chunkSize = 256 * 1024

    static func uploadSpecJSON(
        baseDir: String,
        relPath: String,
        batchId: UInt64,
        batchIdx: Int,
        batchTotal: Int,
        batchDoneBytes: UInt64,
        batchTotalBytes: UInt64,
        batchTitle: String
    ) -> String? {
        let obj: [String: Any] = [
            "base_dir": baseDir,
            "rel_path": relPath,
            "batch_id": batchId,
            "batch_idx": batchIdx,
            "batch_total": batchTotal,
            "batch_done_bytes": batchDoneBytes,
            "batch_total_bytes": batchTotalBytes,
            "batch_title": batchTitle,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: obj) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func downloadSpecJSON(path: String, resumeOffset: UInt64 = 0) -> String? {
        let obj: [String: Any] = [
            "path": path,
            "resume_offset": resumeOffset,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: obj) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func sanitizeRelativeComponents(_ rel: String) -> [String]? {
        let normalized = rel.replacingOccurrences(of: "\\", with: "/")
        guard !normalized.isEmpty, !normalized.utf8.contains(0), !normalized.hasPrefix("/") else { return nil }
        let parts = normalized.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard !parts.isEmpty else { return nil }
        for part in parts {
            guard !part.isEmpty, part != ".", part != "..", !part.contains(":") else { return nil }
        }
        return parts
    }

    static func uniqueDestinationURL(in dir: URL, preferredName: String) -> URL {
        let fm = FileManager.default
        let safe = preferredName.isEmpty ? "download" : preferredName
        let candidate = dir.appendingPathComponent(safe)
        if !fm.fileExists(atPath: candidate.path) { return candidate }
        let stem = candidate.deletingPathExtension().lastPathComponent
        let ext = candidate.pathExtension
        for index in 1...9999 {
            let nextName = ext.isEmpty ? "\(stem) (\(index))" : "\(stem) (\(index)).\(ext)"
            let next = dir.appendingPathComponent(nextName)
            if !fm.fileExists(atPath: next.path) { return next }
        }
        return dir.appendingPathComponent("\(UUID().uuidString)-\(safe)")
    }

    static func buildUploadPlan(from stagedURLs: [URL]) throws -> (dirs: [String], files: [VVUploadPlanItem], totalBytes: UInt64) {
        let fm = FileManager.default
        var dirs: [String] = []
        var files: [VVUploadPlanItem] = []
        var totalBytes: UInt64 = 0

        func walk(_ url: URL, relPrefix: String) throws {
            let values = try url.resourceValues(forKeys: [.isSymbolicLinkKey, .isRegularFileKey, .isDirectoryKey, .fileSizeKey])
            guard values.isSymbolicLink != true else { return }
            if values.isDirectory == true {
                dirs.append(relPrefix)
                let children = try fm.contentsOfDirectory(
                    at: url,
                    includingPropertiesForKeys: [.isSymbolicLinkKey, .isRegularFileKey, .isDirectoryKey, .fileSizeKey]
                )
                for child in children.sorted(by: { $0.lastPathComponent < $1.lastPathComponent }) {
                    let name = child.lastPathComponent
                    guard !name.isEmpty, name != ".", name != "..", !name.contains("/"), !name.contains("\\") else { continue }
                    try walk(child, relPrefix: "\(relPrefix)/\(name)")
                }
            } else if values.isRegularFile == true {
                let size = UInt64(max(0, values.fileSize ?? 0))
                files.append(VVUploadPlanItem(localURL: url, relPath: relPrefix, sizeBytes: size))
                totalBytes = totalBytes &+ size
            }
        }

        for url in stagedURLs {
            let name = url.lastPathComponent
            guard !name.isEmpty, name != ".", name != "..", !name.contains("/"), !name.contains("\\") else {
                throw VVSessionError.unavailable
            }
            try walk(url, relPrefix: name)
        }
        return (dirs, files, totalBytes)
    }

    static func runChunkedUpload(
        handle: UInt64,
        isStream: Int32,
        stagedURLs: [URL],
        remoteBaseDir: String,
        cancelToken: VVTransferCancelToken?,
        onProgress: ((VVTransferProgress) -> Void)?
    ) throws -> Int {
        let plan = try buildUploadPlan(from: stagedURLs)
        guard !plan.files.isEmpty || !plan.dirs.isEmpty else { throw VVSessionError.unavailable }
        for relDir in plan.dirs {
            if cancelToken?.isCancelled == true { throw CancellationError() }
            if vv_file_mkdir(handle, isStream, remoteBaseDir, relDir) != 0 {
                throw VVSessionError.unavailable
            }
        }
        let batchId = UInt64(Date().timeIntervalSince1970 * 1000)
        let batchTitle = stagedURLs.count == 1 ? stagedURLs[0].lastPathComponent : "\(stagedURLs.count) items"
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: chunkSize)
        defer { buffer.deallocate() }

        var batchDone: UInt64 = 0
        for (idx, item) in plan.files.enumerated() {
            if cancelToken?.isCancelled == true { throw CancellationError() }
            guard let specJSON = uploadSpecJSON(
                baseDir: remoteBaseDir,
                relPath: item.relPath,
                batchId: batchId,
                batchIdx: idx,
                batchTotal: plan.files.count,
                batchDoneBytes: batchDone,
                batchTotalBytes: plan.totalBytes,
                batchTitle: batchTitle
            ) else { throw VVSessionError.unavailable }

            var metaPtr: UnsafeMutablePointer<CChar>?
            let sh = vv_file_transfer_open(handle, isStream, 1, specJSON, Int64(item.sizeBytes), nil, &metaPtr)
            var acceptedOffset: UInt64 = 0
            if let metaPtr {
                let metaStr = String(cString: metaPtr)
                vv_free_string(metaPtr)
                if let obj = try? JSONSerialization.jsonObject(with: Data(metaStr.utf8)) as? [String: Any],
                   let off = obj["accepted_offset"] as? UInt64 {
                    acceptedOffset = off
                }
            }
            guard sh > 0 else { throw VVSessionError.unavailable }
            let streamHandle = UInt64(sh)

            let fh = try FileHandle(forReadingFrom: item.localURL)
            defer { try? fh.close() }
            if acceptedOffset > 0 {
                try fh.seek(toOffset: acceptedOffset)
                batchDone = batchDone &+ acceptedOffset
            }

            let fileName = item.localURL.lastPathComponent
            onProgress?(VVTransferProgress(
                isUpload: true, currentFileName: fileName, fileIndex: idx + 1,
                fileCount: plan.files.count, bytesTransferred: batchDone, totalBytes: plan.totalBytes
            ))

            while true {
                if cancelToken?.isCancelled == true {
                    if let endPtr = vv_file_transfer_end(streamHandle, 0, 1) { vv_free_string(endPtr) }
                    throw CancellationError()
                }
                guard let chunk = try fh.read(upToCount: chunkSize), !chunk.isEmpty else { break }
                let sent: Int64 = chunk.withUnsafeBytes { raw in
                    guard let src = raw.baseAddress else { return -1 }
                    memcpy(buffer, src, chunk.count)
                    return vv_file_transfer_io(streamHandle, buffer, chunk.count)
                }
                if sent < 0 {
                    if let endPtr = vv_file_transfer_end(streamHandle, 0, 0) { vv_free_string(endPtr) }
                    throw VVSessionError.unavailable
                }
                batchDone = batchDone &+ UInt64(sent)
                onProgress?(VVTransferProgress(
                    isUpload: true, currentFileName: fileName, fileIndex: idx + 1,
                    fileCount: plan.files.count, bytesTransferred: batchDone, totalBytes: plan.totalBytes
                ))
            }

            guard let savedPtr = vv_file_transfer_end(streamHandle, 1, 0) else {
                throw VVSessionError.unavailable
            }
            vv_free_string(savedPtr)
        }
        return plan.files.count
    }

    static func runChunkedDownload(
        handle: UInt64,
        isStream: Int32,
        remotePath: String,
        isDirectory: Bool,
        saveDir: String,
        cancelToken: VVTransferCancelToken?,
        onProgress: ((VVTransferProgress) -> Void)?
    ) throws -> String {
        let baseURL = URL(fileURLWithPath: saveDir, isDirectory: true)
        try FileManager.default.createDirectory(at: baseURL, withIntermediateDirectories: true)

        if !isDirectory {
            let leaf = remotePath.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? "download"
            let finalURL = uniqueDestinationURL(in: baseURL, preferredName: leaf)
            var done: UInt64 = 0
            try downloadOneFile(
                handle: handle, isStream: isStream, remotePath: remotePath, destinationURL: finalURL,
                fileName: leaf, fileIndex: 1, fileCount: 1, batchDone: &done, batchTotal: 0,
                cancelToken: cancelToken, onProgress: onProgress
            )
            return finalURL.path
        }

        guard let walkPtr = vv_file_walk_dir_json(handle, isStream, remotePath) else {
            throw VVSessionError.disconnected
        }
        let walkRaw = String(cString: walkPtr)
        vv_free_string(walkPtr)
        guard let walkObj = try? JSONSerialization.jsonObject(with: Data(walkRaw.utf8)) as? [String: Any],
              (walkObj["ok"] as? Bool) == true else { throw VVSessionError.unavailable }
        let rootName = (walkObj["root_name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "folder"
        let totalBytes = (walkObj["total_bytes"] as? NSNumber)?.uint64Value ?? 0
        let rootURL = uniqueDestinationURL(in: baseURL, preferredName: rootName)
        try FileManager.default.createDirectory(at: rootURL, withIntermediateDirectories: true)

        if let dirs = walkObj["dirs"] as? [String] {
            for rel in dirs {
                guard let comps = sanitizeRelativeComponents(rel) else { continue }
                let sub = comps.dropFirst().reduce(rootURL) { $0.appendingPathComponent($1, isDirectory: true) }
                try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
            }
        }

        let files = (walkObj["files"] as? [[String: Any]]) ?? []
        var done: UInt64 = 0
        for (idx, fileObj) in files.enumerated() {
            if cancelToken?.isCancelled == true { throw CancellationError() }
            guard let rel = fileObj["rel"] as? String,
                  let rpath = fileObj["path"] as? String,
                  let comps = sanitizeRelativeComponents(rel) else { continue }
            let destURL = comps.dropFirst().reduce(rootURL) { $0.appendingPathComponent($1) }
            try FileManager.default.createDirectory(at: destURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try downloadOneFile(
                handle: handle, isStream: isStream, remotePath: rpath, destinationURL: destURL,
                fileName: destURL.lastPathComponent, fileIndex: idx + 1, fileCount: files.count,
                batchDone: &done, batchTotal: totalBytes, cancelToken: cancelToken, onProgress: onProgress
            )
        }
        return rootURL.path
    }

    private static func downloadOneFile(
        handle: UInt64,
        isStream: Int32,
        remotePath: String,
        destinationURL: URL,
        fileName: String,
        fileIndex: Int,
        fileCount: Int,
        batchDone: inout UInt64,
        batchTotal: UInt64,
        cancelToken: VVTransferCancelToken?,
        onProgress: ((VVTransferProgress) -> Void)?
    ) throws {
        if cancelToken?.isCancelled == true { throw CancellationError() }
        guard let specJSON = downloadSpecJSON(path: remotePath, resumeOffset: 0) else {
            throw VVSessionError.unavailable
        }
        var metaPtr: UnsafeMutablePointer<CChar>?
        let sh = vv_file_transfer_open(handle, isStream, 0, specJSON, 0, nil, &metaPtr)
        var fileTotal: UInt64 = 0
        if let metaPtr {
            let metaStr = String(cString: metaPtr)
            vv_free_string(metaPtr)
            if let obj = try? JSONSerialization.jsonObject(with: Data(metaStr.utf8)) as? [String: Any],
               let sz = obj["total_bytes"] as? NSNumber {
                fileTotal = sz.uint64Value
            }
        }
        guard sh > 0 else { throw VVSessionError.unavailable }
        let streamHandle = UInt64(sh)
        let effectiveTotal = batchTotal > 0 ? batchTotal : fileTotal

        let partURL = destinationURL.appendingPathExtension("vvpart-\(UUID().uuidString)")
        FileManager.default.createFile(atPath: partURL.path, contents: nil)
        let fh = try FileHandle(forWritingTo: partURL)
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: chunkSize)
        var committed = false
        defer {
            buffer.deallocate()
            try? fh.close()
            if !committed { try? FileManager.default.removeItem(at: partURL) }
        }

        onProgress?(VVTransferProgress(
            isUpload: false, currentFileName: fileName, fileIndex: fileIndex,
            fileCount: fileCount, bytesTransferred: batchDone, totalBytes: effectiveTotal
        ))

        while true {
            if cancelToken?.isCancelled == true {
                if let p = vv_file_transfer_end(streamHandle, 0, 0) { vv_free_string(p) }
                throw CancellationError()
            }
            let n = vv_file_transfer_io(streamHandle, buffer, chunkSize)
            if n < 0 {
                if let p = vv_file_transfer_end(streamHandle, 0, 0) { vv_free_string(p) }
                throw VVSessionError.unavailable
            }
            if n == 0 { break }
            try fh.write(contentsOf: Data(bytesNoCopy: buffer, count: Int(n), deallocator: .none))
            batchDone = batchDone &+ UInt64(n)
            onProgress?(VVTransferProgress(
                isUpload: false, currentFileName: fileName, fileIndex: fileIndex,
                fileCount: fileCount, bytesTransferred: batchDone, totalBytes: effectiveTotal
            ))
        }
        try fh.close()
        guard let endPtr = vv_file_transfer_end(streamHandle, 1, 0) else {
            throw VVSessionError.unavailable
        }
        vv_free_string(endPtr)
        try FileManager.default.moveItem(at: partURL, to: destinationURL)
        committed = true
    }
}
