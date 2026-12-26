import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

/// Serial access-unit submission, independent of asynchronous VideoToolbox callbacks.
final class VVVideoDecoder {
    typealias Stage = (UInt32, VVVideoStage) -> Void

    private let inputLock = NSLock()
    private var stopped = false
    private var session: VTDecompressionSession?
    private var format: CMVideoFormatDescription?
    private var codec: VVCodec?
    private var parameters: [Int: Data] = [:]
    private var serial: UInt64 = 0
    private let callbackLock = NSLock()
    private var pending: Set<UInt64> = []
    private var failed = false
    private let presenter: VVVideoPresenter
    var onRepair: (() -> Void)?

    init(presenter: VVVideoPresenter) { self.presenter = presenter }

    func submit(_ bytes: UnsafeRawBufferPointer, codec next: VVCodec, frameID: UInt32,
                keyframe: Bool, stage: @escaping Stage) -> Bool {
        inputLock.lock()
        defer { inputLock.unlock() }
        guard !stopped else { return true }
        guard let picture = VVAccessUnit(bytes, codec: next) else {
            invalidate()
            stage(frameID, .discarded)
            return false
        }
        if codec != next {
            invalidate()
            codec = next
            parameters.removeAll()
        }
        for (index, data) in picture.parameters where parameters[index] != data {
            if session != nil { invalidate() }
            parameters[index] = data
        }
        guard picture.hasPicture else {
            stage(frameID, .discarded)
            return true
        }
        // Backpressure applies before another reference picture is submitted. Only
        // already decoded output may be coalesced without breaking the prediction chain.
        if let session, callbackLock.withLock({ pending.count >= 3 }) {
            VTDecompressionSessionWaitForAsynchronousFrames(session)
        }
        if callbackLock.withLock({ failed }) { invalidate() }
        if session == nil, keyframe || picture.randomAccess { configure(next) }
        let now = CMClockGetTime(CMClockGetHostTimeClock())
        guard let session, let format, let sample = picture.sample(bytes, format: format, pts: now) else {
            invalidate()
            stage(frameID, .discarded)
            return false
        }

        serial &+= 1
        let ticket = serial
        _ = callbackLock.withLock { pending.insert(ticket) }
        let started = DispatchTime.now().uptimeNanoseconds
        var info = VTDecodeInfoFlags()
        let status = VTDecompressionSessionDecodeFrame(
            session, sampleBuffer: sample, flags: [._EnableAsynchronousDecompression],
            infoFlagsOut: &info
        ) { [weak self] status, flags, image, pts, _ in
            guard let self else { return }
            let accepted = self.callbackLock.withLock {
                guard self.pending.remove(ticket) != nil else { return false }
                if status != noErr { self.failed = true }
                return true
            }
            guard accepted else { return }
            guard status == noErr, !flags.contains(.frameDropped), let image else {
                stage(frameID, .discarded)
                if status != noErr { self.onRepair?() }
                return
            }
            let elapsed = (DispatchTime.now().uptimeNanoseconds - started) / 1000
            stage(frameID, .decoded(microseconds: UInt32(clamping: elapsed)))
            self.presenter.show(image, pts: pts, frameID: frameID, serial: ticket, stage: stage)
        }
        if status != noErr || info.contains(.frameDropped) {
            if callbackLock.withLock({ pending.remove(ticket) != nil }) {
                stage(frameID, .discarded)
            }
            if status != noErr {
                invalidate()
                return false
            }
        }
        return true
    }

    func stop() {
        inputLock.withLock {
            stopped = true
            invalidate()
            presenter.stop()
        }
    }

    private func invalidate() {
        if let session {
            VTDecompressionSessionWaitForAsynchronousFrames(session)
            VTDecompressionSessionInvalidate(session)
        }
        session = nil
        format = nil
        callbackLock.withLock {
            pending.removeAll(keepingCapacity: true)
            failed = false
        }
    }

    private func configure(_ codec: VVCodec) {
        guard let desc = Self.makeFormat(codec, parameters: parameters) else { return }
        var spec: [CFString: Any] = [:]
        #if !targetEnvironment(simulator)
        spec[kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder] = true
        #endif
        let attrs: [CFString: Any] = [kCVPixelBufferIOSurfacePropertiesKey: [String: Any]()]
        var created: VTDecompressionSession?
        guard VTDecompressionSessionCreate(
            allocator: nil, formatDescription: desc, decoderSpecification: spec as CFDictionary,
            imageBufferAttributes: attrs as CFDictionary, outputCallback: nil,
            decompressionSessionOut: &created
        ) == noErr, let created else { return }
        VTSessionSetProperty(created, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        session = created
        format = desc
    }

    static func makeFormat(_ codec: VVCodec, parameters: [Int: Data]) -> CMVideoFormatDescription? {
        let expected = codec == .hevc ? [0, 1, 2] : [1, 2]
        let sets = expected.compactMap { parameters[$0] }.map { $0 as NSData }
        guard sets.count == expected.count, sets.allSatisfy({ $0.length > 0 }) else { return nil }
        // NSData keeps even inline Swift Data storage stable for the whole C call.
        return withExtendedLifetime(sets) {
            let ptrs = sets.map { $0.bytes.assumingMemoryBound(to: UInt8.self) }
            let sizes = sets.map { $0.length }
            var desc: CMFormatDescription?
            let status: OSStatus
            if codec == .hevc {
                status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                    allocator: nil, parameterSetCount: sets.count, parameterSetPointers: ptrs,
                    parameterSetSizes: sizes, nalUnitHeaderLength: 4, extensions: nil,
                    formatDescriptionOut: &desc)
            } else {
                status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: nil, parameterSetCount: sets.count, parameterSetPointers: ptrs,
                    parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &desc)
            }
            return status == noErr ? desc : nil
        }
    }
}

private extension VVAccessUnit {
    func sample(_ bytes: UnsafeRawBufferPointer, format: CMVideoFormatDescription,
                pts: CMTime) -> CMSampleBuffer? {
        var block: CMBlockBuffer?
        var output: UnsafeMutablePointer<Int8>?
        var contiguous = 0
        guard CMBlockBufferCreateWithMemoryBlock(
            allocator: nil, memoryBlock: nil, blockLength: byteCount, blockAllocator: nil,
            customBlockSource: nil, offsetToData: 0, dataLength: byteCount,
            flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block
        ) == noErr, let block,
        CMBlockBufferGetDataPointer(block, atOffset: 0, lengthAtOffsetOut: &contiguous,
                                    totalLengthOut: nil, dataPointerOut: &output) == noErr,
        let output, contiguous == byteCount,
        write(bytes, to: UnsafeMutableRawBufferPointer(start: output, count: byteCount)) else { return nil }

        var timing = CMSampleTimingInfo(duration: .invalid, presentationTimeStamp: pts, decodeTimeStamp: .invalid)
        var length = byteCount
        var sample: CMSampleBuffer?
        guard CMSampleBufferCreateReady(
            allocator: nil, dataBuffer: block, formatDescription: format, sampleCount: 1,
            sampleTimingEntryCount: 1, sampleTimingArray: &timing, sampleSizeEntryCount: 1,
            sampleSizeArray: &length, sampleBufferOut: &sample
        ) == noErr else { return nil }
        return sample
    }
}
