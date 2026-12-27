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
        let ticket: UInt64
        let layout: VVDesktopLayout?
        let stage: VVVideoDecoder.Stage
    }

    private struct Overlay {
        let patch: VVDesktopPatch
        let ticket: UInt64
        let confirm: () -> Void
    }

    private let renderer: AVSampleBufferVideoRenderer
    private let queue = DispatchQueue(label: "VVRemote.present", qos: .userInteractive)
    private var pending: Frame?
    private var newest: UInt64 = 0
    private var compositor: VVMetalDesktop?
    private var reference: Frame?
    private var overlay: Overlay?
    private var latestReceipt: (ticket: UInt64, serial: UInt32)?
    private var epoch: UInt64 = 0
    private var busy = false
    private var centerMisses = 0
    private var centerFailure: (() -> Void)?
    private var desktopWorkUs: UInt32 = 0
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

    func prepareDesktop() -> Bool {
        queue.sync {
            guard !stopped else { return false }
            if compositor == nil { compositor = try? VVMetalDesktop() }
            return compositor != nil
        }
    }

    func setCenterFailure(_ handler: @escaping () -> Void) {
        queue.sync { centerFailure = handler }
    }

    var compositionUs: UInt32 { statsLock.withLock { desktopWorkUs } }

    func currentStats() -> (fps: Double, hdr: Bool) {
        statsLock.withLock {
            let idle = DispatchTime.now().uptimeNanoseconds - lastSubmittedNs >= 1_000_000_000
            return (idle ? 0 : measuredFPS, isHDR10Active)
        }
    }

    func show(_ image: CVPixelBuffer, pts: CMTime, frameID: UInt32, serial: UInt64,
              layout: VVDesktopLayout? = nil, stage: @escaping VVVideoDecoder.Stage) {
        queue.sync {
            guard !stopped, serial > newest else {
                stage(frameID, .discarded)
                return
            }
            newest = serial
            // Never source a move from the result of a previous patch. A patch may
            // reach us while the matching access unit is still in VideoToolbox.
            reference = nil
            if let overlay, overlay.ticket < serial { self.overlay = nil }
            if let pending { pending.stage(pending.id, .discarded) }
            pending = Frame(image: image, pts: pts, id: frameID, ticket: serial, layout: layout, stage: stage)
            drain()
        }
    }

    func offer(_ patch: VVDesktopPatch, ticket: UInt64, confirm: @escaping () -> Void) {
        queue.sync {
            guard !stopped, ticket >= newest, compositor != nil else { return }
            if patch.serial != 0 {
                if let prev = latestReceipt, prev.ticket == ticket,
                   !VVDesktopPatch.isNewer(patch.serial, than: prev.serial) { return }
                latestReceipt = (ticket, patch.serial)
            }
            overlay = Overlay(patch: patch, ticket: ticket, confirm: confirm)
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
        guard !paused, !stopped, pending != nil || (overlay != nil && reference != nil) else { return }
        // A stale patch may still be using the GPU. A new ordinary IOSurface
        // supersedes it immediately without waiting for its completion callback.
        if busy && (pending == nil || pending?.layout?.centered == true) { return }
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
        if let frame = pending {
            pending = nil
            if let layout = frame.layout, layout.centered {
                compose(frame, layout: layout, update: nil)
            } else if enqueue(frame.image, pts: frame.pts, deadline: nil) {
                if frame.layout != nil { reference = frame }
                frame.stage(frame.id, .submitted)
                if overlay != nil { drain() }
            } else {
                frame.stage(frame.id, .discarded)
                onFailure?()
            }
        } else if let frame = reference, let layout = frame.layout,
                  let update = overlay, update.ticket == frame.ticket {
            overlay = nil
            guard frame.id == update.patch.base, !layout.centered else { return }
            compose(frame, layout: layout, update: update)
        }
    }

    private func compose(_ frame: Frame, layout: VVDesktopLayout, update: Overlay?) {
        let generation = epoch
        let deadline = update?.patch.deadline ?? layout.deadline
        busy = true
        let submitted = compositor?.render(frame.image, layout: layout, patch: update?.patch,
                                           deadline: deadline) { [weak self] image in
            self?.queue.async { [weak self] in
                guard let self, self.epoch == generation, !self.stopped else { return }
                self.finish(image, frame: frame, update: update, deadline: deadline)
            }
        }
        if submitted != true { finish(nil, frame: frame, update: update, deadline: deadline) }
    }

    private func finish(_ result: CVPixelBuffer?, frame: Frame, update: Overlay?, deadline: VVDesktopDeadline) {
        busy = false
        defer { drain() }
        let now = DispatchTime.now().uptimeNanoseconds
        let current = newest == frame.ticket && !paused
        if current && result == nil { recordWork(deadline, now: now) }
        if let update {
            // A superseding cumulative update wins even if Metal finishes the old one first.
            guard current, overlay == nil, reference?.ticket == update.ticket else { return }
            let pts = CMClockGetTime(CMClockGetHostTimeClock())
            guard let result, enqueue(result, pts: pts, deadline: deadline) else {
                onFailure?()
                return
            }
            if update.patch.serial != 0 { update.confirm() }
        } else {
            guard current, let result, enqueue(result, pts: frame.pts, deadline: deadline) else {
                frame.stage(frame.id, .discarded)
                if !paused && (current || !deadline.admits()) {
                    centerMisses += 1
                    if centerMisses >= 3 {
                        centerMisses = 0
                        centerFailure?()
                    } else if current { onFailure?() }
                }
                return
            }
            centerMisses = 0
            frame.stage(frame.id, .submitted)
        }
    }

    private func recordWork(_ deadline: VVDesktopDeadline, now: UInt64) {
        let microseconds = UInt32(clamping: (now - deadline.start + 999) / 1_000)
        statsLock.withLock { desktopWorkUs = microseconds }
    }

    private func enqueue(_ image: CVPixelBuffer, pts: CMTime, deadline: VVDesktopDeadline?) -> Bool {
        guard let sample = sample(for: image, at: pts), renderer.isReadyForMoreMediaData else { return false }
        let admission = DispatchTime.now().uptimeNanoseconds
        if let deadline, !deadline.admits(admission) {
            recordWork(deadline, now: admission)
            return false
        }
        renderer.enqueue(sample)
        if let deadline { recordWork(deadline, now: admission) }
        guard renderer.status != .failed else { return false }
        recordSubmittedFrame(image, direct: deadline == nil)
        let size = frameSize(sample, image: image)
        if previousSize != size {
            previousSize = size
            onResize?(size)
        }
        return true
    }

    static func carriesPQ(_ image: CVPixelBuffer) -> Bool {
        guard let transfer = CVBufferCopyAttachment(image, kCVImageBufferTransferFunctionKey, nil) else {
            return false
        }
        return CFEqual(transfer, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ)
    }

    private func recordSubmittedFrame(_ image: CVPixelBuffer, direct: Bool) {
        let now = DispatchTime.now().uptimeNanoseconds
        let hdr = Self.carriesPQ(image)
        statsLock.withLock {
            isHDR10Active = hdr
            if direct { desktopWorkUs = 0 }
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

    func resetForReconnect(keepImage: Bool = false) { flush(permanent: false, keepImage: keepImage) }

    private func flush(permanent: Bool, keepImage: Bool = false) {
        queue.sync {
            guard !stopped else { return }
            stopped = permanent
            epoch &+= 1
            busy = false
            centerMisses = 0
            reference = nil
            overlay = nil
            latestReceipt = nil
            if permanent { compositor = nil; centerFailure = nil }
            format = nil
            if !keepImage { previousSize = .zero }
            statsLock.withLock {
                windowStartNs = 0
                lastSubmittedNs = 0
                measuredFPS = 0
                isHDR10Active = false
                desktopWorkUs = 0
            }
            if waiting {
                renderer.stopRequestingMediaData()
                waiting = false
            }
            if let pending { pending.stage(pending.id, .discarded) }
            pending = nil
            renderer.flush(removingDisplayedImage: !keepImage, completionHandler: nil)
        }
    }
}
