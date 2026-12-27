import SwiftUI
import UIKit

@MainActor private final class StreamConnection: ObservableObject {
    enum Status {
        case connecting, waiting, displaying, failed(String), closed
    }
    @Published private(set) var status: Status = .connecting
    @Published private(set) var size = CGSize.zero
    @Published private(set) var metrics = VVStreamMetrics()
    @Published private(set) var linkHealth: VVLinkHealth = .healthy
    @Published private(set) var routeIsLan = true
    @Published private(set) var routeBitrateKbps = 30_000
    @Published var applying = false
    @Published var changeFailed = false
    private(set) var stretch = false
    @Published var scaleState: VVHostScaleState?
    @Published var fileBanner: TransferResult?
    var relayConsentPrompt: Bool {
        metrics.routeTier == .relayBlocked && VVMeshService.shared.config.relayAllowed
    }

    let session = VVSession()
    let player = VVMediaPlayer()
    let controllers = VVGameControllerManager()
    private var ended = false
    private var idleDisabled: Bool?
    private var handoverToken: UUID?

    var ready: Bool {
        if case .displaying = status { return true }
        return false
    }

    var activeStream: Bool {
        switch status {
        case .waiting, .displaying: return !ended
        default: return false
        }
    }

    func open(_ device: VVDevice, clipboardSync: Bool, denied: @escaping () -> Void) async {
        guard !ended, idleDisabled == nil else { return }
        idleDisabled = UIApplication.shared.isIdleTimerDisabled
        UIApplication.shared.isIdleTimerDisabled = true
        let settings = StreamProfile.read(
            maxFPS: UIScreen.main.maximumFramesPerSecond,
            hevc: VVMediaPlayer.supportsHEVC,
            av1: VVMediaPlayer.supportsAV1,
            edr: VVMediaPlayer.displaySupportsEDR,
            nativePixels: UIScreen.main.nativeBounds.size
        )
        stretch = settings.stretchToFit
        routeIsLan = VVStreamSettings.isLikelyLocalAddress(device.address)
        routeBitrateKbps = settings.effectiveBitrateKbps(forAddress: device.address)
        player.configureDisplay(targetFPS: settings.fps, preferEDR: settings.hdr10, stretch: settings.stretchToFit)
        controllers.bind(session: session)

        player.onRepair = { [weak session] in session?.requestRepair() }
        player.onFirstFrame = { [weak self] size in
            guard let self, !self.ended else { return }
            self.size = size
            self.status = .displaying
            Task { self.scaleState = await self.session.queryDisplayScale() }
        }
        session.onMetrics = { [weak self] m in
            guard let self, !self.ended else { return }
            self.metrics = m
        }
        session.onClipboard = { [weak self] text in
            guard let self, !self.ended, clipboardSync, UIApplication.shared.applicationState == .active else { return }
            UIPasteboard.general.string = text
        }
        session.onFileNotice = { [weak self] raw in
            if let notice = try? JSONDecoder().decode(TransferResult.self, from: Data(raw.utf8)),
               notice.kind == 2 || notice.kind == 3 { self?.fileBanner = notice }
        }

        handoverToken = VVNetworkLifecycle.shared.observeHandover { [weak self] gen, epoch in
            self?.session.notifyNetworkHandover(generation: gen, epoch: epoch)
        }

        do {
            try await session.connect(
                device, settings: settings,
                supportsAV1: VVMediaPlayer.supportsAV1,
                clipboardSync: clipboardSync,
                reachableMeshIPs: VVMeshService.shared.status.reachableIPv4Set,
                sink: player,
                onHealth: { [weak self] next in
                    guard let self, !self.ended else { return }
                    self.linkHealth = next
                    if case .reconnecting = next { self.metrics = VVStreamMetrics() }
                },
                onRouteTier: { [weak self] lan, kbps in
                    self?.routeIsLan = lan
                    self?.routeBitrateKbps = kbps
                }
            ) { [weak self] error in
                guard let self, !self.ended else { return }
                if (error as? VVSessionError) == .authorizationDenied {
                    self.end()
                    denied()
                } else { self.end(.failed(error.localizedDescription)) }
            }
            guard !ended, !ready else { return }
            status = .waiting
        } catch is CancellationError {
            end()
        } catch VVSessionError.authorizationDenied {
            guard !ended else { return }
            end()
            denied()
        } catch {
            end(.failed(error.localizedDescription))
        }
    }

    func apply(_ operation: @escaping () async -> Bool) {
        guard !applying, !ended else { return }
        applying = true
        Task {
            let ok = await operation()
            applying = false
            if !ended { changeFailed = !ok }
        }
    }

    func pushLocalClipboard() {
        guard ready, let text = UIPasteboard.general.string, !text.isEmpty else { return }
        session.sendClipboard(text)
    }

    func stepScale(_ delta: Int) {
        guard let current = scaleState else { return }
        let wanted = current.adjacent(delta)
        guard wanted != current.current else { return }
        apply { [self] in
            guard let next = await session.setDisplayScale(percent: Int32(wanted), output: current.output)
            else { return false }
            scaleState = next
            return next.current == wanted
        }
    }

    func end(_ next: Status = .closed) {
        guard !ended else { return }
        ended = true
        status = next
        fileBanner = nil
        if let handoverToken { VVNetworkLifecycle.shared.removeObserver(handoverToken) }
        handoverToken = nil
        controllers.unbind()
        player.onRepair = nil
        player.onFirstFrame = nil
        session.onMetrics = nil
        session.onCursor = nil
        session.onClipboard = nil
        session.onFileNotice = nil
        let app = UIApplication.shared
        var bgTask = UIBackgroundTaskIdentifier.invalid
        bgTask = app.beginBackgroundTask(withName: "VVRemoteClose") {
            if bgTask != .invalid {
                let expired = bgTask
                bgTask = .invalid
                app.endBackgroundTask(expired)
            }
        }
        session.close {
            DispatchQueue.main.async {
                if bgTask != .invalid {
                    let finished = bgTask
                    bgTask = .invalid
                    app.endBackgroundTask(finished)
                }
            }
        }
        player.stop()
        if let idleDisabled { app.isIdleTimerDisabled = idleDisabled }
    }
}

struct RemoteDesktop: View {
    let device: VVDevice
    let denied: () -> Void
    @State private var attempt = UUID()

    var body: some View {
        StreamContent(device: device, denied: denied, retry: { attempt = UUID() }).id(attempt)
    }
}

@MainActor private struct StreamContent: View {
    let device: VVDevice
    let denied: () -> Void
    let retry: () -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @EnvironmentObject private var store: VVAppStore
    @StateObject private var connection = StreamConnection()
    @AppStorage("input.trackpad") private var trackpad = false
    @AppStorage("input.sensitivity") private var sensitivity = 1.35
    @AppStorage("input.accelerate") private var accelerate = true
    @AppStorage("input.capsEsc") private var capsEsc = false
    @AppStorage("input.relativeMouse") private var relativeMouse = false
    @AppStorage("clipboard.sync") private var clipboardSync = true
    @AppStorage("stream.hud") private var showHUD = false
    @AppStorage("audio.mode") private var audioMode = UserDefaults.standard.object(forKey: "audio.enabled") as? Bool == false ? 1 : 0
    @State private var hardwareMouse = false

    @State private var controls = false
    @State private var keyboard = false
    @State private var privacyCurtain = false
    @State private var showFiles = false
    @State private var showExperiments = false

    private var surfaceActive: Bool {
        connection.ready && connection.linkHealth == .healthy && scenePhase == .active &&
        !controls && !showFiles && !showExperiments && connection.metrics.routeTier != .relayBlocked && !connection.changeFailed
    }

    var body: some View {
        ZStack {
            StreamSurface(
                session: connection.session, player: connection.player, frameSize: connection.size,
                trackpad: trackpad, sensitivity: sensitivity, accelerate: accelerate,
                capsLockAsEsc: capsEsc, relativeMouse: hardwareMouse && relativeMouse,
                softwareKeyboard: keyboard, stretch: connection.stretch,
                active: surfaceActive
            )
            .ignoresSafeArea()

            if showHUD && connection.ready {
                VVStatsOverlay(metrics: connection.metrics, size: connection.size)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .padding(14)
                    .allowsHitTesting(false)
            }

            switch connection.status {
            case .connecting:
                waiting("stream.connecting")
            case .waiting:
                waiting("stream.waiting")
            case .displaying:
                actions
            case .failed(let message):
                VStack(spacing: 18) {
                    Label("stream.failed", systemImage: "exclamationmark.triangle").font(.title2.bold())
                    Text(verbatim: message).multilineTextAlignment(.center)
                    HStack(spacing: 18) {
                        Button("action.close") { close() }.buttonStyle(.bordered)
                        Button("action.retry", action: retry).buttonStyle(.borderedProminent)
                    }
                }
                .padding(28)
                .frame(maxWidth: 430)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 24))
            case .closed:
                Color.black.ignoresSafeArea()
            }
            if connection.activeStream {
                if connection.relayConsentPrompt {
                    relayBanner.frame(maxHeight: .infinity, alignment: .top).padding(.top, 16)
                } else {
                    VVRecoveryOverlay(health: connection.linkHealth,
                                      waitingForP2P: connection.metrics.routeTier == .relayBlocked)
                }
            }
            if let notice = connection.fileBanner {
                VVTransferBanner(notice: notice).task(id: notice.transfer_id) {
                    try? await Task.sleep(for: .seconds(4))
                    if !Task.isCancelled { connection.fileBanner = nil }
                }
            }
        }
        .background(Color.black)
        .statusBarHidden()
        .persistentSystemOverlays(.hidden)
        .interactiveDismissDisabled()
        .task {
            connection.session.setObservability(showHUD)
            await connection.open(device, clipboardSync: clipboardSync) {
                denied()
                dismiss()
            }
        }
        .onDisappear { if !showFiles && !showExperiments { connection.end() } }
        .onReceive(connection.controllers.$hasHardwareMouse) { hardwareMouse = $0 }
        .onChange(of: surfaceActive) {
            connection.controllers.updateState(active: surfaceActive, relativeMouse: relativeMouse)
            if !surfaceActive { keyboard = false }
        }
        .onChange(of: showHUD) { connection.session.setObservability(showHUD) }
        .onChange(of: relativeMouse) {
            connection.controllers.updateState(active: surfaceActive, relativeMouse: relativeMouse)
        }
        .onChange(of: scenePhase) {
            if scenePhase != .active { controls = false; keyboard = false }
            if scenePhase == .background { close() }
            else if scenePhase == .active && connection.activeStream { connection.session.requestRepair() }
        }
        .alert("stream.changeFailed", isPresented: $connection.changeFailed) {
            Button("action.close", role: .cancel) {}
        }
        .sheet(isPresented: $showFiles) {
            RemoteFilesSheet(session: connection.session, fallbackDevice: device, inStream: true)
        }
        .sheet(isPresented: $showExperiments) {
            ExperimentsSheet(session: connection.session,
                             supportedMask: connection.metrics.supportedExperimentsMask)
        }
    }

    private var relayBanner: some View {
        HStack(spacing: 14) {
            Image(systemName: "network.badge.shield.half.filled").foregroundStyle(.orange)
            Text("stream.relayPrompt").font(.footnote)
            Button("stream.allowRelay") {
                connection.apply {
                    guard connection.relayConsentPrompt else { return false }
                    return await connection.session.setRelayConsent(allowed: true) != nil
                }
            }
                .disabled(connection.applying)
                .buttonStyle(.borderedProminent).controlSize(.small)
            Button("stream.disconnect", role: .destructive) { close() }
                .buttonStyle(.bordered).controlSize(.small)
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
        .background(.regularMaterial, in: Capsule())
    }

    private func waiting(_ title: LocalizedStringKey) -> some View {
        VStack(spacing: 18) {
            ProgressView().tint(.white)
            Text(title).font(.headline)
            Text(verbatim: device.name).foregroundStyle(.secondary)
            Button("action.cancel") { close() }.buttonStyle(.bordered)
        }.foregroundStyle(.white).tint(.white)
    }

    @ViewBuilder private var actions: some View {
        if controls {
            Color.clear.ignoresSafeArea().contentShape(Rectangle())
                .onTapGesture { controls = false }
        }
        if keyboard && surfaceActive {
            ShortcutAccessoryBar(session: connection.session) { keyboard = false }
                .frame(maxHeight: .infinity, alignment: .top)
                .padding(.top, 12)
        }
        VVControlsButton(controls: $controls) { sidebar }
    }

    private var sidebar: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Text(verbatim: device.name).font(.headline).lineLimit(1)
                Group {
                    switch connection.metrics.routeTier {
                    case .meshRelay:
                        HStack {
                            Text("route.relay")
                            Text(verbatim: "· \(max(1, connection.routeBitrateKbps / 1000)) Mbps")
                        }
                    case .relayBlocked: Text("route.blocked")
                    default:
                        Text(verbatim: store.format(connection.routeIsLan ? "stream.routeLan" : "stream.routeRemote",
                                                    max(1, connection.routeBitrateKbps / 1000)))
                    }
                }.font(.caption).foregroundStyle(.secondary)
                Divider()
                Toggle("stream.trackpad", isOn: $trackpad)
                if trackpad { Text("stream.trackpadHelp").font(.footnote).foregroundStyle(.secondary) }
                if hardwareMouse {
                    Toggle("stream.relativeMouse", isOn: $relativeMouse)
                }
                Toggle("stream.hud", isOn: $showHUD)
                liveControls
                if let scale = connection.scaleState {
                    HStack {
                        Text("stream.scale").font(.subheadline)
                        Spacer()
                        Button("-") { connection.stepScale(-1) }.buttonStyle(.bordered)
                        Text(verbatim: "\(scale.current)%").font(.subheadline.monospacedDigit())
                        Button("+") { connection.stepScale(1) }.buttonStyle(.bordered)
                    }
                }

                Button("stream.keyboard", systemImage: "keyboard") {
                    controls = false
                    keyboard.toggle()
                }
                Button("files.title", systemImage: "folder") {
                    controls = false
                    showFiles = true
                }
                Button("exp.title", systemImage: "slider.horizontal.3") {
                    controls = false
                    showExperiments = true
                }
                Button("stream.pushClipboard", systemImage: "doc.on.clipboard") {
                    connection.pushLocalClipboard()
                    controls = false
                }
                Button("stream.disconnect", systemImage: "power", role: .destructive) { close() }
            }
            .padding(18)
        }
        .frame(width: 268)
        .frame(maxHeight: 470)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20))
    }

    @ViewBuilder private var liveControls: some View {
        let locked = connection.metrics.privacyScreenActive
        Group {
            if connection.metrics.virtualDisplayCapable || locked {
                Toggle("stream.privacyScreen", isOn: Binding(get: { locked }, set: { enabled in
                    connection.apply {
                        await connection.session.setPrivacyScreen(enabled, restoreCurtain: privacyCurtain)
                    }
                }))
            }
            Toggle("stream.privacyCurtain", isOn: Binding(get: { locked || privacyCurtain }, set: { enabled in
                connection.apply {
                    guard await connection.session.setPrivacyCurtain(enabled) else { return false }
                    privacyCurtain = enabled
                    return true
                }
            })).disabled(locked)
            Picker("settings.audioRoute", selection: Binding(get: { locked ? 0 : audioMode }, set: { value in
                connection.apply {
                    guard let mode = VVAudioOutputMode(rawValue: value),
                          await connection.session.setAudioOutputMode(mode) else { return false }
                    audioMode = value
                    return true
                }
            })) {
                Text("audio.ipad").tag(0)
                Text("audio.host").tag(1)
                Text("audio.both").tag(2)
            }.pickerStyle(.segmented).disabled(locked)
        }.disabled(connection.applying || connection.linkHealth != .healthy)
    }

    private func close() {
        connection.end()
        dismiss()
    }
}
