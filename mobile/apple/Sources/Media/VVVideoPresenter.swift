import AVFoundation
import CoreVideo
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
    private var paused = false
    private var previousSize: CGSize = .zero
    private var format: CMVideoFormatDescription?
    private let statsLock = NSLock()
    private var windowStartNs: UInt64 = 0
    private var windowFrames: UInt32 = 0
    private var lastSubmittedNs: UInt64 = 0
    private var measuredFPS: Double = 0
    private var isHDR10Active = false

    var onResize: ((CGSize) -> Void)?
    var onFailure: (() -> Void)?

    init(renderer: AVSampleBufferVideoRenderer) { self.renderer = renderer }

    func currentStats() -> (fps: Double, hdr: Bool) {
        statsLock.withLock {
            let idle = DispatchTime.now().uptimeNanoseconds - lastSubmittedNs >= 1_000_000_000
            return (idle ? 0 : measuredFPS, isHDR10Active)
        }
    }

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

    func setPaused(_ value: Bool) {
        queue.async { [weak self] in
            guard let self, !stopped else { return }
            paused = value
            if !paused { drain() }
        }
    }

    private func drain() {
        guard !paused, let frame = pending, !stopped else { return }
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
        recordSubmittedFrame(frame.image)
        frame.stage(frame.id, .submitted)
        let size = frameSize(sample, image: frame.image)
        if previousSize != size {
            previousSize = size
            onResize?(size)
        }
    }

    static func carriesPQ(_ image: CVPixelBuffer) -> Bool {
        guard let transfer = CVBufferCopyAttachment(image, kCVImageBufferTransferFunctionKey, nil) else {
            return false
        }
        return CFEqual(transfer, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ)
    }

    private func recordSubmittedFrame(_ image: CVPixelBuffer) {
        let now = DispatchTime.now().uptimeNanoseconds
        let hdr = Self.carriesPQ(image)
        statsLock.withLock {
            isHDR10Active = hdr
            defer { lastSubmittedNs = now }
            if windowStartNs == 0 || now - lastSubmittedNs >= 1_000_000_000 {
                windowStartNs = now
                windowFrames = 0
                measuredFPS = 0
                return
            }
            windowFrames &+= 1
            let elapsed = now - windowStartNs
            if elapsed >= 500_000_000 {
                measuredFPS = Double(windowFrames) * 1_000_000_000.0 / Double(elapsed)
                windowStartNs = now
                windowFrames = 0
            }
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

    func stop() { flush(permanent: true) }

    func resetForReconnect() { flush(permanent: false) }

    private func flush(permanent: Bool) {
        queue.sync {
            guard !stopped else { return }
            stopped = permanent
            format = nil
            previousSize = .zero
            statsLock.withLock {
                windowStartNs = 0
                lastSubmittedNs = 0
                measuredFPS = 0
                isHDR10Active = false
            }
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
