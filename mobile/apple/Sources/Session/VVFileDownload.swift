import CryptoKit
import Foundation

struct VVDownloadManifest: Decodable {
    struct Entry: Decodable {
        let path: String
        let rel: String
        let size: UInt64
    }
    let ok: Bool
    let root_name: String
    let is_folder: Bool
    let files: [Entry]
    let dirs: [String]
    let total_bytes: UInt64

    static func make(item: VVRemoteFileItem, walk: Data?) throws -> Self {
        guard VVSession.isFolderName(item.name), !item.fullPath.isEmpty, !item.fullPath.utf8.contains(0),
              !item.fullPath.hasPrefix("offer:") else { throw VVSessionError.unavailable }
        if !item.isDirectory {
            let file = Entry(path: item.fullPath, rel: item.name, size: item.sizeBytes)
            return Self(ok: true, root_name: item.name, is_folder: false, files: [file], dirs: [],
                        total_bytes: item.sizeBytes)
        }
        guard let walk, let result = try? JSONDecoder().decode(Self.self, from: walk), result.ok, result.is_folder,
              result.root_name == item.name, result.dirs.count + result.files.count <= 12_000 else {
            throw VVSessionError.unavailable
        }
        var total: UInt64 = 0
        var paths: Set<String> = []
        for relative in result.dirs + result.files.map(\.rel) {
            try VVFileChannel.validate(relative: relative, root: item.name)
            guard paths.insert(relative.lowercased()).inserted else { throw VVSessionError.unavailable }
        }
        let separator = item.fullPath.hasPrefix("/") ? "/" : "\\"
        for file in result.files {
            let suffix = file.rel.dropFirst(item.name.count).replacingOccurrences(of: "/", with: separator)
            guard suffix.hasPrefix(separator), file.path == item.fullPath + suffix else {
                throw VVSessionError.unavailable
            }
            total = try VVFileChannel.add(total, file.size)
        }
        guard total == result.total_bytes else { throw VVSessionError.unavailable }
        return result
    }
}

extension VVFileMeta {
    func checkedOffset(size: UInt64, requested: UInt64, fingerprint: String) throws -> UInt64 {
        guard total_bytes == size, let fp = fp_hex, VVEnrollment.validKey(fp),
              let offset = effective_offset, offset <= size,
              offset == 0 || (offset == requested && fp == fingerprint && restarted == false)
        else { throw VVSessionError.unavailable }
        return offset
    }
}

extension VVFileChannel {
    func download(_ item: VVRemoteFileItem, to selected: URL?) throws -> URL {
        try check()
        var walk: Data?
        if item.isDirectory {
            guard !item.fullPath.utf8.contains(0), let ptr = vv_file_walk_json(handle, streaming, item.fullPath)
            else { throw VVSessionError.unavailable }
            defer { vv_free_string(ptr) }
            walk = Data(String(cString: ptr).utf8)
        }
        let manifest = try VVDownloadManifest.make(item: item, walk: walk)
        let fm = FileManager.default
        let destination: URL
        if let selected {
            guard selected.isFileURL else { throw VVSessionError.unavailable }
            destination = selected
        } else {
            let downloads = VVPlayback.downloadsDirectoryPath()
            guard !downloads.isEmpty else { throw VVSessionError.unavailable }
            destination = URL(fileURLWithPath: downloads, isDirectory: true)
        }
        let scoped = selected?.startAccessingSecurityScopedResource() == true
        defer { if scoped { selected?.stopAccessingSecurityScopedResource() } }
        // Resume privately, keyed by paired identity and absolute remote path.
        // Never trust a .part file from a user-selected destination or an offer.
        let cache = try fm.url(for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        let key = Self.hex(SHA256.hash(data: Data((peer + "\0" + item.fullPath).utf8)))
        let scratch = cache.appendingPathComponent("VVTransfers", isDirectory: true)
            .appendingPathComponent(key, isDirectory: true)
        try fm.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { if job.discarding { try? fm.removeItem(at: scratch) } }
        job.report(done: 0, total: manifest.total_bytes)
        var done: UInt64 = 0
        var complete = [(URL, String)]()
        for file in manifest.files {
            try check()
            let part = try receive(file, scratch: scratch, done: done, total: manifest.total_bytes)
            complete.append((part, file.rel))
            done += file.size
        }
        try check()
        // Publish the complete selection together. Do not merge existing directories
        // or overwrite a user's same-named file. Empty folders also survive.
        let stage = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try fm.createDirectory(at: stage, withIntermediateDirectories: false)
        var staged: [(part: URL, local: URL)] = []
        var published = false
        defer {
            // A pause or an unavailable Files provider must not lose chunks
            // that already passed the remote EOF and size checks.
            if !published && !job.discarding {
                for file in staged { try? fm.moveItem(at: file.local, to: file.part) }
            }
            try? fm.removeItem(at: stage)
        }
        let root = stage.appendingPathComponent(item.name, isDirectory: item.isDirectory)
        if item.isDirectory { try fm.createDirectory(at: root, withIntermediateDirectories: false) }
        for dir in manifest.dirs {
            try check()
            try fm.createDirectory(at: stage.appendingPathComponent(dir, isDirectory: true),
                                   withIntermediateDirectories: true)
        }
        for (part, rel) in complete {
            try check()
            let local = stage.appendingPathComponent(rel)
            try fm.createDirectory(at: local.deletingLastPathComponent(), withIntermediateDirectories: true)
            try fm.moveItem(at: part, to: local)
            staged.append((part, local))
        }
        try check()
        let saved = try Self.publish(root, to: destination, folder: item.isDirectory)
        published = true
        try? fm.removeItem(at: scratch)
        return saved
    }

    private func receive(_ file: VVDownloadManifest.Entry, scratch: URL, done: UInt64, total: UInt64) throws -> URL {
        let fm = FileManager.default
        let key = Self.hex(SHA256.hash(data: Data(file.rel.utf8)))
        let part = scratch.appendingPathComponent(key + ".part")
        let record = scratch.appendingPathComponent(key + ".json")
        var resume: UInt64 = 0
        var fingerprint = ""
        if let attrs = try? fm.attributesOfItem(atPath: part.path) {
            guard attrs[.type] as? FileAttributeType == .typeRegular else { throw VVSessionError.unavailable }
            if let bytes = (attrs[.size] as? NSNumber)?.uint64Value, bytes <= file.size,
               let data = try? Data(contentsOf: record),
               let previous = try? JSONDecoder().decode(VVFileMeta.self, from: data),
               previous.total_bytes == file.size, let fp = previous.fp_hex, VVEnrollment.validKey(fp) {
                resume = bytes
                fingerprint = fp
            }
        }
        let spec: [String: Any] = ["path": file.path, "resume_offset": resume]
        try transfer(upload: false, spec: spec, size: file.size, fingerprint: fingerprint) { stream, meta in
            var offset = try meta.checkedOffset(size: file.size, requested: resume, fingerprint: fingerprint)
            if offset == 0, !fm.createFile(atPath: part.path, contents: nil) { throw VVSessionError.unavailable }
            let output = try FileHandle(forWritingTo: part)
            defer { try? output.close() }
            try output.truncate(atOffset: offset)
            try output.seek(toOffset: offset)
            try JSONEncoder().encode(meta).write(to: record, options: .atomic)
            job.report(done: done + offset, total: total)
            var buffer = Data(count: Self.chunk)
            while true {
                try check()
                let count = buffer.withUnsafeMutableBytes { (raw: UnsafeMutableRawBufferPointer) in
                    vv_file_io(stream, raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
                }
                guard count >= 0, count <= Int64(buffer.count), UInt64(count) <= file.size - offset else {
                    throw VVSessionError.unavailable
                }
                if count == 0 { break }
                try output.write(contentsOf: buffer.prefix(Int(count)))
                offset += UInt64(count)
                job.report(done: done + offset, total: total)
            }
            guard offset == file.size else { throw VVSessionError.unavailable }
            try output.synchronize()
        }
        return part
    }

    static func publish(_ source: URL, to directory: URL, folder: Bool) throws -> URL {
        let fm = FileManager.default
        let ext = folder ? "" : source.pathExtension
        let name = ext.isEmpty ? source.lastPathComponent : source.deletingPathExtension().lastPathComponent
        for index in 0...10_000 {
            let stem = index == 0 ? name : "\(name) (\(index))"
            let file = ext.isEmpty ? stem : "\(stem).\(ext)"
            let target = directory.appendingPathComponent(file, isDirectory: folder)
            do {
                try fm.moveItem(at: source, to: target)
                return target
            } catch let error as CocoaError where error.code == .fileWriteFileExists {
                continue
            }
        }
        throw VVSessionError.unavailable
    }
}
