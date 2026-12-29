import CryptoKit
import Foundation

extension VVFileChannel {
    private struct Upload {
        let path: URL
        let relative: String
        let size: UInt64
    }

    func upload(_ staged: URL, to base: String) throws {
        try check()
        guard !base.isEmpty, !base.utf8.contains(0),
              base == base.trimmingCharacters(in: .whitespacesAndNewlines) else {
            throw VVSessionError.unavailable
        }
        let root = staged.lastPathComponent
        var files = [Upload]()
        var empty = [String]()
        var total: UInt64 = 0
        let fm = FileManager.default
        let sent = job.checkpoint.committed
        var seen = Set<String>()
        var paths = Set<String>()
        var pending = [(staged, root)]
        while let (url, relative) = pending.popLast() {
            try check()
            try Self.validate(relative: relative, root: root)
            guard seen.count < 12_000, seen.insert(relative.lowercased()).inserted else {
                throw VVSessionError.unavailable
            }
            let info = try url.resourceValues(forKeys: [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey])
            guard info.isSymbolicLink != true else { throw VVSessionError.unavailable }
            if info.isDirectory == true {
                let children = try fm.contentsOfDirectory(at: url, includingPropertiesForKeys: nil)
                guard children.count <= 12_000 - seen.count - pending.count else {
                    throw VVSessionError.unavailable
                }
                if children.isEmpty { empty.append(relative) }
                for child in children { pending.append((child, relative + "/" + child.lastPathComponent)) }
            } else {
                guard info.isRegularFile == true, let bytes = info.fileSize, bytes >= 0 else {
                    throw VVSessionError.unavailable
                }
                paths.insert(relative)
                if sent.contains(relative) { continue }
                total = try Self.add(total, UInt64(bytes))
                files.append(Upload(path: url, relative: relative, size: UInt64(bytes)))
            }
        }

        try job.checkpoint.validate(peer: peer, base: base, files: paths, empty: Set(empty))
        job.report(done: 0, total: total)
        try VVFileBatch.run(count: empty.count, job: job) { index in
            try mkdir(base: base, relative: empty[index])
        }
        let folder = files.first?.relative != root
        let batch = UInt64.random(in: 1...UInt64.max)
        try VVFileBatch.run(count: files.count, job: job, reserveLast: true) { index in
            let file = files[index]
            try check()
            let input = try FileHandle(forReadingFrom: file.path)
            defer { try? input.close() }
            let fp = try Self.uploadFingerprint(input, size: file.size, modified: file.path)
            let spec: [String: Any] = [
                "base_dir": base, "rel_path": file.relative, "fp_hex": fp,
                "batch_title": folder ? root : "", "batch_id": folder ? batch : 0,
                "batch_idx": index + 1, "batch_total": files.count,
                "batch_done_bytes": job.committedBytes, "batch_total_bytes": total
            ]
            try transfer(upload: true, spec: spec, size: file.size) { stream, meta in
                guard var offset = meta.accepted_offset, offset <= file.size else {
                    throw VVSessionError.unavailable
                }
                try input.seek(toOffset: offset)
                job.advance(offset, total: total)
                while offset < file.size {
                    try check()
                    let count = Int(min(UInt64(Self.chunk), file.size - offset))
                    guard var data = try input.read(upToCount: count), !data.isEmpty else {
                        throw VVSessionError.unavailable
                    }
                    let sent = data.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) in
                        vv_file_io(stream, buffer.bindMemory(to: UInt8.self).baseAddress, buffer.count)
                    }
                    guard sent == Int64(data.count) else { throw VVSessionError.disconnected }
                    offset += UInt64(sent)
                    job.advance(UInt64(sent), total: total)
                }
                // Commit only the private snapshot that was fingerprinted at open.
                guard try Self.uploadFingerprint(input, size: file.size, modified: file.path) == fp else {
                    throw VVSessionError.unavailable
                }
            }
            job.didCommit(file.size)
            job.checkpoint.markCommitted(file.relative)
        }
    }

    // VSP-FP1 matches file_transfer_fs.rs, including overlapping samples for
    // files between 64 and 128 KiB. A restaged immutable copy keeps its mtime.
    static func uploadFingerprint(_ input: FileHandle, size: UInt64, modified url: URL) throws -> String {
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        guard let modified = attributes[.modificationDate] as? Date,
              let mtime = UInt64(exactly: max(0, modified.timeIntervalSince1970 * 1000).rounded(.down))
        else { throw VVSessionError.unavailable }
        return try fingerprint(input, size: size, mtime: mtime)
    }

    static func fingerprint(_ input: FileHandle, size: UInt64, mtime: UInt64) throws -> String {
        guard try input.seekToEnd() == size else { throw VVSessionError.unavailable }
        var digest = SHA256()
        digest.update(data: Data("VSP-FP1".utf8))
        for value in [size, mtime] {
            withUnsafeBytes(of: value.littleEndian) { digest.update(bufferPointer: $0) }
        }
        func sample(offset: UInt64, count: Int) throws {
            try input.seek(toOffset: offset)
            guard let data = try input.read(upToCount: count), data.count == count else {
                throw VVSessionError.unavailable
            }
            digest.update(data: data)
        }
        if size > 0 { try sample(offset: 0, count: Int(min(size, UInt64(chunk)))) }
        if size > UInt64(chunk) { try sample(offset: size - UInt64(chunk), count: chunk) }
        return hex(digest.finalize())
    }
}
