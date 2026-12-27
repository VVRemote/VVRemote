import SwiftUI

@main
struct VVRemoteApp: App {
    @StateObject private var store = VVAppStore()

    var body: some Scene {
        WindowGroup {
            DeviceLobby()
                .vvAppEnvironment(store)
        }
    }
}

struct VVWakeFeedback: Equatable, Identifiable {
    let id: UUID
    let messageKey: String
    let isError: Bool

    init(id: UUID = UUID(), messageKey: String, isError: Bool) {
        self.id = id
        self.messageKey = messageKey
        self.isError = isError
    }

    static func resolve(macAddress: String, sent: Bool) -> VVWakeFeedback {
        if sent {
            return VVWakeFeedback(messageKey: "devices.wakeSent", isError: false)
        }
        let validPacket = VVLanDiscovery.magicPacket(macAddress: macAddress) != nil
        return VVWakeFeedback(
            messageKey: validPacket ? "devices.wakeFailed" : "devices.invalidMAC",
            isError: true
        )
    }
}

private struct DeviceLobby: View {
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL
    @EnvironmentObject private var store: VVAppStore
    @ObservedObject private var updater = VVAppUpdater.shared
    @State private var forgotten: VVDevice?
    @State private var streaming: VVDevice?
    @State private var repair: VVDevice?
    @State private var adding = false
    @State private var settings = false

    private var isLobbyActive: Bool {
        scenePhase == .active && streaming == nil && !adding && !settings
            && !showMesh && editing == nil && configuring == nil && browsingFiles == nil && sharingText == nil
    }

    private var shouldPollMesh: Bool {
        scenePhase == .active && (isLobbyActive || showMesh)
    }

    private var opportunisticUpdate: VVUpdateReport? {
        guard !store.loading, isLobbyActive, forgotten == nil, store.lastError == nil else {
            return nil
        }
        return updater.promptCandidate
    }

    @ObservedObject private var mesh = VVMeshService.shared
    @State private var editing: VVDevice?
    @State private var configuring: VVDevice?
    @State private var browsingFiles: VVDevice?
    @State private var sharingText: VVDevice?
    @State private var prefillAddress = ""
    @State private var prefillName = ""
    @State private var showMesh = false
    @State private var wasInBackground = false
    @State private var wakeFeedback: VVWakeFeedback?

    private var unpairedLanHosts: [VVLanHost] {
        let pairedIDs = Set(store.devices.map { $0.id.lowercased() })
        return store.discovered.filter { !pairedIDs.contains($0.id) }
    }

    var body: some View {
        NavigationStack {
            Group {
                if store.loading {
                    ProgressView()
                } else if store.devices.isEmpty && unpairedLanHosts.isEmpty {
                    ContentUnavailableView {
                        Label("devices.empty", systemImage: "desktopcomputer")
                    } description: {
                        Text("devices.help")
                    } actions: {
                        HStack(spacing: 14) {
                            Button("devices.pair") { adding = true }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.large)
                            Button("mesh.title") { showMesh = true }
                                .buttonStyle(.bordered)
                                .controlSize(.large)
                        }
                    }
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 24) {
                            if !store.devices.isEmpty {
                                LazyVGrid(columns: [GridItem(.adaptive(minimum: 288), spacing: 18)], spacing: 18) {
                                    ForEach(store.devices) { device in
                                        card(device)
                                    }
                                }
                            }
                            if !unpairedLanHosts.isEmpty {
                                VStack(alignment: .leading, spacing: 12) {
                                    Text("devices.discovered").font(.headline).foregroundStyle(.secondary)
                                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 288), spacing: 18)], spacing: 18) {
                                        ForEach(unpairedLanHosts) { host in
                                            lanCard(host)
                                        }
                                    }
                                }
                            }
                        }
                        .padding(24)
                    }
                    .refreshable { await store.manualRefresh() }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay(alignment: .bottom) {
                if let feedback = wakeFeedback {
                    HStack(spacing: 10) {
                        Image(systemName: feedback.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                            .foregroundStyle(feedback.isError ? Color.orange : Color.green)
                        Text(LocalizedStringKey(feedback.messageKey))
                            .font(.subheadline.weight(.medium))
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(.regularMaterial, in: Capsule())
                    .shadow(radius: 4, y: 2)
                    .padding(.horizontal, 24)
                    .padding(.bottom, 20)
                    .allowsHitTesting(false)
                    .task(id: feedback.id) {
                        try? await Task.sleep(for: .seconds(3.5))
                        if !Task.isCancelled, wakeFeedback?.id == feedback.id {
                            wakeFeedback = nil
                        }
                    }
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) {
                if let candidate = opportunisticUpdate {
                    updateBanner(candidate).padding(.horizontal, 24).padding(.top, 12)
                }
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle("devices.title")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    HStack(spacing: 6) {
                        Image("VVMark").resizable().scaledToFit().frame(width: 30, height: 30)
                        Text("app.name").font(.headline)
                    }
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    Button {
                        showMesh = true
                    } label: {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(mesh.status.running && mesh.status.bootstrap_connected ? Color.green : Color.secondary.opacity(0.4))
                                .frame(width: 8, height: 8)
                            Text("mesh.short")
                        }
                    }
                    Button("settings.title", systemImage: "gearshape") { settings = true }
                    Button("devices.pair", systemImage: "plus") { adding = true }
                }
            }
        }
        .onAppear {
            _ = VVNetworkLifecycle.shared
            store.applyWindowInterfaceStyle()
            store.setLobbyActive(isLobbyActive)
            mesh.setPollingActive(shouldPollMesh)
        }
        .onChange(of: isLobbyActive) { store.setLobbyActive(isLobbyActive) }
        .onChange(of: shouldPollMesh) { mesh.setPollingActive(shouldPollMesh) }
        .onChange(of: scenePhase) {
            if scenePhase == .background {
                wasInBackground = true
            } else if scenePhase == .active && wasInBackground {
                wasInBackground = false
                if !shouldPollMesh { VVNetworkLifecycle.shared.notifyForegroundResume() }
            }
        }
        .sheet(isPresented: $showMesh, onDismiss: {
            if !prefillAddress.isEmpty { adding = true }
        }) {
            MeshSettingsSheet(mesh: mesh) { peerIP in
                prefillAddress = "\(peerIP):47999"
            }
            .vvAppEnvironment(store)
        }
        .sheet(isPresented: $settings) { StreamSettingsView().vvAppEnvironment(store) }
        .sheet(isPresented: $adding, onDismiss: {
            repair = nil
            prefillName = ""
            prefillAddress = ""
        }) {
            PairComputer(existing: repair, prefillAddress: prefillAddress, prefillName: prefillName) { _ in
                Task { await store.reloadDevices() }
            }
            .vvAppEnvironment(store)
        }
        .sheet(item: $configuring) { device in
            StreamSettingsView(device: device).vvAppEnvironment(store)
        }
        .sheet(item: $editing) { target in
            EditDeviceSheet(device: target) { updated in
                Task { await store.edit(updated) }
            }
            .vvAppEnvironment(store)
        }
        .sheet(item: $sharingText) { target in
            VVClipboardSheet(session: store.session, device: target).vvAppEnvironment(store)
        }
        .sheet(item: $browsingFiles) { target in
            RemoteFilesSheet(session: store.session, device: target, inStream: false)
                .vvAppEnvironment(store)
        }
        .fullScreenCover(item: $streaming, onDismiss: { adding = repair != nil }) { device in
            RemoteDesktop(device: device) {
                repair = device
            }
            .vvAppEnvironment(store)
        }
        .confirmationDialog("devices.forget", isPresented: .init(
            get: { forgotten != nil }, set: { if !$0 { forgotten = nil } }
        ), presenting: forgotten) { device in
            Button("devices.forget", role: .destructive) {
                Task { await store.forget(device) }
            }
        } message: { _ in Text("devices.forgetHelp") }
        .alert("error.devices", isPresented: .init(
            get: { store.lastError != nil },
            set: { if !$0 { store.lastError = nil } }
        ), presenting: store.lastError) { _ in
            Button("action.retry") { Task { await store.manualRefresh() } }
            Button("action.cancel", role: .cancel) { store.lastError = nil }
        } message: { err in
            Text(err.localizedKey, tableName: "Session")
        }
    }

    private func updateBanner(_ candidate: VVUpdateReport) -> some View {
        let title = store.format("update.availableTitle", candidate.displayVersion)
        let firstNote = candidate.releaseNotes
            .split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .first { !$0.isEmpty }
        return HStack(spacing: 14) {
            Image(systemName: "arrow.down.circle.fill")
                .font(.title2)
                .foregroundStyle(.tint)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: title).font(.subheadline.bold())
                if let firstNote {
                    Text(verbatim: firstNote).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                } else {
                    Text("update.availableBody").font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            Spacer()
            Button("update.skip") { updater.skip(candidate) }
                .buttonStyle(.bordered)
                .controlSize(.small)
            Button("update.openRelease") { openURL(candidate.releaseURL) }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
        }
        .padding(14)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16))
    }

    private func routeColor(_ tier: VVRouteTier) -> Color? {
        switch tier {
        case .lan: return .green
        case .meshRelay: return .orange
        case .meshP2P: return .cyan
        default: return nil
        }
    }

    private func card(_ device: VVDevice) -> some View {
        let route = VVPairedRoute(device: device, discovered: store.discovered, mesh: mesh.status)
        return VStack(alignment: .leading, spacing: 16) {
            HStack {
                Image(systemName: "desktopcomputer")
                    .font(.largeTitle).foregroundStyle(.tint)
                if let color = routeColor(route.tier) {
                    Text(route.tier.label)
                        .font(.caption.bold())
                        .padding(.horizontal, 8).padding(.vertical, 3)
                        .background(color.opacity(0.18), in: Capsule())
                        .foregroundStyle(color)
                }
                Spacer()
                Menu {
                    Button("devices.streamSettings", systemImage: "slider.horizontal.3") {
                        configuring = device
                    }.disabled(device.requiresPairing)
                    Button("devices.edit", systemImage: "pencil") { editing = device }
                    if let mac = device.macAddress, !mac.isEmpty {
                        Button("devices.wake", systemImage: "bolt.horizontal") {
                            let sent = VVLanDiscovery.sendWakeOnLan(macAddress: mac)
                            wakeFeedback = VVWakeFeedback.resolve(macAddress: mac, sent: sent)
                        }
                    }
                    Button("transfer.clipboard", systemImage: "doc.on.clipboard") { sharingText = device }
                        .disabled(device.requiresPairing)
                    Button("files.title", systemImage: "folder") { browsingFiles = device }
                        .disabled(device.requiresPairing)
                    Button("devices.repair", systemImage: "link") {
                        repair = device
                        adding = true
                    }
                    Button("devices.forget", systemImage: "trash", role: .destructive) {
                        forgotten = device
                    }
                } label: {
                    Image(systemName: "ellipsis.circle").font(.title2).frame(width: 44, height: 44)
                }
                .accessibilityLabel("devices.actions")
            }
            VStack(alignment: .leading, spacing: 5) {
                Text(verbatim: device.name).font(.title3.bold()).lineLimit(1)
                Text(verbatim: device.address).foregroundStyle(.secondary).lineLimit(1)
                if !device.requiresPairing {
                    let label: LocalizedStringKey = route.tier == .lan ? "net.lanResponse" : "net.directRtt"
                    LabeledContent(label, value: VVNetworkText.ms(route.directMs))
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
            }
            Button {
                if device.requiresPairing {
                    repair = device
                    adding = true
                } else {
                    streaming = device
                }
            } label: {
                Group {
                    if device.requiresPairing {
                        Label("devices.repair", systemImage: "link")
                    } else {
                        Label("devices.connect", systemImage: "play.fill")
                    }
                }.frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
        }
        .padding(20)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 22))
    }

    private func lanCard(_ host: VVLanHost) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Image(systemName: "desktopcomputer.and.arrow.down")
                    .font(.title).foregroundStyle(.green)
                Spacer()
                Text("route.lan").font(.caption.bold()).foregroundStyle(.green)
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: host.name).font(.headline).lineLimit(1)
                Text(verbatim: host.endpoint).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            }
            Button {
                prefillAddress = host.endpoint
                prefillName = host.name
                adding = true
            } label: {
                Label("devices.pair", systemImage: "link").frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.large)
        }
        .padding(20)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 22))
    }
}
