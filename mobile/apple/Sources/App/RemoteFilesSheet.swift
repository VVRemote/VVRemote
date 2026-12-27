import SwiftUI
import UniformTypeIdentifiers

struct RemoteFilesSheet: View {
    @Environment(\.dismiss) private var dismiss
    let session: VVSession
    let fallbackDevice: VVDevice?
    let inStream: Bool

    @State private var currentPath = ""
    @State private var listing: VVRemoteDirectoryListing?
    @State private var loading = false
    @State private var transferProgress: VVTransferProgress?
    @State private var cancelToken: VVTransferCancelToken?
    @State private var statusMessage: String?
    @State private var downloadedURL: URL?
    @State private var importing = false
    @State private var newFolderPrompt = false
    @State private var newFolderName = ""

    private var busy: Bool { loading || transferProgress != nil }

    var body: some View {
        NavigationStack {
            List {
                if let progress = transferProgress {
                    Section {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text(progress.isUpload ? "files.uploading" : "files.downloading")
                                    .font(.subheadline.bold())
                                Spacer()
                                Button("action.cancel", role: .destructive) {
                                    cancelToken?.cancel()
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                            Text(verbatim: progress.fileCount > 1
                                 ? "\(progress.currentFileName) (\(progress.fileIndex)/\(progress.fileCount))"
                                 : progress.currentFileName)
                                .font(.footnote)
                                .lineLimit(1)
                            if progress.totalBytes > 0 {
                                ProgressView(value: progress.fraction)
                                Text(verbatim: "\(ByteCountFormatter.string(fromByteCount: Int64(clamping: progress.bytesTransferred), countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: Int64(clamping: progress.totalBytes), countStyle: .file))")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(.secondary)
                            } else {
                                ProgressView()
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }

                if let statusMessage {
                    Section {
                        HStack {
                            Text(verbatim: statusMessage).font(.footnote)
                            Spacer()
                            if let downloadedURL {
                                ShareLink(item: downloadedURL) {
                                    Image(systemName: "square.and.arrow.up")
                                }
                            }
                        }
                    }
                }

                if let listing {
                    if !currentPath.isEmpty {
                        Section {
                            Button {
                                let up = !listing.parentPath.isEmpty
                                    ? listing.parentPath
                                    : InputMapping.remoteParentPath(listing.currentPath)
                                Task { await load(up) }
                            } label: {
                                Label("files.up", systemImage: "arrow.turn.left.up")
                            }
                            .disabled(busy)
                        } header: {
                            Text(verbatim: listing.currentPath)
                        }
                    }

                    if listing.mode == "roots" {
                        if !listing.quickDirs.isEmpty {
                            Section("files.quickDirs") {
                                ForEach(listing.quickDirs) { dir in
                                    Button {
                                        Task { await load(dir.path) }
                                    } label: {
                                        Label {
                                            Text(verbatim: dir.displayName)
                                        } icon: {
                                            Image(systemName: "folder.fill")
                                        }
                                    }
                                    .disabled(busy)
                                }
                            }
                        }
                        if !listing.drives.isEmpty {
                            Section("files.drives") {
                                ForEach(listing.drives) { drive in
                                    Button {
                                        Task { await load(drive.path) }
                                    } label: {
                                        Label {
                                            Text(verbatim: drive.label)
                                        } icon: {
                                            Image(systemName: "externaldrive.fill")
                                        }
                                    }
                                    .disabled(busy)
                                }
                            }
                        }
                    } else {
                        Section("files.items") {
                            ForEach(listing.entries) { item in
                                HStack {
                                    Button {
                                        if item.isDirectory {
                                            Task { await load(item.fullPath) }
                                        } else {
                                            Task { await download(item) }
                                        }
                                    } label: {
                                        HStack {
                                            Image(systemName: item.isDirectory ? "folder.fill" : "doc")
                                                .foregroundStyle(item.isDirectory ? Color.accentColor : Color.secondary)
                                            VStack(alignment: .leading, spacing: 2) {
                                                Text(verbatim: item.name).foregroundStyle(.primary)
                                                if !item.isDirectory {
                                                    Text(verbatim: ByteCountFormatter.string(
                                                        fromByteCount: Int64(clamping: item.sizeBytes), countStyle: .file))
                                                        .font(.caption).foregroundStyle(.secondary)
                                                }
                                            }
                                        }
                                    }
                                    .disabled(busy)
                                    Spacer()
                                    Button {
                                        Task { await download(item) }
                                    } label: {
                                        Image(systemName: "arrow.down.circle")
                                    }
                                    .buttonStyle(.borderless)
                                    .disabled(busy)
                                }
                            }
                        }
                    }
                } else if loading {
                    ProgressView()
                }
            }
            .overlay { if loading && listing != nil { ProgressView() } }
            .navigationTitle("files.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.done") {
                        cancelToken?.cancel()
                        dismiss()
                    }
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if !currentPath.isEmpty && !busy {
                        Button("files.newFolder", systemImage: "folder.badge.plus") {
                            newFolderName = ""
                            newFolderPrompt = true
                        }
                    }
                    Button("files.upload", systemImage: "arrow.up.doc") {
                        importing = true
                    }.disabled(busy)
                }
            }
            .task { await load("") }
            .fileImporter(
                isPresented: $importing,
                allowedContentTypes: [.item, .folder],
                allowsMultipleSelection: true
            ) { result in
                switch result {
                case .success(let urls):
                    guard !urls.isEmpty else { return }
                    Task { await upload(urls) }
                case .failure(let error):
                    statusMessage = error.localizedDescription
                }
            }
            .alert("files.newFolder", isPresented: $newFolderPrompt) {
                TextField("files.folderName", text: $newFolderName)
                Button("action.cancel", role: .cancel) {}
                Button("action.done") {
                    let folder = newFolderName.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !folder.isEmpty else { return }
                    Task {
                        if await session.createRemoteFolder(
                            baseDir: currentPath,
                            name: folder,
                            fallbackDevice: fallbackDevice
                        ) {
                            await load(currentPath)
                        } else {
                            statusMessage = VVSessionError.unavailable.localizedDescription
                        }
                    }
                }
            }
        }
    }

    @MainActor private func load(_ path: String) async {
        guard !busy else { return }
        loading = true
        defer { loading = false }
        do {
            let res: VVRemoteDirectoryListing
            do {
                res = try await session.listRemoteDirectory(path: path, fallbackDevice: fallbackDevice)
            } catch VVSessionError.unavailable where !path.isEmpty {
                res = try await session.listRemoteDirectory(path: "", fallbackDevice: fallbackDevice)
            }
            currentPath = res.mode == "roots" ? "" : res.currentPath
            listing = res
            statusMessage = nil
            downloadedURL = nil
        } catch {
            statusMessage = error.localizedDescription
        }
    }

    @MainActor private func download(_ item: VVRemoteFileItem) async {
        guard !busy else { return }
        downloadedURL = nil
        statusMessage = nil
        let token = VVTransferCancelToken()
        cancelToken = token
        transferProgress = VVTransferProgress(
            isUpload: false, currentFileName: item.name, fileIndex: 1,
            fileCount: 1, bytesTransferred: 0, totalBytes: item.sizeBytes
        )
        defer {
            transferProgress = nil
            cancelToken = nil
        }
        do {
            let saved = try await session.downloadRemoteItem(
                path: item.fullPath,
                isDirectory: item.isDirectory,
                fallbackDevice: fallbackDevice,
                cancelToken: token
            ) { progress in
                DispatchQueue.main.async { self.transferProgress = progress }
            }
            downloadedURL = URL(fileURLWithPath: saved)
            statusMessage = saved
        } catch is CancellationError {
            statusMessage = VVAppLocale.string("files.cancelled")
        } catch {
            statusMessage = error.localizedDescription
        }
    }

    @MainActor private func upload(_ urls: [URL]) async {
        guard !busy, !urls.isEmpty else { return }
        downloadedURL = nil
        statusMessage = nil
        let token = VVTransferCancelToken()
        cancelToken = token
        let targetDir = currentPath
        transferProgress = VVTransferProgress(
            isUpload: true, currentFileName: urls[0].lastPathComponent, fileIndex: 1,
            fileCount: urls.count, bytesTransferred: 0, totalBytes: 0
        )
        var stagedURLs: [URL] = []
        defer {
            let toDiscard = stagedURLs
            if !toDiscard.isEmpty {
                Task.detached(priority: .utility) {
                    for url in toDiscard { VVFileStaging.discard(url) }
                }
            }
            transferProgress = nil
            cancelToken = nil
        }
        do {
            stagedURLs = try await Task.detached(priority: .utility) {
                var copies: [URL] = []
                do {
                    for url in urls {
                        if token.isCancelled { throw CancellationError() }
                        copies.append(try VVFileStaging.copy(url))
                    }
                    return copies
                } catch {
                    for copy in copies { VVFileStaging.discard(copy) }
                    throw error
                }
            }.value
            if token.isCancelled { throw CancellationError() }
            _ = try await session.uploadLocalItems(
                stagedURLs: stagedURLs,
                remoteBaseDir: targetDir,
                fallbackDevice: fallbackDevice,
                cancelToken: token
            ) { progress in
                DispatchQueue.main.async { self.transferProgress = progress }
            }
            transferProgress = nil
            cancelToken = nil
            statusMessage = VVAppLocale.string("files.uploadComplete")
            if !targetDir.isEmpty { await load(targetDir) }
        } catch is CancellationError {
            statusMessage = VVAppLocale.string("files.cancelled")
        } catch {
            statusMessage = error.localizedDescription
        }
    }
}
