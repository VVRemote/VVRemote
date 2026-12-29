import Foundation

extension VVRemoteFileLocation {
    var displayName: String {
        switch kind {
        case "receive": return VVAppLocale.string("transfer.hostFolder")
        case "desktop": return VVAppLocale.string("files.desktop")
        case "downloads": return VVAppLocale.string("files.downloads")
        case "documents": return VVAppLocale.string("files.documents")
        default: return label
        }
    }
}

/// Freeze the selected destination before confirmation. Two selected paths
/// with the same leaf would silently replace each other on the host.
struct VVUploadSelection: Equatable {
    let sources: [URL]
    let destination: String

    init?(_ urls: [URL], destination: String) {
        guard !urls.isEmpty, urls.count <= 12_000, !destination.isEmpty, !destination.utf8.contains(0) else { return nil }
        var names = Set<String>()
        for url in urls {
            let leaf = url.lastPathComponent
            guard url.isFileURL, VVSession.isFolderName(leaf), names.insert(leaf.lowercased()).inserted else {
                return nil
            }
        }
        self.sources = urls
        self.destination = destination
    }

    func message(confirming: Bool) -> String {
        if sources.count == 1 {
            return VVAppLocale.format(confirming ? "transfer.confirmUpload" : "transfer.uploaded",
                                      [sources[0].lastPathComponent, destination])
        }
        return VVAppLocale.format(confirming ? "transfer.confirmMany" : "transfer.uploadedMany",
                                  [String(sources.count), destination])
    }
}

enum VVFileStaging {
    // The transfer worker discards its private copy after closing the stream.
    // A new launch also removes copies left behind by a terminated process.
    private static let workspace: URL = {
        let fm = FileManager.default
        let base = fm.temporaryDirectory.appendingPathComponent("vv-uploads", isDirectory: true)
        let old = (try? fm.contentsOfDirectory(at: base, includingPropertiesForKeys: nil)) ?? []
        for dir in old where UUID(uuidString: dir.lastPathComponent) != nil {
            try? fm.removeItem(at: dir)
        }
        return base.appendingPathComponent(UUID().uuidString, isDirectory: true)
    }()

    static func copy(_ url: URL) throws -> URL {
        let name = url.lastPathComponent
        guard url.isFileURL, !name.isEmpty, name != "/", name != ".", name != ".." else {
            throw VVSessionError.unavailable
        }
        let granted = url.startAccessingSecurityScopedResource()
        defer { if granted { url.stopAccessingSecurityScopedResource() } }
        let fm = FileManager.default
        let unique = workspace.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try fm.createDirectory(at: unique, withIntermediateDirectories: true)
        let staged = unique.appendingPathComponent(name)
        do {
            let values = try url.resourceValues(forKeys: [.isSymbolicLinkKey, .isRegularFileKey, .isDirectoryKey])
            guard values.isSymbolicLink != true, values.isRegularFile == true || values.isDirectory == true
            else { throw VVSessionError.unavailable }
            try fm.copyItem(at: url, to: staged)
            return staged
        } catch {
            try? fm.removeItem(at: unique)
            throw error
        }
    }

    static func discard(_ staged: URL) {
        let dir = staged.deletingLastPathComponent()
        guard dir.deletingLastPathComponent().standardizedFileURL.path == workspace.standardizedFileURL.path,
              UUID(uuidString: dir.lastPathComponent) != nil else { return }
        try? FileManager.default.removeItem(at: dir)
    }
}
