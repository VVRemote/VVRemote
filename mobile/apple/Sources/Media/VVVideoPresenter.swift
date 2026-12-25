import AVFoundation
import UIKit

/// AVSampleBufferVideoRenderer can consume the decoder's IOSurface off the UI thread.
/// Keep one latest decoded picture when the display is busy, including a final still.
final class VVVideoPresenter {
    private struct Frame {
        let image: CVPixelBuffer
        let pts: CMTime
        let id: UInt32
        let stage: VVVideoDecoder.Stage
    }

    private let renderer: AVSampleBufferVideoRenderer
    private let queue = DispatchQueue(label: "VVRemote.present", qos: .userInteractive)
    private var pending: Frame?
    private var newest: UInt64 = 0
    private var waiting = false
    private var stopped = false
    private var previousSize: CGSize = .zero
    private var format: CMVideoFormatDescription?
    var onResize: ((CGSize) -> Void)?
    var onFailure: (() -> Void)?

    init(renderer: AVSampleBufferVideoRenderer) { self.renderer = renderer }

    func show(_ image: CVPixelBuffer, pts: CMTime, frameID: UInt32, serial: UInt64,
              stage: @escaping VVVideoDecoder.Stage) {
        queue.sync {
            guard !stopped, serial > newest else {
                stage(frameID, .discarded)
                return
            }
            newest = serial
            if let pending { pending.stage(pending.id, .discarded) }
            pending = Frame(image: image, pts: pts, id: frameID, stage: stage)
            drain()
        }
    }

    private func drain() {
        guard let frame = pending, !stopped else { return }
        if renderer.status == .failed || renderer.requiresFlushToResumeDecoding {
            renderer.flush()
        }
        guard renderer.isReadyForMoreMediaData else {
            guard !waiting else { return }
            waiting = true
            renderer.requestMediaDataWhenReady(on: queue) { [weak self] in
                guard let self, self.waiting else { return }
                self.renderer.stopRequestingMediaData()
                self.waiting = false
                self.drain()
            }
            return
        }
        pending = nil
        guard let sample = sample(for: frame.image, at: frame.pts) else {
            frame.stage(frame.id, .discarded)
            onFailure?()
            return
        }
        renderer.enqueue(sample)
        frame.stage(frame.id, .submitted)
        let size = frameSize(sample, image: frame.image)
        if previousSize != size {
            previousSize = size
            onResize?(size)
        }
    }

    private func frameSize(_ sample: CMSampleBuffer, image: CVPixelBuffer) -> CGSize {
        if let format = CMSampleBufferGetFormatDescription(sample) {
            let size = CMVideoFormatDescriptionGetPresentationDimensions(
                format, usePixelAspectRatio: true, useCleanAperture: true)
            if size.width > 0, size.height > 0 { return size }
        }
        return CGSize(width: CVPixelBufferGetWidth(image), height: CVPixelBufferGetHeight(image))
    }

    private func sample(for image: CVPixelBuffer, at pts: CMTime) -> CMSampleBuffer? {
        if format.map({ !CMVideoFormatDescriptionMatchesImageBuffer($0, imageBuffer: image) }) ?? true {
            guard CMVideoFormatDescriptionCreateForImageBuffer(
                allocator: nil, imageBuffer: image, formatDescriptionOut: &format
            ) == noErr else { return nil }
        }
        var sample: CMSampleBuffer?
        var timing = CMSampleTimingInfo(duration: .invalid, presentationTimeStamp: pts, decodeTimeStamp: .invalid)
        guard let format, CMSampleBufferCreateReadyWithImageBuffer(
            allocator: nil, imageBuffer: image, formatDescription: format,
            sampleTiming: &timing, sampleBufferOut: &sample
        ) == noErr, let sample,
        let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
        let first = CFArrayGetValueAtIndex(attachments, 0) else { return nil }
        let dict = Unmanaged<CFMutableDictionary>.fromOpaque(first).takeUnretainedValue()
        CFDictionarySetValue(dict,
                             Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                             Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        return sample
    }

    func stop() {
        queue.sync {
            stopped = true
            if waiting {
                renderer.stopRequestingMediaData()
                waiting = false
            }
            if let pending { pending.stage(pending.id, .discarded) }
            pending = nil
            renderer.flush(removingDisplayedImage: true, completionHandler: nil)
        }
    }
}
