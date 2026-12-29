import SwiftUI
import UIKit

struct StreamCapabilities: Equatable {
    var routeTier: VVRouteTier = .unknown
    var codec: VVCodec = .h264
    var targetFPS: Int = 60
    var privacyScreenActive = false
    var virtualDisplayCapable = false
    var supportedExperimentsMask: UInt32?

    init() {}

    func needsRelayConsent(granted: Bool, permitted: @autoclosure () -> Bool) -> Bool {
        routeTier == .relayBlocked && !granted && permitted()
    }

    init(_ metrics: VVStreamMetrics) {
        routeTier = metrics.routeTier
        codec = metrics.codec
        targetFPS = metrics.targetFPS
        privacyScreenActive = metrics.privacyScreenActive
        virtualDisplayCapable = metrics.virtualDisplayCapable
        supportedExperimentsMask = metrics.supportedExperimentsMask
    }
}

@MainActor final class StreamMetricsStore: ObservableObject {
    @Published private(set) var metrics = VVStreamMetrics()
    @Published private(set) var diagnostics = VVNetworkDiagnostics()

    func observe(client: UInt64?, sample: VVNetworkSample?) {
        var next = diagnostics
        next.observe(client: client, sample: sample)
        if next != diagnostics { diagnostics = next }
    }

    func request(client: UInt64, enabled: Bool) -> UUID? {
        diagnostics.request(client: client, enabled: enabled)
    }

    func complete(_ ticket: UUID, accepted: Bool) {
        diagnostics.complete(ticket, accepted: accepted)
    }

    func resetDiagnostics() {
        diagnostics = VVNetworkDiagnostics()
    }

    func update(_ next: VVStreamMetrics) {
        if metrics != next { metrics = next }
    }
}

@MainActor final class StreamConnection: ObservableObject {
    enum Status {
        case connecting, waiting, displaying, failed(String), closed
    }
    @Published private(set) var status: Status = .connecting
    @Published private(set) var size = CGSize.zero
    @Published private(set) var capabilities = StreamCapabilities()
    @Published private(set) var linkHealth: VVLinkHealth = .healthy
    @Published private(set) var routeIsLan = true
    @Published private(set) var routeBitrateKbps = 30_000
    @Published var applying = false
    @Published var changeFailed = false
    private(set) var stretch = false
    @Published var scaleState: VVHostScaleState?
    @Published var fileBanner: TransferResult?
    let metricsStore = StreamMetricsStore()
    @Published private(set) var live: VVLiveState?
    @Published private(set) var failureHelp: LocalizedStringKey?
    @Published private var relayClient: UInt64?

    var relayGranted: Bool {
        relayClient != nil && relayClient == session.activeClient && relayClient == live?.client
    }

    var mayGrantRelay: Bool {
        let mesh = VVMeshService.shared
        return live != nil && live?.client == session.activeClient &&
            mesh.config.permitsSessionRelay(on: capabilities.routeTier, status: mesh.status, busy: mesh.busy)
    }

    var relayConsentPrompt: Bool {
        capabilities.needsRelayConsent(granted: relayGranted, permitted: mayGrantRelay)
    }

    var recoveryClient: UInt64? {
        guard case .waiting = status, !ended, !observing, let live,
              let stream = session.stream, stream.client == live.client,
              live.privacy.canRecover(awaiting: stream.awaitingFirstFrame, route: capabilities.routeTier)
        else { return nil }
        return live.client
    }

    let session = VVSession()
    let clipboard = VVClipboardController()
    let player = VVMediaPlayer()
    let controllers = VVGameControllerManager()
    private var ended = false
    private var idleDisabled: Bool?
    private var handoverToken: UUID?
    let picture = VVPictureInPicture()
    @Published private(set) var observing = false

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

    func open(_ device: VVDevice, options: VVDeviceOptions, lanConfirmed: Bool = false, denied: @escaping () -> Void) async {
        guard !ended, idleDisabled == nil else { return }
        idleDisabled = UIApplication.shared.isIdleTimerDisabled
        UIApplication.shared.isIdleTimerDisabled = true
        let screen = VVMediaPlayer.screen(for: player.view)
        let settings = StreamProfile.read(
            maxFPS: screen?.maximumFramesPerSecond ?? 60,
            hevc: VVMediaPlayer.supportsHEVC,
            av1: VVMediaPlayer.supportsAV1,
            edr: VVMediaPlayer.displaySupportsEDR(on: screen),
            nativePixels: screen?.nativeBounds.size ?? .zero, deviceID: device.id
        )
        stretch = settings.stretchToFit
        routeIsLan = VVStreamSettings.isLikelyLocalAddress(device.address)
        routeBitrateKbps = settings.effectiveBitrateKbps(forAddress: device.address)
        controllers.bind(session: session)

        player.onRepair = { [weak session] in session?.requestRepair() }
        player.onFirstFrame = { [weak self] size in
            guard let self, !self.ended, self.session.activeClient != nil else { return }
            self.size = size
            self.live = self.session.liveState
            self.status = .displaying
            if options.value(.pip, false) { self.picture.install(self.player.displayLayer) }
            Task { await self.restoreScale(options: options) }
        }
        picture.onVisible = { [weak self] visible in
            guard let self, !ended else { return }
            observing = visible
            session.setObservation(visible || UIApplication.shared.applicationState != .active)
            if !visible { session.requestRepair() }
        }
        picture.onPause = { [weak self] paused in
            self?.player.pausePresentation(paused)
            self?.session.setPresentationPaused(paused)
        }
        session.onMetrics = { [weak self] m in
            guard let self, !self.ended else { return }
            self.handleMetrics(m)
            let nextLive = self.session.liveState
            if self.live != nextLive {
                self.live = nextLive
            }
            self.metricsStore.observe(client: self.session.activeClient, sample: m.networkSample)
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
                reachableMeshIPs: VVMeshService.shared.status.reachableIPv4Set, lanConfirmed: lanConfirmed,
                sink: player,
                onHealth: { [weak self] next in
                    guard let self, !self.ended else { return }
                    self.linkHealth = next
                    if case .reconnecting = next {
                        self.controllers.suspend()
                        self.live = nil
                        self.relayClient = nil
                        self.status = .waiting
                        self.handleMetrics(VVStreamMetrics())
                        self.metricsStore.resetDiagnostics()
                    }
                },
                onRouteTier: { [weak self] lan, kbps in
                    guard let self, !self.ended, let fps = self.session.stream?.currentTargetFPS else { return }
                    self.routeIsLan = lan
                    self.routeBitrateKbps = kbps
                    self.player.configureDisplay(targetFPS: fps, preferEDR: settings.hdr10, stretch: self.stretch)
                }
            ) { [weak self] error in
                guard let self, !self.ended else { return }
                if (error as? VVSessionError) == .authorizationDenied {
                    self.end()
                    denied()
                } else { self.fail(error) }
            }
            guard !ended, !ready else { return }
            live = session.liveState
            status = .waiting
        } catch is CancellationError {
            end()
        } catch VVSessionError.authorizationDenied {
            guard !ended else { return }
            end()
            denied()
        } catch {
            fail(error)
        }
    }

    func handleMetrics(_ next: VVStreamMetrics) {
        guard !ended else { return }
        metricsStore.update(next)
        let nextCapabilities = StreamCapabilities(next)
        if capabilities != nextCapabilities {
            capabilities = nextCapabilities
        }
    }

    private func fail(_ error: Error) {
        if (error as? VVSessionError) == .unavailable {
            failureHelp = "live.privacyUnavailable"
        } else if (error as? VVSessionError) == .firstFrame && live?.privacy.locked == true {
            failureHelp = "live.lockedHelp"
        }
        end(.failed(error.localizedDescription))
    }

    func changePrivacy(_ change: VVPrivacyChange, client: UInt64, options: VVDeviceOptions) {
        guard let peer = options.deviceID, live?.client == client, session.activeClient(for: peer) == client,
              change == .startupRecovery ? recoveryClient == client : ready else { return }
        apply { [self] in
            guard !ended, UIApplication.shared.applicationState == .active,
                  session.activeClient(for: peer) == client else { return false }
            let ok: Bool
            switch change {
            case .startupRecovery:
                guard recoveryClient == client else { return false }
                ok = await session.setPrivacyScreen(false, client: client, startupRecovery: true)
            case .screen(let enable):
                ok = await session.setPrivacyScreen(enable, client: client, startupRecovery: false)
            case .curtain(let enable):
                ok = await session.setPrivacyCurtain(enable, client: client)
            }
            guard ok, !ended, session.activeClient(for: peer) == client else { return false }
            change.save(to: options)
            live = session.liveState
            return true
        }
    }

    func changeMicrophone(_ enabled: Bool, client: UInt64, options: VVDeviceOptions) {
        guard ready, !ended, !observing, !enabled || (!applying && linkHealth == .healthy),
              let live, live.client == client,
              let peer = options.deviceID, session.activeClient(for: peer) == client,
              let stream = session.stream, stream.client == client, stream.allowsLiveChange else { return }
        if live.microphoneNegotiated || !enabled {
            guard stream.setMicrophone(enabled) else { changeFailed = true; return }
        }
        // A session launched without a microphone cannot be upgraded in-place.
        options.set(.mic, enabled)
        self.live = session.liveState
    }

    func changeRelay(_ allowed: Bool, client: UInt64) {
        guard client == live?.client, session.activeClient == client, allowed != relayGranted,
              !allowed || mayGrantRelay else { return }
        let tier = capabilities.routeTier
        apply { [self] in
            guard !ended, await session.setRelayConsent(allowed, client: client, tier: tier),
                  !ended, client == session.activeClient else { return false }
            relayClient = allowed ? client : nil
            return true
        }
    }

    func setNetworkDebug(_ enabled: Bool) {
        guard !ended, let client = session.activeClient,
              let ticket = metricsStore.request(client: client, enabled: enabled) else { return }
        session.setObservability(enabled, client: client) { [weak self] accepted in
            self?.metricsStore.complete(ticket, accepted: accepted)
        }
    }

    func copyNetworkHistory() async -> String? {
        guard metricsStore.diagnostics.hasHistory, let client = session.activeClient, live?.client == client,
              let text = try? await session.perform({ VVNetworkSample.read(client, full: true) }),
              !ended, !Task.isCancelled, session.activeClient == client, live?.client == client,
              UIApplication.shared.applicationState == .active,
              UIApplication.shared.isProtectedDataAvailable else { return nil }
        // Keep the user's local copy out of the automatic clipboard channel.
        UIPasteboard.general.setItems([["public.utf8-plain-text": text,
                                        VVClipboardPolicy.localOnly: Data([1])]],
                                      options: [.localOnly: true])
        return text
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

    private func restoreScale(options: VVDeviceOptions) async {
        guard let latest = await session.queryDisplayScale(), !ended else { return }
        scaleState = latest
        guard let saved = options.scale(virtual: latest.isVirtual), saved != latest.current,
              latest.supports(saved), !applying else { return }
        setScale(saved, options: options)
    }

    func stepScale(_ delta: Int, options: VVDeviceOptions) {
        guard let current = scaleState else { return }
        setScale(current.adjacent(delta), options: options)
    }

    func setScale(_ percent: Int?, options: VVDeviceOptions) {
        guard let current = scaleState, percent.map(current.supports) ?? true else { return }
        apply { [self] in
            let request = percent.map { Int32($0) } ?? VVHostScaleState.follow
            guard let next = await session.setDisplayScale(percent: request, output: current.output),
                  !ended, current.output == next.output, current.isVirtual == next.isVirtual else { return false }
            scaleState = next
            guard next.current == (percent ?? next.original) else { return false }
            options.saveScale(percent, virtual: current.isVirtual)
            return true
        }
    }

    func changeVideo(_ edit: VVLiveVideo, target: VVVideoEditTarget, options: VVDeviceOptions) async -> Bool {
        guard ready, !applying, !ended, edit.tier == target.tier, let peer = options.deviceID,
              session.activeClient(for: peer) == target.id else { return false }
        applying = true
        defer { applying = false }
        guard await session.applyVideo(edit, client: target.id), !ended else { return false }
        edit.saveChanges(to: options)
        return true
    }

    func end(_ next: Status = .closed) {
        guard !ended else { return }
        ended = true
        metricsStore.resetDiagnostics()
        status = next
        live = nil
        relayClient = nil
        fileBanner = nil
        if let handoverToken { VVNetworkLifecycle.shared.removeObserver(handoverToken) }
        handoverToken = nil
        picture.stop()
        controllers.unbind()
        player.onRepair = nil
        player.onFirstFrame = nil
        session.onMetrics = nil
        session.onCursor = nil
        clipboard.suspend()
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
