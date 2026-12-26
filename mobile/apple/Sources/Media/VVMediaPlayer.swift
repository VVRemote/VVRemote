import AVFoundation
import UIKit
import VideoToolbox

private final class VVVideoSurface: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
}

/// A player belongs to one authenticated VSP session. The session lends the access
/// unit to video()/audio() until they return and owns all transport operations.
final class VVMediaPlayer: VVMediaSink {
    let view: UIView
    var onFirstFrame: ((CGSize) -> Void)?
    var onRepair: (() -> Void)?
    var onStage: ((UInt32, VVVideoStage) -> Void)?
    static var supportsHEVC: Bool { VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC) }

    private let decoder: VVVideoDecoder
    private let sound = VVOpusAudio()
    private let lifecycle = NSLock()
    private var stopped = false

    @MainActor init() {
        let surface = VVVideoSurface(frame: .zero)
        surface.isUserInteractionEnabled = false
        surface.backgroundColor = .black
        surface.isOpaque = true
        let layer = surface.layer as! AVSampleBufferDisplayLayer
        layer.videoGravity = .resizeAspect
        let presenter = VVVideoPresenter(renderer: layer.sampleBufferRenderer)
        view = surface
        decoder = VVVideoDecoder(presenter: presenter)
        presenter.onResize = { [weak self] size in
            DispatchQueue.main.async { [weak self] in
                guard let self, self.active else { return }
                self.onFirstFrame?(size)
            }
        }
        let request: () -> Void = { [weak self] in
            DispatchQueue.main.async { [weak self] in
                guard let self, self.active else { return }
                self.onRepair?()
            }
        }
        decoder.onRepair = request
        presenter.onFailure = request
    }

    private var active: Bool { lifecycle.withLock { !stopped } }

    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool {
        guard active else { return true }
        return decoder.submit(bytes, codec: codec, frameID: frameID, keyframe: keyframe,
                              stage: onStage ?? { _, _ in })
    }

    func audio(_ bytes: UnsafeRawBufferPointer, channels: UInt16) {
        guard active else { return }
        sound.play(bytes, channels: channels)
    }

    func stop() {
        guard lifecycle.withLock({
            guard !stopped else { return false }
            stopped = true
            return true
        }) else { return }
        sound.stop()
        // A hardware decoder can still own in-flight buffers. Drain outside the
        // main thread and never wait for its callback while holding lifecycle.
        DispatchQueue.global(qos: .userInitiated).async { [decoder] in decoder.stop() }
    }

    deinit { stop() }
}
