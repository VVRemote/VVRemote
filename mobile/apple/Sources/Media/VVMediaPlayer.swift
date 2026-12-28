import AVFoundation
import QuartzCore
import UIKit
import VideoToolbox

private final class VVVideoSurface: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
}

private final class VVDisplayLinkProxy: NSObject {
    @objc func tick(_ link: CADisplayLink) {}
}

/// A player belongs to one authenticated VSP session. The session lends the access
/// unit to video()/audio() until they return and owns all transport operations.
final class VVMediaPlayer: VVMediaSink {
    let view: UIView
    var onFirstFrame: ((CGSize) -> Void)?
    var onRepair: (() -> Void)?
    private var generation: UInt64 = 0
    private var resetting = false
    private var stage: ((UInt32, VVVideoStage) -> Void)?
    var onStage: ((UInt32, VVVideoStage) -> Void)? {
        get { lifecycle.withLock { stage } }
        set { lifecycle.withLock { stage = newValue } }
    }

    static var supportsHEVC: Bool { VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC) }
    static var supportsAV1: Bool { VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1) }
    // Run the probe on the session worker before the launch offer is built.
    static func canComposite(_ sink: VVMediaSink) -> Bool {
        (sink as? VVMediaPlayer)?.desktopUploads != nil
    }

    @MainActor static var activeScreen: UIScreen? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let active = scenes.filter { $0.activationState == .foregroundActive }
        let scene = active.first(where: { $0.keyWindow != nil })
            ?? active.first
            ?? scenes.first(where: { $0.activationState == .foregroundInactive && $0.keyWindow != nil })
            ?? scenes.first(where: { $0.activationState == .foregroundInactive })
            ?? scenes.first
        return scene?.screen
    }

    @MainActor static func screen(for view: UIView?) -> UIScreen? {
        view?.window?.windowScene?.screen ?? activeScreen
    }

    @MainActor static func displaySupportsEDR(on screen: UIScreen?) -> Bool {
        (screen?.potentialEDRHeadroom ?? 1.0) > 1.0
    }

    @MainActor static var displaySupportsEDR: Bool {
        displaySupportsEDR(on: activeScreen)
    }

    static func clampedDisplayFPS(targetFPS: Int, maxFPS: Int?) -> Float {
        Float(min(max(targetFPS, 60), max(60, maxFPS ?? 60)))
    }

    let displayLayer: AVSampleBufferDisplayLayer
    private let presenter: VVVideoPresenter
    private let decoder: VVVideoDecoder
    private let sound = VVOpusAudio()
    private let lifecycle = NSLock()
    private var stopped = false
    private var displayLink: CADisplayLink?
    @MainActor var displayLinkFrameRateRange: CAFrameRateRange? {
        lifecycle.withLock { displayLink?.preferredFrameRateRange }
    }

    @MainActor init() {
        let surface = VVVideoSurface(frame: .zero)
        surface.isUserInteractionEnabled = false
        surface.backgroundColor = .black
        surface.isOpaque = true
        let layer = surface.layer as! AVSampleBufferDisplayLayer
        layer.videoGravity = .resizeAspect
        let videoPresenter = VVVideoPresenter(renderer: layer.sampleBufferRenderer)
        view = surface
        displayLayer = layer
        presenter = videoPresenter
        decoder = VVVideoDecoder(presenter: videoPresenter)

        videoPresenter.onResize = { [weak self] size in
            self?.notify { $0.onFirstFrame?(size) }
        }
        let request: () -> Void = { [weak self] in
            self?.notify { $0.onRepair?() }
        }
        decoder.onRepair = request
        videoPresenter.onFailure = request
    }

    private var active: Bool { lifecycle.withLock { !stopped && !resetting } }

    private func notify(_ action: @escaping (VVMediaPlayer) -> Void) {
        let token = lifecycle.withLock { generation }
        DispatchQueue.main.async { [weak self] in
            guard let self, self.lifecycle.withLock({
                !self.stopped && !self.resetting && token == self.generation
            }) else { return }
            action(self)
        }
    }

    // Called on the receive worker between streams. Drop old format, parameter
    // sets, audio and first-frame state without permanently stopping the view.
    func resetForReconnect() {
        let canReset = lifecycle.withLock {
            guard !stopped && !resetting else { return false }
            resetting = true
            return true
        }
        guard canReset else { return }
        decoder.resetForReconnect()
        sound.resetForReconnect()
        lifecycle.withLock {
            generation &+= 1
            resetting = false
        }
    }

    @MainActor func configureDisplay(targetFPS: Int, preferEDR: Bool, stretch: Bool) {
        let previousLink: CADisplayLink? = lifecycle.withLock {
            guard !stopped else { return nil }
            let old = displayLink
            displayLink = nil
            return old
        }
        previousLink?.invalidate()
        guard active else { return }
        let screen = Self.screen(for: view)
        displayLayer.videoGravity = stretch ? .resize : .resizeAspect
        displayLayer.wantsExtendedDynamicRangeContent = preferEDR && Self.displaySupportsEDR(on: screen)
        if targetFPS > 60 {
            let clamped = Self.clampedDisplayFPS(targetFPS: targetFPS, maxFPS: screen?.maximumFramesPerSecond)
            let link = CADisplayLink(target: VVDisplayLinkProxy(), selector: #selector(VVDisplayLinkProxy.tick(_:)))
            link.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: clamped, preferred: clamped)
            let attach: Bool = lifecycle.withLock {
                guard !stopped else { return false }
                displayLink = link
                return true
            }
            if attach {
                link.add(to: .main, forMode: .common)
            } else {
                link.invalidate()
            }
        }
    }

    func renderMetrics() -> (fps: Double, decodeUs: UInt32, hdrActive: Bool) {
        let p = presenter.currentStats()
        return (p.fps, decoder.lastDecodeMicroseconds, p.hdr)
    }

    func setMicUplink(enabled: Bool, onFrame: ((UInt16, Bool, Bool, [UInt8]) -> Void)?,
                      report: ((VVMicrophoneState) -> Void)? = nil) {
        guard active else { return }
        sound.setMicUplink(enabled: enabled, onFrame: onFrame, report: report)
    }

    func pausePresentation(_ paused: Bool) { presenter.setPaused(paused) }

    var compositionUs: UInt32 { presenter.compositionUs }
    func setCenterFailure(_ handler: @escaping () -> Void) { presenter.setCenterFailure(handler) }
    func resetVideo() { decoder.resetForReconnect(keepImage: true) }

    var desktopUploads: VVDesktopUploads? { presenter.prepareDesktop() }
    var patchTicket: UInt64? { decoder.patchTicket }

    func desktopPatch(_ patch: VVDesktopPacket, ticket: UInt64, confirm: @escaping () -> Void) {
        guard active else { return }
        presenter.offer(patch, ticket: ticket, confirm: confirm)
    }

    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool {
        video(bytes, codec: codec, frameID: frameID, keyframe: keyframe, layout: nil)
    }

    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool,
               layout: VVDesktopLayout?) -> Bool {
        guard active else { return true }
        return decoder.submit(bytes, codec: codec, frameID: frameID, keyframe: keyframe,
                              layout: layout, stage: onStage ?? { _, _ in })
    }

    func audio(_ bytes: UnsafeRawBufferPointer, channels: UInt16) {
        guard active else { return }
        sound.play(bytes, channels: channels)
    }

    func stop() {
        // Never form `[weak self]` here because `stop()` can run inside `deinit` on a non-main thread.
        let (shouldStop, linkToInvalidate): (Bool, CADisplayLink?) = lifecycle.withLock {
            guard !stopped else { return (false, nil) }
            stopped = true
            let link = displayLink
            displayLink = nil
            return (true, link)
        }
        guard shouldStop else { return }
        if let linkToInvalidate {
            if Thread.isMainThread {
                linkToInvalidate.invalidate()
            } else {
                DispatchQueue.main.async { linkToInvalidate.invalidate() }
            }
        }
        sound.stop()
        // A hardware decoder can still own in-flight buffers. Drain outside the
        // main thread and never wait for its callback while holding lifecycle.
        DispatchQueue.global(qos: .userInitiated).async { [decoder] in decoder.stop() }
    }

    deinit { stop() }
}
