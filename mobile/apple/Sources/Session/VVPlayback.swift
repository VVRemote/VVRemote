import CoreGraphics
import Foundation

/// No Swift frame queue. The VSP receive gate and decoder retain ownership
/// of dependency ordering and backpressure.
final class VVPlayback {
    let input: VVInput
    let client: UInt64
    private let codec: VVCodec
    private let video: VVVideoReader
    private var targetFPS: Int
    private var audio: Bool
    private var presentationPaused = false
    private var observing = false
    private var settings: VVStreamSettings
    private let address: String
    private var lastTier: VVRouteTier?
    private var routing = false
    private let profile = DispatchQueue(label: "vv.ipad.profile", qos: .userInitiated)
    let microphone: VVLiveMicrophone
    let privacyRecovery = VVPrivacyRecovery()
    private let sink: VVMediaSink
    private let feedback = DispatchQueue(label: "vv.ipad.feedback", qos: .userInitiated)
    private let sideband = DispatchQueue(label: "vv.ipad.sideband", qos: .utility)
    private let sidebandWake = DispatchSemaphore(value: 0)
    private let cursor: VVCursorReader
    private let readers = DispatchGroup()
    private let state = NSLock()
    private var running = true
    private var link = VVPlaybackLink()
    private var lastRepair: UInt64?
    private var repairScheduled = false

    var onHealth: ((VVLinkHealth) -> Void)?
    var onRouteTier: ((Bool, Int) -> Void)?
    var onMetrics: ((VVStreamMetrics) -> Void)?
    var onCursor: ((VVCursorUpdate) -> Void)?
    var onFileNotice: ((String) -> Void)?

    init(client: UInt64, codec: VVCodec, settings: VVStreamSettings, address: String, sink: VVMediaSink) {
        self.client = client
        self.input = VVInput(client: client)
        self.cursor = VVCursorReader(client: client, enabled: settings.localCursor)
        self.codec = codec
        self.settings = settings
        self.address = address
        let host = vv_host_display_mode(client)
        let initialTier = VVRouteTier(rawValue: vv_route_cost(client)) ?? .unknown
        let dimensions = settings.dimensions(host: host, tier: initialTier)
        self.targetFPS = dimensions.fps
        self.lastTier = initialTier == .unknown || initialTier == .relayBlocked ? nil : initialTier
        self.audio = VVHostPrivacy(host).locked || (settings.audioMode != .host && settings.audio)
        self.microphone = VVLiveMicrophone(player: sink as? VVMediaPlayer, input: input,
                                           requested: settings.micUplink, negotiated: vv_mic_active(client) == 1)
        self.sink = sink
        video = VVVideoReader(client: client, sink: sink, codec: codec, hdr: settings.hdr10,
                              fpsX100: dimensions.fpsX100)
        video.repair = { [weak self] in self?.requestRepair() }
        video.onReceipt = { [weak self] receipt in
            self?.feedback.async { [weak self] in
                guard let self, self.active else { return }
                self.video.confirm(receipt)
            }
        }
        (sink as? VVMediaPlayer)?.setCenterFailure { [weak self] in
            self?.profile.async { [weak self] in
                guard let self, self.active else { return }
                let mask = UInt32(truncatingIfNeeded: self.currentSettings.experimentsMask) & 0x6F
                _ = self.video.apply(mask | 0x100, onlyIfCentered: true)
                self.requestRepair()
            }
        }
        sink.onStage = { [weak self] id, phase in self?.report(frame: id, phase: phase) }
    }

    func start(onDisconnect: @escaping (VVSessionError) -> Void) {
        let started = state.withLock { () -> Bool in
            guard running else { return false }
            readers.enter()
            return true
        }
        guard started else { return }
        defer { readers.leave() }
        // The authenticated connection already knows its route. Publish it before
        // starting blocking readers rather than waiting for the first stats poll.
        if let tier = state.withLock({ lastTier }) {
            let cap = currentSettings.effectiveBitrateKbps(forAddress: address, routeCost: tier.rawValue)
            onRouteTier?(tier == .lan, cap)
        }
        DispatchQueue(label: "vv.ipad.video", qos: .userInteractive).async(group: readers) { [self] in
            if let reason = readVideo(), active { onDisconnect(reason) }
        }
        DispatchQueue(label: "vv.ipad.audio", qos: .userInitiated).async(group: readers) { [self] in
            readAudio()
        }
        DispatchQueue(label: "vv.ipad.cursor", qos: .userInteractive).async(group: readers) { [self] in
            cursor.run(isActive: { self.active }, onCursor: { self.onCursor?($0) })
        }
        sideband.async(group: readers) { [self] in pollSideband() }
        microphone.start()
    }

    func stop(abrupt: Bool = false, completion: (() -> Void)? = nil) {
        let close = state.withLock {
            let wasRunning = running
            running = false
            return wasRunning
        }
        guard close else { completion?(); return }
        microphone.stop()
        sidebandWake.signal()
        cursor.stop()
        readers.notify(queue: feedback) { [self] in
            input.finish(abrupt: abrupt, completion: completion)
        }
    }

    private var active: Bool { state.withLock { running } }

    func setObservation(_ value: Bool) {
        state.withLock { observing = value }
        if !value { checkMicrophoneGrant() }
        microphone.setObservation(value)
        if value { input.reset() }
    }

    var allowsLiveChange: Bool { state.withLock { running && !observing } }
    var awaitingFirstFrame: Bool { state.withLock { running && !observing && !link.submitted } }

    private func checkMicrophoneGrant() {
        if microphone.negotiated && vv_mic_active(client) != 1 { microphone.revoke() }
    }

    func setMicrophone(_ enabled: Bool) -> Bool {
        checkMicrophoneGrant()
        guard microphone.setRequested(enabled) else { return false }
        state.withLock { settings.micUplink = enabled }
        return true
    }

    func rememberPrivacy(screen: Bool? = nil, curtain: Bool? = nil) {
        state.withLock {
            if let screen {
                settings.privacyScreen = screen
                audio = screen || (settings.audioMode != .host && settings.audio)
            }
            if let curtain { settings.privacyCurtain = curtain }
        }
    }

    func setPresentationPaused(_ value: Bool) {
        state.withLock { presentationPaused = value }
    }

    func setAudioMode(_ mode: VVAudioOutputMode) {
        state.withLock {
            audio = mode != .host
            settings.audio = audio
            settings.audioMode = mode
        }
    }

    @discardableResult
    private func observeLink(_ event: VVPlaybackLink.Event) -> Bool {
        let result = state.withLock { () -> (submitted: Bool, repair: Bool) in
            guard running else { return (link.submitted, false) }
            let previous = link.health
            let repair = link.observe(event)
            if let next = link.health, next != previous {
                // Enqueue under the lock so the reader and decoder publish transitions in order.
                feedback.async { [self] in
                    if active { onHealth?(next) }
                }
            }
            return (link.submitted, repair)
        }
        if result.repair { requestRepair() }
        return result.submitted
    }

    func requestRepair() {
        let now = DispatchTime.now().uptimeNanoseconds
        let delay: UInt64? = state.withLock {
            guard running, !repairScheduled else { return nil }
            repairScheduled = true
            let next = (lastRepair ?? 0) + 200_000_000
            return next > now ? next - now : 0
        }
        guard let delay else { return }
        feedback.asyncAfter(deadline: .now() + .nanoseconds(Int(delay))) { [self] in
            let send = state.withLock { () -> Bool in
                repairScheduled = false
                lastRepair = DispatchTime.now().uptimeNanoseconds
                return running
            }
            if send { vv_repair(client) }
        }
    }

    private func report(frame: UInt32, phase: VVVideoStage) {
        // Decoder and display callbacks are allowed on different queues.
        // The core matches the decoded ID against its own epoch and pending LTR slots.
        feedback.async { [self] in
            guard active else { return }
            switch phase {
            case .decoded(let microseconds):
                vv_video_stage(client, frame, 1, microseconds)
            case .submitted:
                observeLink(.submitted)
                vv_video_stage(client, frame, 2, 0)
            case .discarded:
                vv_video_stage(client, frame, 3, 0)
            }
        }
    }

    private func readVideo() -> VVSessionError? {
        // MAX_STREAM_VIDEO_FRAME_BYTES in dgram_video.rs.
        let capacity = 4 * 1024 * 1024
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: capacity)
        defer { buffer.deallocate() }
        var started = DispatchTime.now().uptimeNanoseconds
        let displayLimit = started + 120_000_000_000
        var nextRepair = started + 1_500_000_000
        while active {
            // Drain after every wake, including a feedback-only wake with no video.
            input.serviceGamepads()
            let count = autoreleasepool {
                video.read(buffer, capacity: capacity)
            }
            if count < 0 { return .connection(Int64(count)) }
            let submitted = count > 0 ? observeLink(.receivedMedia) : state.withLock { link.submitted }
            if !submitted {
                let now = DispatchTime.now().uptimeNanoseconds
                if count == 0 && vv_route_cost(client) == VVRouteTier.relayBlocked.rawValue {
                    // Consent is a user decision, not a missing video frame.
                    started = now
                    nextRepair = now + 1_500_000_000
                } else if privacyRecovery.holdDeadline() {
                    // Keep requesting repair while the user decides whether to unlock the host.
                    started = now
                } else if (vv_host_display_mode(client) & (1 << 53)) != 0 {
                    if now >= displayLimit { return .firstFrame }
                    started = now
                    nextRepair = now + 1_500_000_000
                } else if now >= started + 10_000_000_000 { return .firstFrame }
                if now >= nextRepair {
                    requestRepair()
                    nextRepair = now + 1_500_000_000
                }
            }
            if count == 0 {
                let status = vv_wait_video(client)
                if status < 0 { return .connection(Int64(status)) }
                if status != 1 {
                    observeLink(.wait(status, now: DispatchTime.now().uptimeNanoseconds))
                }
            }
        }
        return nil
    }

    private func readAudio() {
        let size = 4096
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: size)
        defer { buffer.deallocate() }
        var channels: UInt16 = 0
        while active {
            let count = vv_pop_audio(client, buffer, size, &channels)
            if count < 0 { return }
            if count == 0 {
                if vv_wait_audio(client) < 0 { return }
            } else if channels == 2, state.withLock({ running && audio && !presentationPaused }) {
                autoreleasepool {
                    sink.audio(UnsafeRawBufferPointer(start: buffer, count: count), channels: channels)
                }
            }
        }
    }

    private func pollSideband() {
        let downloadsDir = Self.downloadsDirectoryPath()
        var nextMetrics: UInt64 = 0

        while active {
            let now = DispatchTime.now().uptimeNanoseconds
            if now >= nextMetrics {
                publishLiveMetrics()
                nextMetrics = now + 1_000_000_000
            }
            while active, let ptr = vv_client_pop_file_notice_json(client) {
                let notice = String(cString: ptr)
                vv_free_string(ptr)
                if active { onFileNotice?(notice) }
            }
            if active, !downloadsDir.isEmpty {
                _ = vv_client_poll_host_offers(client, downloadsDir)
            }
            if sidebandWake.wait(timeout: .now() + .milliseconds(250)) == .success && !active {
                break
            }
        }
    }

    var currentSettings: VVStreamSettings {
        var snapshot = state.withLock { settings }
        if !microphone.negotiated { snapshot.micUplink = false }
        return snapshot
    }
    var currentTargetFPS: Int { state.withLock { targetFPS } }

    func setCursorEnabled(_ enabled: Bool) {
        state.withLock { settings.localCursor = enabled }
        cursor.setEnabled(enabled)
    }

    func applyExperiments(_ request: UInt32) -> Int64 {
        let result = video.apply(request)
        if result >= 0 { state.withLock { settings.experimentsMask = Int(request & video.options) } }
        return result
    }

    /// Serialize manual edits with path changes, keeping the same authenticated client.
    func applyVideo(_ edit: VVLiveVideo) async -> Bool {
        await withCheckedContinuation { continuation in
            // Own the request on the serial profile queue, like a path change.
            let request = DispatchWorkItem { [self] in
                let tier = edit.tier
                guard allowsLiveChange, tier != .relayBlocked, tier != .unknown else {
                    continuation.resume(returning: false)
                    return
                }
                var next = currentSettings
                let dim = edit.apply(to: &next, host: vv_host_display_mode(client))
                let cap = next.effectiveBitrateKbps(forAddress: address, routeCost: tier.rawValue)
                guard reconfigure(tier: tier, dim: dim, cap: cap) else {
                    continuation.resume(returning: false)
                    return
                }
                let updated = state.withLock {
                    guard running else { return false }
                    settings.width = next.width
                    settings.height = next.height
                    settings.fps = next.fps
                    settings.followHostResolution = next.followHostResolution
                    settings.followHostFrameRate = next.followHostFrameRate
                    settings.routeVideo = next.routeVideo
                    settings.bitrateKbps = next.bitrateKbps
                    settings.remoteBitrateKbps = next.remoteBitrateKbps
                    settings.relayLimitKbps = next.relayLimitKbps
                    lastTier = tier
                    targetFPS = dim.fps
                    return true
                }
                if updated {
                    onRouteTier?(tier == .lan, cap)
                    requestRepair()
                }
                continuation.resume(returning: updated)
            }
            profile.async(execute: request)
        }
    }

    private func reconfigure(tier: VVRouteTier, dim: VVVideoDimensions, cap: Int) -> Bool {
        guard active, vv_route_cost(client) == tier.rawValue else { return false }
        let result = video.change(fpsX100: dim.fpsX100) {
            guard active, vv_route_cost(client) == tier.rawValue else { return -1 }
            let liveCodec = (try? VVCodec(negotiated: vv_codec(client))) ?? codec
            let hdr = (sink as? VVMediaPlayer)?.renderMetrics().hdrActive ?? false
            return vv_reconfigure_x100(client, UInt32(dim.width), UInt32(dim.height), UInt32(dim.fpsX100),
                                       UInt32(liveCodec.wireCode), hdr ? 1 : 0, 0, UInt32(cap))
        }
        guard result >= 0 else { return false }
        guard active, vv_route_cost(client) == tier.rawValue else {
            // The host changed its format while we changed paths. Reconcile
            // the new path even if it returns to the previously applied tier.
            state.withLock { lastTier = nil }
            return false
        }
        return true
    }

    private func updateRoute(_ tier: VVRouteTier, host: UInt64) {
        guard tier != .unknown, tier != .relayBlocked, state.withLock({
            guard !routing, tier != lastTier else { return false }
            routing = true
            return true
        }) else { return }
        profile.async { [self] in
            defer { state.withLock { routing = false } }
            guard state.withLock({ running && lastTier != tier }) else { return }
            let current = currentSettings
            let cap = current.effectiveBitrateKbps(forAddress: address, routeCost: tier.rawValue)
            let dim = current.dimensions(host: host, tier: tier)
            guard reconfigure(tier: tier, dim: dim, cap: cap) else { return }
            state.withLock { lastTier = tier; targetFPS = dim.fps }
            if active { onRouteTier?(tier == .lan, cap); requestRepair() }
        }
    }

    private func publishLiveMetrics() {
        guard active else { return }
        checkMicrophoneGrant()
        var raw = VVLiveStats()
        guard vv_live_stats(client, &raw) == 0, active else { return }
        let render = (sink as? VVMediaPlayer)?.renderMetrics() ?? (fps: 0.0, decodeUs: UInt32(0), hdrActive: false)
        let host = vv_host_display_mode(client)
        let privacy = VVHostPrivacy(host)
        state.withLock { audio = privacy.locked || (settings.audioMode != .host && settings.audio) }
        let activeCodec = (try? VVCodec(negotiated: UInt8((raw.performance_plan >> 8) & 0xFF))) ?? codec
        let decodeUs = raw.client_decode_us > 0 ? raw.client_decode_us : render.decodeUs
        let stageWorkUs = max(raw.host_encode_us, decodeUs, (sink as? VVMediaPlayer)?.compositionUs ?? 0)

        let metrics = VVStreamMetrics(
            codec: activeCodec,
            routeTier: VVRouteTier(rawValue: raw.route_cost) ?? .unknown,
            targetFPS: state.withLock { targetFPS },
            presentedFPS: render.fps,
            hdrActive: render.hdrActive,
            hasDelivery: raw.has_delivery != 0,
            privacyScreenActive: privacy.locked,
            virtualDisplayCapable: privacy.supported,
            rttMs: raw.rtt_us >= 0 ? Double(raw.rtt_us) / 1000.0 : nil,
            jitterMs: raw.jitter_us >= 0 ? Double(raw.jitter_us) / 1000.0 : nil,
            hostEncodeMs: Double(raw.host_encode_us) / 1000.0,
            netFlightMs: Double(raw.net_flight_us) / 1000.0,
            clientDecodeMs: Double(decodeUs) / 1000.0,
            totalG2GMs: Double(raw.total_g2g_us) / 1000.0,
            frameWorkUs: stageWorkUs,
            receiveDrops: raw.receive_drops,
            presentationDrops: raw.presentation_drops,
            qualityWarning: raw.quality,
            performancePlan: raw.performance_plan,
            clientOptions: video.options,
            networkSample: VVNetworkSample.read(client, full: false).flatMap(VVNetworkSample.decode)
        )
        updateRoute(metrics.routeTier, host: host)
        if active { onMetrics?(metrics) }
    }

    static func downloadsDirectoryPath() -> String {
        guard let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else {
            return ""
        }
        let dir = docs.appendingPathComponent("Downloads", isDirectory: true)
        do { try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true) }
        catch { return "" }
        return dir.path
    }
}
