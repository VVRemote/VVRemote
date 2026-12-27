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
