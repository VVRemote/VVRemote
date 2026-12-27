import SwiftUI
import UIKit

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
    @StateObject private var options: VVDeviceOptions
    @State private var editingViewport = false
    @State private var panel = 0
    @State private var confirmDisconnect = false
    @State private var adjust = false
    private var trackpad: Bool { options.value(.trackpad, false) }
    private var sensitivity: Double { options.value(.gain, 1.35) }
    private var accelerate: Bool { options.value(.accelerate, true) }
    private var capsEsc: Bool { options.value(.caps, false) }
    private var relativeMouse: Bool { options.value(.relative, false) }
    private var clipboardSync: Bool { options.value(.clipboard, true) }
    private var showHUD: Bool { options.value(.hud, false) }
    private var audioMode: Int { options.value(.audio, 0) }
    private var privacyCurtain: Bool { options.value(.privacyCurtain, false) }

    init(device: VVDevice, denied: @escaping () -> Void, retry: @escaping () -> Void) {
        self.device = device
        self.denied = denied
        self.retry = retry
        _options = StateObject(wrappedValue: VVDeviceOptions(device.id))
    }
    @State private var hardwareMouse = false

    @State private var controls = false
    @State private var keyboard = false
    @State private var keyDeck = false
    @State private var showFiles = false
    @State private var showExperiments = false
    @State private var showDiagnostics = false
    @State private var confirmPrivacyRecovery = false

    private var surfaceActive: Bool {
        connection.ready && connection.linkHealth == .healthy && scenePhase == .active &&
        !controls && !showFiles && !showExperiments && !showDiagnostics && !editingViewport && !adjust &&
        !confirmDisconnect && !confirmPrivacyRecovery && !connection.observing &&
        connection.metrics.routeTier != .relayBlocked && !connection.changeFailed
    }

    var body: some View {
        ZStack {
            StreamSurface(
                session: connection.session, player: connection.player, frameSize: connection.size,
                trackpad: trackpad, sensitivity: sensitivity, accelerate: accelerate,
                capsLockAsEsc: capsEsc, relativeMouse: hardwareMouse && relativeMouse,
                softwareKeyboard: keyboard, stretch: connection.stretch,
                active: surfaceActive, viewportState: options.viewport,
                editingViewport: editingViewport && !connection.observing && scenePhase == .active,
                commitViewport: { options.saveViewport($0) }, localCursor: options.value(.cursor, true),
                virtualMouse: options.value(.virtualMouse, false) && !keyDeck && !keyboard && !(hardwareMouse && relativeMouse)
            )
            .ignoresSafeArea()

            if showHUD && connection.ready && !connection.observing {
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
                if !connection.observing { actions }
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
            let exit = dismiss
            connection.picture.onClose = { [weak connection] in
                guard let connection else { return }
                connection.end()
                exit()
            }
            await connection.open(device, options: options, clipboardSync: clipboardSync) {
                denied()
                dismiss()
            }
        }
        .onDisappear {
            if !showFiles && !showExperiments && !showDiagnostics && !adjust && !connection.observing {
                connection.end()
            }
        }
        .onReceive(connection.controllers.$hasHardwareMouse) { hardwareMouse = $0 }
        .onChange(of: surfaceActive) {
            connection.controllers.updateState(active: surfaceActive, relativeMouse: relativeMouse)
            if !surfaceActive { keyboard = false; keyDeck = false }
        }
        .onChange(of: showHUD) { connection.session.setObservability(showHUD) }
        .onChange(of: relativeMouse) {
            connection.controllers.updateState(active: surfaceActive, relativeMouse: relativeMouse)
        }
        .onChange(of: scenePhase) {
            connection.session.setObservation(scenePhase != .active || connection.observing)
            if scenePhase != .active { controls = false; keyboard = false; editingViewport = false }
            if scenePhase == .background { connection.picture.sceneChanged(background: true) }
            if scenePhase == .active {
                connection.picture.sceneChanged(background: false)
                if connection.activeStream { connection.session.requestRepair() }
            }
        }
        .alert("stream.changeFailed", isPresented: $connection.changeFailed) {
            Button("action.close", role: .cancel) {}
        }
        .sheet(isPresented: $showFiles) {
            RemoteFilesSheet(session: connection.session, fallbackDevice: device, inStream: true)
        }
        .sheet(isPresented: $adjust) {
            VVLiveVideoEditor(options: options, tier: connection.metrics.routeTier) { edit in
                await connection.changeVideo(edit, options: options)
            }.vvAppEnvironment(store)
        }
        .sheet(isPresented: $showExperiments) {
            ExperimentsSheet(session: connection.session,
                             supportedMask: connection.metrics.supportedExperimentsMask, options: options)
                .vvAppEnvironment(store)
        }
        .sheet(isPresented: $showDiagnostics) {
            VVDiagnosticsSheet(session: connection.session, metrics: connection.metrics,
                               stunProbe: connection.stunProbe)
                .vvAppEnvironment(store)
        }
        .confirmationDialog("privacy.recoveryTitle", isPresented: $confirmPrivacyRecovery, titleVisibility: .visible) {
            Button("privacy.recoveryConfirm", role: .destructive) {
                connection.confirmStartupPrivacyRecovery(options: options)
            }
            Button("action.cancel", role: .cancel) {
                connection.setPrivacyRecoveryHolding(false)
            }
        } message: {
            Text("privacy.recoveryWarning")
        }
        .onChange(of: confirmPrivacyRecovery) {
            if !confirmPrivacyRecovery { connection.setPrivacyRecoveryHolding(false) }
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
            Text(connection.privacyRecoveryBusy ? "privacy.recoveryProgress" : title).font(.headline)
            Text(verbatim: device.name).foregroundStyle(.secondary)
            if connection.privacyRecoveryFailed {
                Text("privacy.recoveryError").font(.footnote).foregroundStyle(.orange)
                    .multilineTextAlignment(.center)
            }
            if connection.canOfferStartupPrivacyRecovery {
                Button("privacy.recoveryAction") {
                    connection.setPrivacyRecoveryHolding(true)
                    confirmPrivacyRecovery = true
                }
                .buttonStyle(.borderedProminent)
                .disabled(connection.privacyRecoveryBusy)
            }
            Button("action.cancel") { close() }.buttonStyle(.bordered)
        }.foregroundStyle(.white).tint(.white).padding(24)
    }

    @ViewBuilder private var actions: some View {
        if editingViewport {
            HStack(spacing: 14) {
                Button("stream.resetZoom") { options.saveViewport(.init()) }
                Button("action.done") { editingViewport = false }.buttonStyle(.borderedProminent)
            }
            .padding(12)
            .background(.regularMaterial, in: Capsule())
            .frame(maxHeight: .infinity, alignment: .top).padding(.top, 12)
        } else {
            if controls {
                Color.clear.ignoresSafeArea().contentShape(Rectangle())
                    .onTapGesture { controls = false }
            }
            if keyDeck && surfaceActive {
                VVKeyDeck(session: connection.session) { keyDeck = false }
                    .frame(maxHeight: .infinity, alignment: .bottom).padding(12)
            } else if keyboard && surfaceActive {
                ShortcutAccessoryBar(session: connection.session) { keyboard = false }
                    .frame(maxHeight: .infinity, alignment: .top).padding(.top, 12)
            }
            VVControlsButton(controls: $controls) { sidebar }
        }
    }

    private var sidebar: some View {
        VStack(spacing: 12) {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: device.name).font(.headline).lineLimit(1)
                    HStack(spacing: 5) {
                        Text(routeName)
                        Text(verbatim: "· \(max(1, connection.routeBitrateKbps / 1000)) Mbps")
                    }.font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(role: .destructive) { confirmDisconnect = true } label: {
                    Image(systemName: "power").frame(width: 44, height: 44)
                }.accessibilityLabel("stream.disconnect")
            }
            Picker("stream.controls", selection: $panel) {
                Text("stream.actions").tag(0)
                Text("settings.video").tag(1)
                Text("stream.input").tag(2)
            }.pickerStyle(.segmented)
            ScrollView {
                VStack(alignment: .leading, spacing: 15) {
                    if panel == 0 { primaryActions }
                    if panel == 1 { videoControls }
                    if panel == 2 { inputControls }
                }
                .padding(.vertical, 4)
                .frame(maxWidth: .infinity, alignment: .leading)
                .disabled(connection.applying || connection.linkHealth != .healthy)
            }
        }
        .padding(16)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20))
        .confirmationDialog("stream.confirmDisconnect", isPresented: $confirmDisconnect, titleVisibility: .visible) {
            Button("stream.disconnect", role: .destructive) { close() }
            Button("action.cancel", role: .cancel) {}
        }
    }

    private var routeName: LocalizedStringKey {
        switch connection.metrics.routeTier {
        case .lan: "route.lan"
        case .meshP2P: "route.p2p"
        case .meshRelay: "route.relay"
        case .relayBlocked: "route.blocked"
        case .unknown: "route.unknown"
        }
    }

    @ViewBuilder private var primaryActions: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 112), spacing: 8)], spacing: 8) {
            tile("stream.keyboard", "keyboard") { controls = false; keyboard = true }
            tile("keyboard.full", "rectangle.split.3x3") { controls = false; keyDeck = true }
            tile("files.title", "folder") { controls = false; showFiles = true }
            tile("stream.adjust", "slider.horizontal.3") { controls = false; adjust = true }
            tile("stream.panZoom", "plus.magnifyingglass") { controls = false; editingViewport = true }
            tile("diag.title", "waveform.path.ecg") { controls = false; showDiagnostics = true }
        }
        Divider()
        liveControls
        Toggle("stream.hud", isOn: options.binding(.hud, false))
        Button("stream.pushClipboard", systemImage: "doc.on.clipboard") { connection.pushLocalClipboard(); controls = false }
            .frame(minHeight: 44)
    }

    private func tile(_ title: LocalizedStringKey, _ symbol: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 6) {
                Image(systemName: symbol).font(.title3)
                Text(title).font(.subheadline).multilineTextAlignment(.center)
            }.frame(maxWidth: .infinity, minHeight: 62)
        }.buttonStyle(.bordered)
    }

    @ViewBuilder private var videoControls: some View {
        HStack {
            Text(verbatim: "\(Int(connection.size.width))×\(Int(connection.size.height))")
            Spacer()
            Text(verbatim: "\(connection.metrics.targetFPS) FPS · \(connection.metrics.codec.label)")
        }.font(.subheadline).monospacedDigit()
        Button("stream.adjust", systemImage: "slider.horizontal.3") { controls = false; adjust = true }
            .frame(minHeight: 44)
        if let scale = connection.scaleState {
            Divider()
            Text("stream.scale").font(.headline)
            HStack {
                Button { connection.stepScale(-1, options: options) } label: {
                    Image(systemName: "minus").frame(minWidth: 38, minHeight: 36)
                }.disabled(scale.adjacent(-1) == scale.current).accessibilityLabel("scale.smaller")
                Menu {
                    ForEach(scale.availableOptions, id: \.self) { percent in
                        Button("\(percent)%") { connection.setScale(percent, options: options) }
                    }
                } label: {
                    Text(verbatim: "\(scale.current)%").monospacedDigit().frame(maxWidth: .infinity, minHeight: 36)
                }
                Button { connection.stepScale(1, options: options) } label: {
                    Image(systemName: "plus").frame(minWidth: 38, minHeight: 36)
                }.disabled(scale.adjacent(1) == scale.current).accessibilityLabel("scale.larger")
            }.buttonStyle(.bordered)
            Button("settings.followHost") { connection.setScale(nil, options: options) }.frame(minHeight: 44)
            Text("scale.help").foregroundStyle(.secondary).font(.footnote)
        }
        Divider()
        Button("exp.title", systemImage: "slider.horizontal.3") {
            controls = false
            showExperiments = true
        }.frame(minHeight: 44)
    }

    @ViewBuilder private var inputControls: some View {
        Toggle("stream.trackpad", isOn: options.binding(.trackpad, false))
        Toggle("mouse.virtual", isOn: options.binding(.virtualMouse, false))
            .disabled(hardwareMouse && relativeMouse)
        if trackpad { Text("stream.trackpadHelp").font(.footnote).foregroundStyle(.secondary) }
        if hardwareMouse { Toggle("stream.relativeMouse", isOn: options.binding(.relative, false)) }
        Toggle("settings.localCursor", isOn: Binding(get: { options.value(.cursor, true) }, set: { enabled in
            connection.apply {
                guard await connection.session.setCursorEnabled(enabled) else { return false }
                options.set(.cursor, enabled)
                return true
            }
        }))
        Toggle("settings.trackpadAccel", isOn: options.binding(.accelerate, true))
        Toggle("settings.capsEsc", isOn: options.binding(.caps, false))
        Button("stream.keyboard", systemImage: "keyboard") { controls = false; keyboard = true }
            .frame(minHeight: 44)
        Button("stream.panZoom", systemImage: "plus.magnifyingglass") { controls = false; editingViewport = true }
            .frame(minHeight: 44)
        Text("stream.zoomHelp").font(.footnote).foregroundStyle(.secondary)
    }

    @ViewBuilder private var liveControls: some View {
        let locked = connection.metrics.privacyScreenActive
        Group {
            if connection.metrics.virtualDisplayCapable || locked {
                Toggle("stream.privacyScreen", isOn: Binding(get: { locked }, set: { enabled in
                    connection.apply {
                        guard await connection.session.setPrivacyScreen(enabled, restoreCurtain: privacyCurtain) else {
                            return false
                        }
                        options.set(.privacyScreen, enabled)
                        return true
                    }
                }))
            }
            Toggle("stream.privacyCurtain", isOn: Binding(get: { locked || privacyCurtain }, set: { enabled in
                connection.apply {
                    guard await connection.session.setPrivacyCurtain(enabled) else { return false }
                    options.set(.privacyCurtain, enabled)
                    return true
                }
            })).disabled(locked)
            Toggle("settings.micUplink", isOn: Binding(get: { connection.micActive }, set: { enabled in
                connection.toggleMic(enabled: enabled)
            }))
            if VVMeshService.shared.config.relayAllowed && !connection.relayConsentPrompt {
                let relayCap = UInt32(min(12, max(2, options.value(.relayMbps, 12))) * 1_000)
                Toggle("stream.allowRelaySession", isOn: Binding(get: { connection.relaySessionAllowed }, set: { allow in
                    connection.toggleRelaySession(allowed: allow, maxKbps: relayCap)
                }))
            }
            Picker("settings.audioRoute", selection: Binding(get: { locked ? 0 : audioMode }, set: { value in
                connection.apply {
                    guard let mode = VVAudioOutputMode(rawValue: value),
                          await connection.session.setAudioOutputMode(mode) else { return false }
                    options.set(.audio, value)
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
