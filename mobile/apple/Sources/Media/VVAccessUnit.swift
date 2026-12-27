import Foundation

/// An index into one borrowed VSP access unit. Parameter sets outlive the Rust read buffer.
/// All other bytes are copied exactly once, directly into CoreMedia's compressed block.
struct VVAccessUnit {
    private(set) var parameters: [Int: Data] = [:]
    private var slices: [Range<Int>] = []
    private let lengthPrefixed: Bool
    private(set) var byteCount = 0
    private(set) var randomAccess = false
    private(set) var hasPicture = false

    init?(_ bytes: UnsafeRawBufferPointer, codec: VVCodec) {
        if codec == .av1 {
            guard let av1 = VVAv1Parser.scan(bytes) else { return nil }
            lengthPrefixed = false
            if let seq = av1.sequenceHeaderObu { parameters[0] = seq }
            slices = av1.spans
            byteCount = av1.byteCount
            randomAccess = av1.randomAccess
            hasPicture = av1.hasPicture
            return
        }

        lengthPrefixed = true
        guard let base = bytes.baseAddress, bytes.count >= 4, bytes.count <= 4 << 20 else { return nil }
        var start: Int?
        var cursor = 2
        var count = 0
        // Search for 01 first. The encoded payload uses emulation prevention for 00 00 01.
        while cursor < bytes.count,
              let one = memchr(base.advanced(by: cursor), 1, bytes.count - cursor) {
            let end = base.distance(to: UnsafeRawPointer(one))
            cursor = end + 1
            guard bytes[end - 2] == 0, bytes[end - 1] == 0 else { continue }
            var prefix = end - 2
            while prefix > 0 && bytes[prefix - 1] == 0 { prefix -= 1 }
            count += 1
            guard count <= 1024 else { return nil }
            if let start {
                guard start < prefix, append(start..<prefix, in: bytes, codec: codec) else { return nil }
            } else if prefix != 0 {
                return nil
            }
            start = cursor
        }
        guard let start, start < bytes.count, append(start..<bytes.count, in: bytes, codec: codec)
        else { return nil }
    }

    private mutating func append(_ span: Range<Int>, in bytes: UnsafeRawBufferPointer,
                                 codec: VVCodec) -> Bool {
        let first = bytes[span.lowerBound]
        guard first & 0x80 == 0 else { return false }
        let parameter: Int?
        if codec == .hevc {
            guard span.count >= 2, bytes[span.lowerBound + 1] & 7 != 0 else { return false }
            let type = Int((first >> 1) & 63)
            if type == 35 || type == 38 { return true } // AUD or filler
            parameter = (32...34).contains(type) ? type - 32 : nil
            randomAccess = randomAccess || (16...21).contains(type)
            hasPicture = hasPicture || type < 32
        } else {
            let type = Int(first & 31)
            if type == 9 || type == 12 { return true }
            parameter = (7...8).contains(type) ? type - 6 : nil
            randomAccess = randomAccess || type == 5
            hasPicture = hasPicture || (1...5).contains(type)
        }
        if let parameter {
            guard span.count <= 65536 else { return false }
            parameters[parameter] = Data(bytes[span])
        } else {
            byteCount += 4 + span.count
            slices.append(span)
        }
        return true
    }

    /// CoreMedia consumes a 4-byte big-endian length before each H.264/HEVC NAL, or raw low-overhead OBUs for AV1.
    func write(_ bytes: UnsafeRawBufferPointer, to target: UnsafeMutableRawBufferPointer) -> Bool {
        guard byteCount > 0, target.count == byteCount,
              let output = target.baseAddress, let input = bytes.baseAddress else { return false }
        var offset = 0
        for span in slices {
            guard span.upperBound <= bytes.count else { return false }
            let destination = output.advanced(by: offset)
            if lengthPrefixed {
                var size = UInt32(span.count).bigEndian
                withUnsafeBytes(of: &size) { destination.copyMemory(from: $0.baseAddress!, byteCount: 4) }
                destination.advanced(by: 4).copyMemory(from: input.advanced(by: span.lowerBound),
                                                       byteCount: span.count)
                offset += 4 + span.count
            } else {
                destination.copyMemory(from: input.advanced(by: span.lowerBound), byteCount: span.count)
                offset += span.count
            }
        }
        return offset == byteCount
    }
}
