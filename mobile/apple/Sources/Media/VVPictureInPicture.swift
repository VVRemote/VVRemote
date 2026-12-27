import AVFoundation
import AVKit
import UIKit

/// The system receives the existing presentation layer. No second decoder or screen copy.
@MainActor final class VVPictureInPicture: NSObject, @preconcurrency AVPictureInPictureControllerDelegate,
        @preconcurrency AVPictureInPictureSampleBufferPlaybackDelegate {
    static var supported: Bool { AVPictureInPictureController.isPictureInPictureSupported() }
    private var controller: AVPictureInPictureController?
    private var transition = false
    private var returning = false
    private var paused = false
    private var backgroundCheck: Task<Void, Never>?
    var onClose: (() -> Void)?
    var onVisible: ((Bool) -> Void)?
    var onPause: ((Bool) -> Void)?

    func install(_ layer: AVSampleBufferDisplayLayer) {
        guard Self.supported, controller == nil else { return }
        let source = AVPictureInPictureController.ContentSource(sampleBufferDisplayLayer: layer,
                                                                playbackDelegate: self)
        let pip = AVPictureInPictureController(contentSource: source)
        pip.requiresLinearPlayback = true
        pip.delegate = self
        pip.canStartPictureInPictureAutomaticallyFromInline = true
        controller = pip
    }

    func sceneChanged(background: Bool) {
        backgroundCheck?.cancel()
        if !background { return }
        guard controller != nil else { onClose?(); return }
        // UIKit can deliver the scene event before the PiP delegate callback.
        backgroundCheck = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled, let self, !transition,
                  controller?.isPictureInPictureActive != true else { return }
            onClose?()
        }
    }

    func stop() {
        backgroundCheck?.cancel()
        controller?.delegate = nil
        controller?.canStartPictureInPictureAutomaticallyFromInline = false
        controller?.stopPictureInPicture()
        controller?.contentSource = nil
        controller = nil
        onClose = nil
        onVisible = nil
        onPause = nil
    }

    func pictureInPictureControllerWillStartPictureInPicture(_ controller: AVPictureInPictureController) {
        returning = false
        transition = true
        onVisible?(true)
    }

    func pictureInPictureControllerDidStartPictureInPicture(_ controller: AVPictureInPictureController) {
        transition = false
        backgroundCheck?.cancel()
    }

    func pictureInPictureController(_ controller: AVPictureInPictureController,
                                    failedToStartPictureInPictureWithError error: Error) {
        transition = false
        onVisible?(false)
        if UIApplication.shared.applicationState == .background { onClose?() }
    }

    func pictureInPictureController(_ controller: AVPictureInPictureController,
                                    restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completion: @escaping (Bool) -> Void) {
        returning = true
        completion(true)
    }

    func pictureInPictureControllerDidStopPictureInPicture(_ controller: AVPictureInPictureController) {
        transition = false
        if paused { paused = false; onPause?(false) }
        onVisible?(false)
        if !returning && UIApplication.shared.applicationState == .background { onClose?() }
        returning = false
    }

    func pictureInPictureController(_ controller: AVPictureInPictureController, setPlaying playing: Bool) {
        paused = !playing
        onPause?(paused)
        controller.invalidatePlaybackState()
    }
    func pictureInPictureControllerIsPlaybackPaused(_ controller: AVPictureInPictureController) -> Bool { paused }
    func pictureInPictureControllerTimeRangeForPlayback(_ controller: AVPictureInPictureController) -> CMTimeRange {
        CMTimeRange(start: .zero, duration: .positiveInfinity)
    }
    func pictureInPictureController(_ controller: AVPictureInPictureController,
                                    didTransitionToRenderSize newRenderSize: CMVideoDimensions) {}
    func pictureInPictureController(_ controller: AVPictureInPictureController,
                                    skipByInterval skipInterval: CMTime, completion: @escaping () -> Void) { completion() }
}
