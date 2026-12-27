import Foundation

/// Binary parser for VSP/1 VDP1 desktop patches (`BGRA` dirty rects + move-rect blits),
/// bit-exact with `desktop/stage-worker/src/desktop_update.h`.
struct VVDesktopPatch {
    static let maxPatchBytes = 65_536
    static let headerBytes = 12
    static let maxMoveBytes = 256 * 1024 - headerBytes
    static let maxBufferBytes = headerBytes + maxMoveBytes
    static let maxRects = 16
    static let maxMoves = 8

    struct Rect: Equatable {
        let width: Int
        let height: Int
        let left: UInt16
        let top: UInt16
        let right: UInt16
        let bottom: UInt16
        let pixelOffset: Int
        let byteCount: Int
    }

    struct Move: Equatable {
        let srcLeft: UInt16
        let srcTop: UInt16
        let srcRight: UInt16
        let srcBottom: UInt16
        let dstLeft: UInt16
        let dstTop: UInt16
        let dstRight: UInt16
        let dstBottom: UInt16
    }

    let rects: [Rect]
    let moves: [Move]
    let detail: Bool
    let payload: Data

    static func parse(_ bytes: UnsafeRawBufferPointer) -> VVDesktopPatch? {
        guard bytes.count >= 16, bytes.count <= maxBufferBytes else { return nil }
        var offset = 0
        func readU16() -> UInt16? {
            guard offset + 2 <= bytes.count else { return nil }
            let value = UInt16(bytes[offset]) | (UInt16(bytes[offset + 1]) << 8)
            offset += 2
            return value
        }
        func readWords(_ count: Int) -> [UInt16]? {
            var out: [UInt16] = []
            out.reserveCapacity(count)
            for _ in 0..<count {
                guard let w = readU16() else { return nil }
                out.append(w)
            }
            return out
        }

        guard let header = readWords(6) else { return nil }
        var rawRects: [[UInt16]] = []
        var moves: [Move] = []
        var detail = false

        if header[0] != 0 {
            rawRects.append(header)
        } else {
            let rectCount = Int(header[1])
            let moveCount = Int(header[2])
            guard rectCount <= maxRects, moveCount <= maxMoves, rectCount + moveCount > 0,
                  header[3] <= 1 else { return nil }
            detail = header[3] == 1
            let declaredBody = Int(UInt32(header[4]) | (UInt32(header[5]) << 16))
            guard declaredBody == bytes.count - offset else { return nil }
            rawRects.reserveCapacity(rectCount)
            for _ in 0..<rectCount {
                guard let rect = readWords(6) else { return nil }
                rawRects.append(rect)
            }
            moves.reserveCapacity(moveCount)
            for _ in 0..<moveCount {
                guard let v = readWords(8) else { return nil }
                for k in 0..<2 {
                    let src = Int(v[2 + k]) - Int(v[k])
                    let dst = Int(v[6 + k]) - Int(v[4 + k])
                    guard src > 0, dst > 0, abs(src - dst) <= 1 else { return nil }
                }
                moves.append(Move(
                    srcLeft: v[0], srcTop: v[1], srcRight: v[2], srcBottom: v[3],
                    dstLeft: v[4], dstTop: v[5], dstRight: v[6], dstBottom: v[7]
                ))
            }
        }

        let limit = moves.isEmpty ? maxPatchBytes : maxMoveBytes
        guard !(detail && !moves.isEmpty), bytes.count <= headerBytes + limit else { return nil }

        var rects: [Rect] = []
        rects.reserveCapacity(rawRects.count)
        var pixelTotal = 0
        for r in rawRects {
            let w = Int(r[0]), h = Int(r[1])
            guard w > 0, h > 0, w <= 4096, h <= 4096, r[2] < r[4], r[3] < r[5] else { return nil }
            let byteCount = 4 * w * h
            guard pixelTotal + byteCount <= limit else { return nil }
            rects.append(Rect(
                width: w, height: h, left: r[2], top: r[3], right: r[4], bottom: r[5],
                pixelOffset: pixelTotal, byteCount: byteCount
            ))
            pixelTotal += byteCount
        }
        guard pixelTotal == bytes.count - offset else { return nil }
        let payload = Data(bytes[offset..<bytes.count])
        return VVDesktopPatch(rects: rects, moves: moves, detail: detail, payload: payload)
    }

    static func parse(_ data: Data) -> VVDesktopPatch? {
        data.withUnsafeBytes { parse($0) }
    }
}
