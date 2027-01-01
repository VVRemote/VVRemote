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
    @State private var adjust: VVVideoEditTarget?
    private var editTarget: VVVideoEditTarget? {
        VVVideoEditTarget(client: connection.session.activeClient(for: device.id), tier: connection.capabilities.routeTier)
    }
    private var trackpad: Bool { options.value(.trackpad, false) }
    private var sensitivity: Double { options.value(.gain, 1.35) }
    private var accelerate: Bool { options.value(.accelerate, true) }
    private var capsEsc: Bool { options.value(.caps, false) }
    private var relativeMouse: Bool { options.value(.relative, false) }
    private var showHUD: Bool { options.value(.hud, false) }

    init(device: VVDevice, denied: @escaping () -> Void, retry: @escaping () -> Void) {
        self.device = device
        self.denied = denied
        self.retry = retry
        _options = StateObject(wrappedValue: VVDeviceOptions(device.id))
    }
    @State private var hardwareMouse = false
    @State private var gamepadMotion = false

    private var controllerState: VVControllerState {
        VVControllerState(active: surfaceActive, client: connection.live?.client, relativeMouse: relativeMouse,
                          preferences: VVGamepadPreferences(enabled: options.value(.gamepad, true),
                                                            vibration: options.value(.gamepadVibration, true),
                                                            motion: gamepadMotion))
    }

    @State private var controls = false
    @State private var keyboard = false
    @State private var keyDeck = false
    @State private var showFiles = false
    @State private var showExperiments = false
    private var busy: Bool { connection.applying || connection.linkHealth != .healthy }

    private var surfaceActive: Bool {
        connection.ready && connection.linkHealth == .healthy && scenePhase == .active &&
        !controls && !showFiles && !showExperiments && !editingViewport && adjust == nil && !confirmDisconnect &&
        !connection.observing && connection.capabilities.routeTier != .relayBlocked && !connection.changeFailed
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
                virtualMouse: options.value(.virtualMouse, false) && !keyDeck && !keyboard && !(hardwareMouse && relativeMouse),
                onControllerFocus: { [weak manager = connection.controllers] in manager?.setWindowFocus($0) }
            )
            .ignoresSafeArea()

            if showHUD && connection.ready && !connection.observing {
                StreamStatsHUD(metricsStore: connection.metricsStore, size: connection.size,
                               capturingMic: connection.live?.microphone == .capturing)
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
                    if let help = connection.failureHelp {
                        Text(help).font(.footnote).multilineTextAlignment(.center)
                    }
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
                if connection.relayConsentPrompt, let client = connection.live?.client, scenePhase == .active {
                    relayBanner(client: client).frame(maxHeight: .infinity, alignment: .top).padding(.top, 16)
                } else {
                    VVRecoveryOverlay(health: connection.linkHealth,
                                      waitingForP2P: connection.capabilities.routeTier == .relayBlocked)
                }
            }
            if connection.ready, scenePhase == .active, !controls, !connection.observing,
               let live = connection.live,
               (live.wantsCurtain && live.privacy.curtainVisible != true) || live.privacy.displayMismatch,
               connection.linkHealth == .healthy,
               connection.capabilities.routeTier != .relayBlocked {
                let warning: LocalizedStringKey = live.wantsCurtain && live.privacy.curtainVisible != true
                    ? (live.curtainMissing ? "live.curtainMissing" : "live.curtainUnknown") : "live.displayMismatch"
                Label(warning, systemImage: "exclamationmark.triangle.fill")
                    .font(.callout).foregroundStyle(.white)
                    .padding(12).background(.black.opacity(0.84), in: RoundedRectangle(cornerRadius: 12))
                    .frame(maxWidth: 420, maxHeight: .infinity, alignment: .top)
                    .padding(.top, showHUD ? 88 : 12).allowsHitTesting(false)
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
        .modifier(VVClipboardLifecycle(connection: connection, options: options, peer: device.id))
        .persistentSystemOverlays(.hidden)
        .interactiveDismissDisabled()
        .task {
            connection.session.setObservation(scenePhase != .active || connection.observing)
            let exit = dismiss
            connection.picture.onClose = { [weak connection] in
                guard let connection else { return }
                connection.end()
                exit()
            }
            let onLAN = store.discovered.contains { $0.id == device.id.lowercased() }
            await connection.open(device, options: options, lanConfirmed: onLAN) {
                denied()
                dismiss()
            }
        }
        .onDisappear { if !showFiles && !showExperiments && adjust == nil && !connection.observing { connection.end() } }
        .onReceive(connection.controllers.$hasHardwareMouse) { hardwareMouse = $0 }
        .onChange(of: controllerState) { previous, next in
            var current = next
            if !next.preferences.enabled || previous.client != next.client {
                gamepadMotion = false
                current.preferences.motion = false
            }
            connection.controllers.updateState(current)
            if !next.active { keyboard = false; keyDeck = false }
        }
        .onChange(of: showHUD) { if !showHUD { connection.setNetworkDebug(false) } }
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
            RemoteFilesSheet(session: connection.session, device: device, inStream: true)
                .vvAppEnvironment(store)
        }
        .sheet(item: $adjust) { target in
            VVLiveVideoEditor(options: options, tier: target.tier, stale: target != editTarget) { edit in
                await connection.changeVideo(edit, target: target, options: options)
            }.vvAppEnvironment(store)
        }
        .sheet(isPresented: $showExperiments) {
            ExperimentsSheet(session: connection.session, metricsStore: connection.metricsStore, options: options)
                .vvAppEnvironment(store)
        }
    }

    private func relayBanner(client: UInt64) -> some View {
        HStack(spacing: 14) {
            Image(systemName: "network.badge.shield.half.filled").foregroundStyle(.orange)
            Text("stream.relayPrompt").font(.footnote)
            Button("stream.allowRelay") {
                if connection.relayConsentPrompt { connection.changeRelay(true, client: client) }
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
            if let client = connection.recoveryClient, scenePhase == .active {
                VVStartupPrivacyRecovery(connection: connection, options: options, client: client)
                    .id(client)
            } else if connection.capabilities.routeTier == .relayBlocked && !connection.mayGrantRelay {
                Text("live.relayUnavailable").font(.footnote).multilineTextAlignment(.center)
                    .frame(maxWidth: 360)
            }
            Button("action.cancel") { close() }.buttonStyle(.bordered)
        }.foregroundStyle(.white).tint(.white)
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
                        Text(connection.capabilities.routeTier.label)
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
                .disabled(panel != 0 && busy)
            }
            .overlay {
                if connection.applying {
                    VStack(spacing: 10) {
                        ProgressView()
                        Text("stream.applying")
                            .font(.subheadline.weight(.medium))
                    }
                    .padding(.horizontal, 18)
                    .padding(.vertical, 14)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14))
                }
            }
        }
        .padding(16)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20))
        .confirmationDialog("stream.confirmDisconnect", isPresented: $confirmDisconnect, titleVisibility: .visible) {
            Button("stream.disconnect", role: .destructive) { close() }
            Button("action.cancel", role: .cancel) {}
        }
    }

    private func openVideoEditor() {
        guard let editTarget else { return }
        controls = false
        adjust = editTarget
    }

    @ViewBuilder private var primaryActions: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 112), spacing: 8)], spacing: 8) {
            tile("stream.keyboard", "keyboard") { controls = false; keyboard = true }
            tile("keyboard.full", "rectangle.split.3x3") { controls = false; keyDeck = true }
            tile("files.title", "folder") { controls = false; showFiles = true }
            tile("stream.adjust", "slider.horizontal.3", openVideoEditor).disabled(editTarget == nil)
            tile("stream.panZoom", "plus.magnifyingglass") { controls = false; editingViewport = true }
        }.disabled(busy)
        Divider()
        if let live = connection.live {
            VVLiveControls(connection: connection, options: options, live: live).id(live.client)
        }
        Group {
            Toggle("stream.hud", isOn: options.binding(.hud, false))
            if let client = connection.live?.client {
                VVNetworkControls(connection: connection, metricsStore: connection.metricsStore, showHUD: showHUD)
                    .id(client)
            }
            VVClipboardPanel(clipboard: connection.clipboard, options: options)
        }.disabled(busy)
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
            Text(verbatim: "\(connection.capabilities.targetFPS) FPS · \(connection.capabilities.codec.label)")
        }.font(.subheadline).monospacedDigit()
        Button("stream.adjust", systemImage: "slider.horizontal.3", action: openVideoEditor)
            .frame(minHeight: 44).disabled(editTarget == nil)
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
        VVLiveGamepadOptions(options: options, manager: connection.controllers, motion: $gamepadMotion)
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

    private func close() {
        connection.end()
        dismiss()
    }
}
