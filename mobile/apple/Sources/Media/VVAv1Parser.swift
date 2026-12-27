import Foundation

/// Parses AV1 Low-Overhead Bitstream Format temporal units and extracts ISO-BMFF `av1C`
/// codec configuration records from `OBU_SEQUENCE_HEADER` (AV1 Spec §5.3, §5.5.1, §5.5.2).
struct VVAv1SequenceHeader: Equatable {
    let profile: UInt8
    let levelIdx0: UInt8
    let tier0: UInt8
    let width: Int32
    let height: Int32
    let highBitdepth: Bool
    let twelveBit: Bool
    let monochrome: Bool
    let subsamplingX: UInt8
    let subsamplingY: UInt8
    let chromaSamplePosition: UInt8
    let colorPrimaries: UInt8
    let transferCharacteristics: UInt8
    let matrixCoefficients: UInt8
    let fullRange: Bool
    let rawObu: Data

    var bitDepth: Int { twelveBit ? 12 : (highBitdepth ? 10 : 8) }
    var isHdr10PQ: Bool { highBitdepth && colorPrimaries == 9 && transferCharacteristics == 16 }

    var av1CRecord: Data {
        var out = Data(capacity: 4 + rawObu.count)
        out.append(0x81) // marker = 1 (1 bit), version = 1 (7 bits)
        out.append((profile << 5) | (levelIdx0 & 0x1F))
        var byte2 = (tier0 & 1) << 7
        if highBitdepth { byte2 |= 0x40 }
        if twelveBit { byte2 |= 0x20 }
        if monochrome { byte2 |= 0x10 }
        byte2 |= (subsamplingX & 1) << 3
        byte2 |= (subsamplingY & 1) << 2
        byte2 |= chromaSamplePosition & 0x03
        out.append(byte2)
        out.append(0x00)
        out.append(rawObu)
        return out
    }
}

enum VVAv1Parser {
    struct ScanResult {
        var sequenceHeaderObu: Data?
        var spans: [Range<Int>] = []
        var byteCount = 0
        var randomAccess = false
        var hasPicture = false
    }

    static func readLeb128(_ bytes: UnsafeRawBufferPointer, from index: inout Int, end: Int) -> Int? {
        guard index >= 0, end <= bytes.count else { return nil }
        var value: UInt64 = 0
        for i in 0..<8 {
            guard index < end else { return nil }
            let byte = bytes[index]
            index += 1
            value |= UInt64(byte & 0x7F) << (i * 7)
            if (byte & 0x80) == 0 {
                guard value <= UInt64(Int32.max) else { return nil }
                return Int(value)
            }
        }
        return nil
    }

    static func scan(_ bytes: UnsafeRawBufferPointer) -> ScanResult? {
        guard !bytes.isEmpty, bytes.count <= 4 << 20 else { return nil }
        var result = ScanResult()
        var cursor = 0
        var obuCount = 0
        var reducedStill = false
        while cursor < bytes.count {
            obuCount += 1
            guard obuCount <= 512 else { return nil }
            let obuStart = cursor
            let header = bytes[cursor]
            cursor += 1
            // obu_forbidden_bit (bit 7) must be 0.
            guard (header & 0x81) == 0 else { return nil }
            let obuType = (header >> 3) & 0x0F
            let hasExtension = (header & 0x04) != 0
            let hasSizeField = (header & 0x02) != 0
            if hasExtension {
                guard cursor < bytes.count, bytes[cursor] & 7 == 0 else { return nil }
                cursor += 1
            }
            let payloadSize: Int
            if hasSizeField {
                guard let parsed = readLeb128(bytes, from: &cursor, end: bytes.count),
                      parsed >= 0, cursor + parsed <= bytes.count else { return nil }
                payloadSize = parsed
            } else {
                // CoreMedia sample buffers require low-overhead OBUs with explicit size fields.
                return nil
            }
            let payloadStart = cursor
            let obuEnd = payloadStart + payloadSize
            cursor = obuEnd

            switch obuType {
            case 2, 8, 15:
                // Strip OBU_TEMPORAL_DELIMITER (2), OBU_TILE_LIST (8), and OBU_PADDING (15) per AV1-ISOBMFF §2.4.
                continue
            case 1: // OBU_SEQUENCE_HEADER
                guard payloadSize > 0, payloadSize <= 4096 else { return nil }
                let obuData = Data(bytes[obuStart..<obuEnd])
                guard parseSequenceHeader(obu: obuData) != nil else { return nil }
                reducedStill = bytes[payloadStart] & 0x08 != 0
                result.sequenceHeaderObu = obuData
            case 3, 6: // OBU_FRAME_HEADER (3) or OBU_FRAME (6)
                guard payloadSize > 0 else { return nil }
                result.hasPicture = true
                // show_existing_frame == 0 and frame_type == KEY_FRAME.
                // A repeated sequence header alone cannot restore a reference chain.
                if bytes[payloadStart] & 0xE0 == 0 || reducedStill { result.randomAccess = true }
            case 4: // OBU_TILE_GROUP requires a frame header.
                guard result.hasPicture, payloadSize > 0 else { return nil }
            default:
                break
            }

            let span = obuStart..<obuEnd
            result.spans.append(span)
            result.byteCount += span.count
        }
        guard result.byteCount > 0 else { return nil }
        return result
    }

    static func parseSequenceHeader(obu: Data) -> VVAv1SequenceHeader? {
        return obu.withUnsafeBytes { raw -> VVAv1SequenceHeader? in
            guard raw.count >= 3 else { return nil }
            var idx = 0
            let header = raw[idx]
            idx += 1
            guard (header & 0x83) == 2, ((header >> 3) & 0x0F) == 1 else { return nil }
            if (header & 0x04) != 0 {
                guard idx < raw.count, raw[idx] & 7 == 0 else { return nil }
                idx += 1
            }
            guard let length = readLeb128(raw, from: &idx, end: raw.count),
                  length > 0, idx + length == raw.count else { return nil }
            var bits = BitReader(raw, start: idx, end: raw.count)
            guard let seqProfile = bits.read(3), seqProfile <= 2,
                  let still = bits.readFlag(), let reducedStill = bits.readFlag(),
                  !reducedStill || still else { return nil }

            var levelIdx0: UInt8 = 0
            var tier0: UInt8 = 0
            if reducedStill {
                guard let lvl = bits.read(5) else { return nil }
                levelIdx0 = UInt8(lvl)
            } else {
                var decoderModelPresent = false
                var bufferDelayLen = 0
                guard let timingPresent = bits.readFlag() else { return nil }
                if timingPresent {
                    guard bits.skip(64), let equalInterval = bits.readFlag() else { return nil }
                    if equalInterval { guard bits.skipUvlc() else { return nil } }
                    guard let dm = bits.readFlag() else { return nil }
                    decoderModelPresent = dm
                    if decoderModelPresent {
                        guard let bdl = bits.read(5), bits.skip(32 + 5 + 5) else { return nil }
                        bufferDelayLen = Int(bdl) + 1
                    }
                }
                guard let initialDelayPresent = bits.readFlag(),
                      let opCntMinus1 = bits.read(5) else { return nil }
                for op in 0...Int(opCntMinus1) {
                    guard bits.skip(12), let lvl = bits.read(5) else { return nil }
                    var tier: UInt8 = 0
                    if lvl > 7 {
                        guard let t = bits.read(1) else { return nil }
                        tier = UInt8(t)
                    }
                    if op == 0 {
                        levelIdx0 = UInt8(lvl)
                        tier0 = tier
                    }
                    if decoderModelPresent {
                        guard let present = bits.readFlag() else { return nil }
                        if present { guard bits.skip(bufferDelayLen * 2 + 1) else { return nil } }
                    }
                    if initialDelayPresent {
                        guard let present = bits.readFlag() else { return nil }
                        if present { guard bits.skip(4) else { return nil } }
                    }
                }
            }

            guard let wBitsMinus1 = bits.read(4),
                  let hBitsMinus1 = bits.read(4),
                  let maxWMinus1 = bits.read(Int(wBitsMinus1) + 1),
                  let maxHMinus1 = bits.read(Int(hBitsMinus1) + 1) else { return nil }
            let width = Int32(maxWMinus1) + 1
            let height = Int32(maxHMinus1) + 1
            guard width >= 16, height >= 16 else { return nil }

            if !reducedStill {
                guard let frameIdPresent = bits.readFlag() else { return nil }
                if frameIdPresent { guard bits.skip(4 + 3) else { return nil } }
            }
            // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
            guard bits.skip(3) else { return nil }

            if !reducedStill {
                // interintra, masked, warped, dual_filter
                guard bits.skip(4), let orderHint = bits.readFlag() else { return nil }
                if orderHint { guard bits.skip(2) else { return nil } }
                guard let chooseScreen = bits.readFlag() else { return nil }
                let screenTools: UInt32
                if chooseScreen {
                    screenTools = 2
                } else {
                    guard let forced = bits.read(1) else { return nil }
                    screenTools = forced
                }
                if screenTools > 0 {
                    guard let chooseIntMv = bits.readFlag() else { return nil }
                    if !chooseIntMv { guard bits.skip(1) else { return nil } }
                }
                if orderHint { guard bits.skip(3) else { return nil } }
            }
            // These flags are present even with reduced_still_picture_header.
            guard bits.skip(3) else { return nil } // enable_superres, enable_cdef, enable_restoration

            // color_config() (§5.5.2)
            guard let highBitdepth = bits.readFlag() else { return nil }
            var twelveBit = false
            if seqProfile == 2 && highBitdepth {
                guard let tb = bits.readFlag() else { return nil }
                twelveBit = tb
            }
            var monochrome = false
            if seqProfile != 1 {
                guard let mono = bits.readFlag() else { return nil }
                monochrome = mono
            }
            var primaries: UInt8 = 2
            var transfer: UInt8 = 2
            var matrix: UInt8 = 2
            guard let colorDescPresent = bits.readFlag() else { return nil }
            if colorDescPresent {
                guard let cp = bits.read(8), let tc = bits.read(8), let mc = bits.read(8) else { return nil }
                primaries = UInt8(cp)
                transfer = UInt8(tc)
                matrix = UInt8(mc)
            }

            var fullRange = false
            var subX: UInt8 = 0
            var subY: UInt8 = 0
            var chromaPos: UInt8 = 0
            if monochrome {
                guard let fr = bits.readFlag() else { return nil }
                fullRange = fr
                subX = 1
                subY = 1
            } else if primaries == 1 && transfer == 13 && matrix == 0 {
                fullRange = true
                subX = 0
                subY = 0
            } else {
                guard let fr = bits.readFlag() else { return nil }
                fullRange = fr
                if seqProfile == 0 {
                    subX = 1
                    subY = 1
                } else if seqProfile == 1 {
                    subX = 0
                    subY = 0
                } else {
                    if twelveBit {
                        guard let sx = bits.read(1) else { return nil }
                        subX = UInt8(sx)
                        if subX == 1 {
                            guard let sy = bits.read(1) else { return nil }
                            subY = UInt8(sy)
                        }
                    } else {
                        subX = 1
                        subY = 0
                    }
                }
                if subX == 1 && subY == 1 {
                    guard let csp = bits.read(2) else { return nil }
                    chromaPos = UInt8(csp)
                }
            }

            if !monochrome && !bits.skip(1) { return nil } // separate_uv_delta_q
            guard bits.skip(1), bits.readFlag() == true else { return nil } // film grain flag, trailing one
            while bits.remainingBits > 0 {
                guard bits.readFlag() == false else { return nil }
            }
            return VVAv1SequenceHeader(
                profile: UInt8(seqProfile), levelIdx0: levelIdx0, tier0: tier0,
                width: width, height: height, highBitdepth: highBitdepth, twelveBit: twelveBit,
                monochrome: monochrome, subsamplingX: subX, subsamplingY: subY,
                chromaSamplePosition: chromaPos, colorPrimaries: primaries,
                transferCharacteristics: transfer, matrixCoefficients: matrix,
                fullRange: fullRange, rawObu: obu
            )
        }
    }

    private struct BitReader {
        let buffer: UnsafeRawBufferPointer
        let start: Int
        let end: Int
        var bitOffset = 0

        init(_ buffer: UnsafeRawBufferPointer, start: Int, end: Int) {
            self.buffer = buffer
            self.start = start
            self.end = end
        }

        var remainingBits: Int { (end - start) * 8 - bitOffset }

        mutating func readFlag() -> Bool? {
            guard let v = read(1) else { return nil }
            return v != 0
        }

        mutating func read(_ count: Int) -> UInt32? {
            guard count >= 0, count <= 32, remainingBits >= count else { return nil }
            var value: UInt32 = 0
            for _ in 0..<count {
                let byteIdx = start + (bitOffset >> 3)
                let bitIdx = 7 - (bitOffset & 7)
                value = (value << 1) | UInt32((buffer[byteIdx] >> bitIdx) & 1)
                bitOffset += 1
            }
            return value
        }

        mutating func skip(_ count: Int) -> Bool {
            guard count >= 0, remainingBits >= count else { return false }
            bitOffset += count
            return true
        }

        mutating func skipUvlc() -> Bool {
            var leadingZeros = 0
            while true {
                guard let bit = read(1) else { return false }
                if bit != 0 { break }
                leadingZeros += 1
                if leadingZeros > 32 { return false }
            }
            if leadingZeros >= 32 { return true }
            return skip(leadingZeros)
        }
    }
}
