import Foundation

/// Geometry is expressed in coded canvas pixel edges, without hardware padding.
struct VVDesktopLayout {
    let width: Int
    let height: Int
    let flags: UInt32
    let fpsX100: Int
    let deadline: VVDesktopDeadline

    init(plan: UInt64, fpsX100: Int, started: UInt64 = DispatchTime.now().uptimeNanoseconds) {
        width = Int((plan >> 16) & 0xffff)
        height = Int((plan >> 32) & 0xffff)
        flags = UInt32(plan & 0xff)
        self.fpsX100 = fpsX100
        deadline = VVDesktopDeadline(fpsX100: fpsX100, start: started)
    }

    var centered: Bool { flags & 0x80 != 0 }
    var codedWidth: Int { centered ? Self.coded(width) : width }
    var codedHeight: Int { centered ? Self.coded(height) : height }
    var valid: Bool {
        (1...8192).contains(width) && (1...8192).contains(height) && fpsX100 > 0 &&
        (!centered || (flags & 0x68 == 0 && (width | height) & 1 == 0 &&
                       max(width, height) >= 1280 && min(width, height) >= 720))
    }

    static func coded(_ n: Int) -> Int { n - 4 * ((3 * n + 20) / 40) }

    // Invert the host's cubic once per axis/size, at logical pixel centers.
    // The central interval retains its exact 1:1 sample spacing.
    static func inverse(_ n: Int) -> [Float] {
        let length = coded(n)
        let margin = Double(n - length)
        return (0..<n).map { i in
            let x = Double(i) + 0.5
            let d = min(x, Double(n) - x)
            if d >= margin { return Float(x - margin * 0.5) }
            let target = d / margin
            var u = target
            for _ in 0..<5 {
                u -= (u * (1.25 - 0.25 * u * u) - target) / (1.25 - 0.75 * u * u)
            }
            let edge = 0.5 * margin * u
            return Float(x < margin ? edge : Double(length) - edge)
        }
    }
}

struct VVDesktopDeadline {
    let start: UInt64
    let limit: UInt64

    init(fpsX100: Int, start: UInt64 = DispatchTime.now().uptimeNanoseconds) {
        self.start = start
        // Never round a host's 59.94 / 119.88 Hz to an integer before admission.
        limit = UInt64(80_000_000 / max(fpsX100, 1)) * 1_000
    }

    func admits(_ now: UInt64 = DispatchTime.now().uptimeNanoseconds) -> Bool {
        now >= start && now - start <= limit
    }
}

/// Identity travels with the asynchronous completion, even when a new epoch
/// reuses the same wire frame number and the same receipt sequence.
struct VVDesktopBase {
    struct Receipt: Equatable {
        fileprivate let revision: UInt64
        let frame: UInt32
        let serial: UInt32
    }

    private(set) var frame: UInt32?
    private var revision: UInt64 = 0
    private var expected: Receipt?

    mutating func replace(with next: UInt32? = nil) {
        revision &+= 1
        frame = next
        expected = nil
    }

    mutating func expect(serial: UInt32) -> Receipt? {
        expected = nil
        guard let frame, frame != 0, serial != 0 else { return nil }
        expected = Receipt(revision: revision, frame: frame, serial: serial)
        return expected
    }

    mutating func consume(_ receipt: Receipt) -> Bool {
        guard expected == receipt else { return false }
        expected = nil
        return true
    }
}

/// The Rust inbox validates the QUIC message and exposes exactly one decompressed
/// VDP1 update. Check all descriptor offsets again before exposing pixels to Metal.
struct VVDesktopPatch {
    static let capacity = 256 * 1024
    struct Region {
        let bounds: SIMD4<Float>
        let width: Int
        let height: Int
        let offset: Int
    }
    struct Move {
        let source: SIMD4<Float>
        let destination: SIMD4<Float>
    }

    let regions: [Region]
    let moves: [Move]
    let bytes: Data
    let base: UInt32
    let serial: UInt32
    let deadline: VVDesktopDeadline

    static func isNewer(_ serial: UInt32, than previous: UInt32) -> Bool {
        Int32(bitPattern: serial &- previous) > 0
    }

    init?(_ data: UnsafeRawBufferPointer, base: UInt32, serial: UInt32, layout: VVDesktopLayout,
          started: UInt64 = DispatchTime.now().uptimeNanoseconds) {
        guard layout.valid, !layout.centered, (12...Self.capacity).contains(data.count),
              data.count % 4 == 0, serial == 0 || layout.flags & 64 != 0 else { return nil }
        func word(_ i: Int) -> Int { Int(data[i]) | Int(data[i + 1]) << 8 }
        func bounds(_ i: Int) -> SIMD4<Float>? {
            let l = word(i), t = word(i + 2), r = word(i + 4), b = word(i + 6)
            guard r > l, b > t else { return nil }
            func scaled(_ value: Int, _ n: Int) -> Float {
                Float((value * n + 32767) / 65535) / Float(n)
            }
            let box = SIMD4(scaled(l, layout.width), scaled(t, layout.height),
                            scaled(r, layout.width), scaled(b, layout.height))
            return box.x < box.z && box.y < box.w ? box : nil
        }

        let batch = word(0) == 0
        let rectangles = batch ? word(2) : 1
        let copies = batch ? word(4) : 0
        let purpose = batch ? word(6) : 0
        let descriptorEnd = batch ? 12 + 12 * rectangles + 16 * copies : 12
        guard rectangles <= 16, copies <= 8, rectangles + copies > 0,
              descriptorEnd <= data.count, purpose <= 1,
              copies > 0 || data.count <= 12 + 65536 else { return nil }
        if batch {
            guard word(8) | (word(10) << 16) == data.count - 12,
                  (rectangles <= 1 && (copies > 0 || purpose == 1)) || layout.flags & 8 != 0,
                  copies == 0 || (layout.flags & 32 != 0 && purpose == 0),
                  purpose == 0 || layout.flags & 64 != 0 else { return nil }
        }

        var records = [Region]()
        var offset = descriptorEnd
        for index in 0..<rectangles {
            let i = batch ? 12 + 12 * index : 0
            let width = word(i), height = word(i + 2)
            let size = width * height * 4
            guard (1...4096).contains(width), (1...4096).contains(height),
                  size <= data.count - offset, let box = bounds(i + 4) else { return nil }
            records.append(Region(bounds: box, width: width, height: height, offset: offset))
            offset += size
        }
        guard offset == data.count else { return nil }

        var shifts = [Move]()
        for index in 0..<copies {
            let i = 12 + 12 * rectangles + 16 * index
            guard let src = bounds(i), let dst = bounds(i + 8),
                  abs(word(i + 4) - word(i) - word(i + 12) + word(i + 8)) <= 1,
                  abs(word(i + 6) - word(i + 2) - word(i + 14) + word(i + 10)) <= 1 else { return nil }
            for move in shifts {
                let box = move.destination
                if dst.x < box.z && dst.z > box.x && dst.y < box.w && dst.w > box.y { return nil }
            }
            shifts.append(Move(source: src, destination: dst))
        }
        self.regions = records
        self.moves = shifts
        self.base = base
        self.serial = serial
        self.deadline = VVDesktopDeadline(fpsX100: layout.fpsX100, start: started)
        // The receive scratch is reused immediately, including while VT is still decoding the base.
        bytes = Data(data)
    }
}
