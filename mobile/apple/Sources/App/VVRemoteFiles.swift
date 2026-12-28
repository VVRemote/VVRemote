import SwiftUI
import UniformTypeIdentifiers

@MainActor struct RemoteFilesSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scene
    @EnvironmentObject private var store: VVAppStore
    @ObservedObject private var history = VVTransferHistory.shared
    @State private var browserID = UUID()
    let session: VVSession
    let device: VVDevice
    let inStream: Bool

    private enum PickerPurpose { case file, folder, destination }
    @State private var purpose = PickerPurpose.file
    @State private var importing = false
    @State private var pendingUpload: VVUploadSelection?
    @State private var uploadItem: String?
    @State private var newFolderPrompt = false
    @State private var newFolderName = ""
    @State private var listing: VVRemoteDirectoryListing?
    @State private var failedPath: String?
    @State private var status: String?
    @State private var downloadedURL: URL?
    @State private var destination: URL?
    @State private var task: Task<Void, Never>?
    @State private var operation: UUID?
    @State private var transfer: VVTransferJob?
    @State private var progress: VVTransferProgress?
    @State private var stopping = false

    private var path: String { listing?.currentPath ?? "" }
    private var busy: Bool { operation != nil || history.running(for: device.id) }
    private var writable: Bool { listing?.mode == "dir" && !path.isEmpty && !busy }
    private var target: VVTransferTarget {
        if inStream { return .stream(peer: device.id, client: session.activeClient(for: device.id)) }
        let mesh = VVMeshService.shared
        let route = VVFileRoute(sheet: browserID, network: VVNetworkLifecycle.shared.generation,
                                mesh: mesh.generation, meshIPs: mesh.status.reachableIPv4Set,
                                lanConfirmed: store.discovered.contains { $0.id == device.id.lowercased() })
        return .standalone(peer: device.id, route: route)
    }

    private func stopBrowsing() {
        task?.cancel()
        if !inStream { session.closeFileBrowser(sheet: browserID) }
    }

    nonisolated static func savedDownloadMessage(
        for savedURL: URL,
        preference: String? = nil,
        defaults: UserDefaults = .standard
    ) -> String {
        let filename = savedURL.lastPathComponent
        let display = (filename.isEmpty || filename == "/") ? savedURL.path : filename
        return VVAppLocale.format("transfer.saved", preference: preference, defaults: defaults, [display])
    }

    var body: some View {
        NavigationStack {
            List {
                if busy && transfer == nil { ProgressView() }
                interruptedTransfers
                if let status {
                    Section {
                        HStack {
                            Text(verbatim: status)
                                .font(.footnote)
                                .foregroundStyle(failedPath != nil ? Color.red : Color.primary)
                            Spacer()
                            if let failedPath {
                                Button("action.retry") { load(failedPath) }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                    .disabled(busy)
                            }
                        }
                        if let downloadedURL {
                            ShareLink(item: downloadedURL) { Label("transfer.share", systemImage: "square.and.arrow.up") }
                        }
                    }
                }
                Group {
                    Section {
                        Menu {
                            Button("transfer.pickFolder") { pick(.destination) }
                            Button("transfer.defaultFolder") { destination = nil }
                        } label: {
                            LabeledContent("transfer.saveTo") {
                                if let destination { Text(verbatim: destination.lastPathComponent) }
                                else { Text("transfer.defaultFolder") }
                            }
                        }
                    } header: {
                        Text(verbatim: device.name)
                    } footer: {
                        if path.isEmpty { Text("transfer.selectDestination") }
                    }
                    if let listing { browser(listing) }
                }.disabled(busy)
            }
            .safeAreaInset(edge: .top) {
                if let transfer {
                    progressRow(transfer).padding().background(.bar)
                }
            }
            .navigationTitle("files.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("action.done") { dismiss() }
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    Button("transfer.reload", systemImage: "arrow.clockwise") { load(path) }.disabled(busy)
                    Button("files.newFolder", systemImage: "folder.badge.plus") {
                        newFolderName = ""
                        newFolderPrompt = true
                    }.disabled(!writable)
                    Menu {
                        Button("files.upload", systemImage: "doc") { pick(.file) }
                        Button("transfer.uploadFolder", systemImage: "folder") { pick(.folder) }
                    } label: {
                        Label("files.upload", systemImage: "arrow.up.doc")
                    }.disabled(!writable)
                }
            }
            .onAppear { if listing == nil { load("") } }
            .onChange(of: history.running(for: device.id)) { _, running in
                // A prior sheet may still be draining its streams when this one opens.
                if !running, listing == nil, failedPath == nil, !busy { load("") }
            }
            .onDisappear { stopBrowsing() }
            .onChange(of: scene) { if scene == .background { stopBrowsing() } }
            .onReceive(NotificationCenter.default.publisher(for: VVKeychain.devicesDidChangeNotification)) { _ in
                if !inStream { session.closeFileBrowser(sheet: browserID) }
            }
            .fileImporter(isPresented: $importing, allowedContentTypes: purpose == .file ? [.item] : [.folder],
                          allowsMultipleSelection: purpose != .destination) { result in
                switch result {
                case .success(let urls):
                    guard let first = urls.first else { return }
                    failedPath = nil
                    if purpose == .destination { destination = first }
                    else if let choice = VVUploadSelection(urls, destination: path) { pendingUpload = choice }
                    else { status = VVAppLocale.string("transfer.invalidSelection") }
                case .failure(let error):
                    failedPath = nil
                    status = error.localizedDescription
                }
            }
            .confirmationDialog("transfer.uploadHere", isPresented: Binding(
                get: { pendingUpload != nil }, set: { if !$0 { pendingUpload = nil } }
            ), titleVisibility: .visible, presenting: pendingUpload) { choice in
                Button("transfer.uploadHere") {
                    guard writable, path == choice.destination else { return }
                    start(VVFileRequest(peer: device.id, item: .upload(choice)))
                }
                Button("action.cancel", role: .cancel) {}
            } message: { choice in
                Text(verbatim: choice.message(confirming: true))
            }
            .alert("files.newFolder", isPresented: $newFolderPrompt) {
                TextField("files.folderName", text: $newFolderName)
                Button("action.cancel", role: .cancel) {}
                Button("action.done") { createFolder() }.disabled(!VVSession.isFolderName(newFolderName))
            }
        }
    }

    @ViewBuilder private func browser(_ listing: VVRemoteDirectoryListing) -> some View {
        if !path.isEmpty {
            Section {
                Button {
                    load(listing.parentPath.isEmpty ? InputMapping.remoteParentPath(path) : listing.parentPath)
                } label: {
                    Label("files.up", systemImage: "arrow.turn.left.up")
                }
            } header: { Text(verbatim: path).textCase(nil) }
        }
        if listing.mode == "roots" {
            if listing.quickDirs.isEmpty && listing.drives.isEmpty {
                Section {
                    emptyFolderRow
                }
            } else {
                if !listing.quickDirs.isEmpty {
                    Section("files.quickDirs") {
                        ForEach(listing.quickDirs) { location($0, icon: "folder.fill") }
                    }
                }
                if !listing.drives.isEmpty {
                    Section("files.drives") {
                        ForEach(listing.drives) { location($0, icon: "externaldrive.fill") }
                    }
                }
            }
        } else {
            Section("files.items") {
                if listing.entries.isEmpty {
                    emptyFolderRow
                } else {
                    ForEach(listing.entries) { item in
                        HStack {
                            Button {
                                if item.isDirectory { load(item.fullPath) }
                                else { download(item) }
                            } label: {
                                HStack {
                                    Image(systemName: item.isDirectory ? "folder.fill" : "doc")
                                        .foregroundStyle(item.isDirectory ? Color.accentColor : Color.secondary)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(verbatim: item.name).foregroundStyle(.primary)
                                        if !item.isDirectory {
                                            Text(verbatim: bytes(item.sizeBytes)).font(.caption).foregroundStyle(.secondary)
                                        }
                                    }
                                }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                            }.buttonStyle(.plain)
                            Button { download(item) } label: {
                                Image(systemName: "arrow.down.circle").frame(width: 44, height: 44)
                            }
                            .accessibilityLabel("transfer.download")
                            .accessibilityValue(Text(verbatim: item.name))
                            .buttonStyle(.borderless)
                        }
                    }
                }
            }
        }
    }

    private var emptyFolderRow: some View {
        Label("files.emptyFolder", systemImage: "folder")
            .foregroundStyle(.secondary)
    }

    @ViewBuilder private var interruptedTransfers: some View {
        let rows = history.records(for: device.id)
        if !rows.isEmpty {
            Section("transfer.interrupted") {
                ForEach(rows) { row in
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            switch row.request.item {
                            case .upload(let choice):
                                Label("files.upload", systemImage: "arrow.up.doc")
                                let index = row.request.checkpoint.nextItem
                                if choice.sources.indices.contains(index) {
                                    Text(verbatim: VVAppLocale.format("transfer.uploadItem",
                                        [String(index + 1), String(choice.sources.count),
                                         choice.sources[index].lastPathComponent]))
                                }
                                Text(verbatim: choice.destination).foregroundStyle(.secondary)
                            case .download(let item, let dir):
                                Label("transfer.download", systemImage: "arrow.down.doc")
                                Text(verbatim: item.fullPath)
                                if let dir { Text(verbatim: dir.lastPathComponent).foregroundStyle(.secondary) }
                                else { Text("transfer.defaultFolder").foregroundStyle(.secondary) }
                            }
                            if let value = row.progress, value.total > 0 {
                                Text(verbatim: VVAppLocale.format("transfer.progress",
                                    [bytes(value.done), bytes(value.total)]))
                            }
                            if let error = row.failure { Text(verbatim: error).foregroundStyle(.red) }
                            else { Text("transfer.paused").foregroundStyle(.secondary) }
                        }.font(.footnote)
                        Spacer()
                        Button(LocalizedStringKey(row.failure == nil ? "transfer.resume" : "action.retry")) {
                            start(row.request)
                        }.buttonStyle(.bordered)
                        Button("transfer.removeRecord", systemImage: "xmark") {
                            history.remove(row.id, peer: device.id)
                        }.labelStyle(.iconOnly).buttonStyle(.borderless)
                    }
                }
            }.disabled(busy)
        }
    }

    private func location(_ dir: VVRemoteFileLocation, icon: String) -> some View {
        Button { load(dir.path) } label: {
            Label { Text(verbatim: dir.displayName) } icon: { Image(systemName: icon) }
        }
    }

    private func progressRow(_ job: VVTransferJob) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let uploadItem { Text(verbatim: uploadItem).lineLimit(2) }
            if let progress, progress.total > 0 {
                ProgressView(value: Double(progress.done), total: Double(max(1, progress.total))) {
                    Text(verbatim: VVAppLocale.format("transfer.progress", [bytes(progress.done), bytes(progress.total)]))
                }
            } else { ProgressView("transfer.preparing") }
            if stopping { Text("transfer.stopping").font(.footnote) }
            HStack {
                Button("transfer.pause") { stop(job, discard: false) }
                Spacer()
                Button("action.cancel", role: .destructive) { stop(job, discard: true) }
            }.buttonStyle(.borderless).disabled(stopping)
            Text("transfer.pauseHelp").font(.footnote).foregroundStyle(.secondary)
        }
    }

    private func stop(_ job: VVTransferJob, discard: Bool) {
        stopping = true
        job.stop(discard: discard)
    }

    private func bytes(_ value: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .file)
    }

    private func pick(_ selection: PickerPurpose) {
        purpose = selection
        importing = true
    }

    private func run(request: VVFileRequest? = nil,
                     loadingPath: String? = nil,
                     action: @escaping @MainActor (VVTransferJob, VVTransferTarget) async throws -> Void) {
        guard !busy else { return }
        let token = UUID()
        let selected = target
        let job = request?.makeJob { update in
            DispatchQueue.main.async { if operation == token { progress = update } }
        } ?? VVTransferJob()
        if let request, !history.begin(request, target: selected, job: job) { return }
        operation = token
        downloadedURL = nil
        failedPath = nil
        status = nil
        progress = nil
        stopping = false
        if request != nil { transfer = job }
        task = Task {
            defer {
                if operation == token {
                    uploadItem = nil
                    transfer = nil
                    operation = nil
                    task = nil
                }
            }
            do {
                try await action(job, selected)
                if let request { history.finish(request, job: job) }
            } catch {
                if let request {
                    let failure = error is CancellationError ? nil : error.localizedDescription
                    history.finish(request, job: job, interrupted: !job.discarding, failure: failure, progress: progress)
                    if job.discarding { status = VVAppLocale.string("transfer.cancelled") }
                } else if !(error is CancellationError) {
                    failedPath = loadingPath
                    status = error.localizedDescription
                }
            }
        }
    }

    private func load(_ requested: String) {
        run(loadingPath: requested) { _, selected in
            let result = try await session.listRemoteDirectory(path: requested, target: selected)
            try Task.checkCancellation()
            listing = result
        }
    }

    private func createFolder() {
        let base = path, name = newFolderName
        run { _, selected in
            try await session.createRemoteFolder(baseDir: base, name: name, target: selected)
            listing = try await session.listRemoteDirectory(path: base, target: selected)
        }
    }

    private func download(_ item: VVRemoteFileItem) {
        start(VVFileRequest(peer: device.id, item: .download(item, destination)))
    }

    private func start(_ request: VVFileRequest) {
        run(request: request) { job, selected in
            switch request.item {
            case .download(let item, let dir):
                let saved = try await session.downloadRemoteItem(item, to: dir, target: selected, job: job)
                guard request.generation.current else { return }
                downloadedURL = dir == nil ? saved : nil
                status = Self.savedDownloadMessage(for: saved)
            case .upload(let choice):
                for index in choice.sources.indices.dropFirst(job.checkpoint.nextItem) {
                    let url = choice.sources[index]
                    try job.check()
                    try Task.checkCancellation()
                    progress = nil
                    uploadItem = VVAppLocale.format("transfer.uploadItem",
                        [String(index + 1), String(choice.sources.count), url.lastPathComponent])
                    // Only one private copy of a selected root exists at a time.
                    try await session.uploadLocalFile(url, to: choice.destination, target: selected, job: job)
                }
                guard request.generation.current else { return }
                status = choice.message(confirming: false)
                if path == choice.destination,
                   let updated = try? await session.listRemoteDirectory(path: choice.destination, target: selected) {
                    listing = updated
                }
            }
        }
    }
}
