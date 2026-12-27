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
    var relayConsentPrompt: Bool {
        metrics.routeTier == .relayBlocked && VVMeshService.shared.config.relayAllowed
    }

    let session = VVSession()
    let player = VVMediaPlayer()
    let controllers = VVGameControllerManager()
    private var ended = false
    private var idleDisabled: Bool?
    private var handoverToken: UUID?
    private var clipboardObservers: [NSObjectProtocol] = []
    private var clipboardGuard = VVClipboardSyncGuard()
    @Published private(set) var liveClipboardSync = true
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
        }
        session.onClipboard = { [weak self] text in
            guard let self, !self.ended, self.liveClipboardSync,
                  UIApplication.shared.applicationState == .active else { return }
            UIPasteboard.general.string = text
            self.clipboardGuard.recordHostWrite(text, changeCountAfterWrite: UIPasteboard.general.changeCount)
        }
        liveClipboardSync = clipboardSync
        if UIApplication.shared.applicationState == .active {
            clipboardGuard.syncObservedChangeCount(UIPasteboard.general.changeCount)
        }
        installClipboardObservers()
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
        guard ready, UIApplication.shared.applicationState == .active,
              let text = UIPasteboard.general.string, !text.isEmpty else { return }
        clipboardGuard.syncObservedChangeCount(UIPasteboard.general.changeCount)
        session.sendClipboard(text)
    }

    func pullRemoteClipboard() async -> Bool {
        guard ready, !ended, let text = await session.pullClipboard(), !ended else { return false }
        guard UIApplication.shared.applicationState == .active else { return false }
        UIPasteboard.general.string = text
        clipboardGuard.recordHostWrite(text, changeCountAfterWrite: UIPasteboard.general.changeCount)
        return true
    }

    func setLiveClipboardSync(_ enabled: Bool, options: VVDeviceOptions) {
        guard !ended else { return }
        liveClipboardSync = enabled
        options.set(.clipboard, enabled)
        if UIApplication.shared.applicationState == .active {
            clipboardGuard.syncObservedChangeCount(UIPasteboard.general.changeCount)
        }
        session.setClipboardSync(enabled)
    }

    private func installClipboardObservers() {
        removeClipboardObservers()
        let center = NotificationCenter.default
        let names: [Notification.Name] = [
            UIPasteboard.changedNotification,
            UIApplication.didBecomeActiveNotification,
        ]
        clipboardObservers = names.map { name in
            center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor [weak self] in
                    self?.syncLocalClipboardIfChanged()
                }
            }
        }
    }

    private func removeClipboardObservers() {
        let center = NotificationCenter.default
        for token in clipboardObservers { center.removeObserver(token) }
        clipboardObservers.removeAll()
    }

    private func syncLocalClipboardIfChanged() {
        guard ready, !ended, liveClipboardSync,
              UIApplication.shared.applicationState == .active else { return }
        let changeCount = UIPasteboard.general.changeCount
        guard changeCount != clipboardGuard.lastChangeCount else { return }
        let text = UIPasteboard.general.string
        if let payload = clipboardGuard.shouldPushLocalChange(
            text: text,
            changeCount: changeCount,
            isActive: true,
            liveSyncEnabled: liveClipboardSync
        ) {
            session.sendClipboard(payload)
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

    func end(_ next: Status = .closed) {
        guard !ended else { return }
        ended = true
        status = next
        fileBanner = nil
        if let handoverToken { VVNetworkLifecycle.shared.removeObserver(handoverToken) }
        handoverToken = nil
        removeClipboardObservers()
        picture.stop()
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
