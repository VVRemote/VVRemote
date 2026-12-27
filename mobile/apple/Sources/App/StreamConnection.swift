import SwiftUI
import UIKit

@MainActor final class StreamConnection: ObservableObject {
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
    @Published private(set) var stunProbe: VVStunProbeResult?
    @Published private(set) var micActive = false
    @Published private(set) var relaySessionAllowed = false
    @Published private(set) var privacyRecoveryBusy = false
    @Published private(set) var privacyRecoveryFailed = false
    private var requestedPrivacyScreen = false
    var relayConsentPrompt: Bool {
        metrics.routeTier == .relayBlocked && VVMeshService.shared.config.relayAllowed
    }
    var canOfferStartupPrivacyRecovery: Bool {
        !ready && activeStream && !relayConsentPrompt && !observing && !ended &&
            (metrics.privacyScreenActive || requestedPrivacyScreen)
    }

    let session = VVSession()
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

    func open(_ device: VVDevice, options: VVDeviceOptions, clipboardSync: Bool, denied: @escaping () -> Void) async {
        guard !ended, idleDisabled == nil else { return }
        idleDisabled = UIApplication.shared.isIdleTimerDisabled
        UIApplication.shared.isIdleTimerDisabled = true
        let settings = StreamProfile.read(
            maxFPS: UIScreen.main.maximumFramesPerSecond,
            hevc: VVMediaPlayer.supportsHEVC,
            av1: VVMediaPlayer.supportsAV1,
            edr: VVMediaPlayer.displaySupportsEDR,
            nativePixels: UIScreen.main.nativeBounds.size, deviceID: device.id
        )
        stretch = settings.stretchToFit
        requestedPrivacyScreen = settings.privacyScreen
        micActive = settings.micUplink
        routeIsLan = VVStreamSettings.isLikelyLocalAddress(device.address)
        routeBitrateKbps = settings.effectiveBitrateKbps(forAddress: device.address)
        player.configureDisplay(targetFPS: settings.fps, preferEDR: settings.hdr10, stretch: settings.stretchToFit)
        controllers.bind(session: session)

        player.onRepair = { [weak session] in session?.requestRepair() }
        player.onFirstFrame = { [weak self] size in
            guard let self, !self.ended else { return }
            self.size = size
            self.status = .displaying
            if options.value(.pip, false) { self.picture.install(self.player.displayLayer) }
            Task { await self.restoreScale(options: options) }
        }
        picture.onVisible = { [weak self] visible in
            guard let self, !ended else { return }
            observing = visible
            player.setPictureInPictureActive(visible)
            session.setObservation(visible || UIApplication.shared.applicationState != .active)
            if !visible { session.requestRepair() }
        }
        picture.onPause = { [weak self] paused in
            self?.player.pausePresentation(paused)
            self?.session.setPresentationPaused(paused)
        }
        session.onMetrics = { [weak self] m in
            guard let self, !self.ended else { return }
            self.metrics = m
            self.micActive = m.micActive
        }
        session.onStunProbe = { [weak self] probe in
            guard let self, !self.ended else { return }
            self.stunProbe = probe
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

    func changeVideo(_ edit: VVLiveVideo, options: VVDeviceOptions) async -> Bool {
        guard ready, !applying, !ended else { return false }
        applying = true
        defer { applying = false }
        guard await session.applyVideo(edit), !ended else { return false }
        edit.saveChanges(to: options)
        player.configureDisplay(targetFPS: edit.rate > 0 ? edit.rate : edit.maximumFPS,
                                preferEDR: options.value(.hdr, false), stretch: stretch)
        return true
    }

    func toggleMic(enabled: Bool) {
        apply { [self] in
            guard await session.setMicMuted(!enabled), !ended else { return false }
            micActive = enabled
            return true
        }
    }

    func toggleRelaySession(allowed: Bool, maxKbps: UInt32) {
        apply { [self] in
            guard await session.setRelayConsent(allowed: allowed, maxKbps: maxKbps) != nil,
                  !ended else { return false }
            relaySessionAllowed = allowed
            return true
        }
    }

    func setPrivacyRecoveryHolding(_ hold: Bool) {
        session.holdFirstFrameTimeout(hold)
    }

    func confirmStartupPrivacyRecovery(options: VVDeviceOptions) {
        guard !privacyRecoveryBusy, canOfferStartupPrivacyRecovery else { return }
        privacyRecoveryBusy = true
        privacyRecoveryFailed = false
        session.holdFirstFrameTimeout(false)
        session.renewFirstFrameTimeout()
        Task { [self] in
            let ok = await session.releaseStartupPrivacy()
            guard !ended else { return }
            privacyRecoveryBusy = false
            session.renewFirstFrameTimeout()
            if ok {
                requestedPrivacyScreen = false
                options.set(.privacyScreen, false)
                options.set(.privacyCurtain, false)
            } else {
                privacyRecoveryFailed = true
            }
        }
    }

    func end(_ next: Status = .closed) {
        guard !ended else { return }
        ended = true
        status = next
        fileBanner = nil
        if let handoverToken { VVNetworkLifecycle.shared.removeObserver(handoverToken) }
        handoverToken = nil
        picture.stop()
        controllers.unbind()
        player.onRepair = nil
        player.onFirstFrame = nil
        session.onMetrics = nil
        session.onCursor = nil
        session.onClipboard = nil
        session.onFileNotice = nil
        session.onStunProbe = nil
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
