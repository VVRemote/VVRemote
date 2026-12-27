import CoreGraphics
import Foundation

enum InputMapping {
    static let experimentBits: [UInt32] = [1, 2, 4, 8, 32, 64, 128]
    static let experimentKeys: [(bit: UInt32, titleKey: String)] = [
        (1, "exp.parallelDamage"),
        (2, "exp.frameReuse"),
        (4, "exp.fusedColor"),
        (8, "exp.multiRect"),
        (32, "exp.moveRect"),
        (64, "exp.detailRefine"),
        (128, "exp.fixedCenter")
    ]

    static func viewport(frame: CGSize, in bounds: CGRect, stretch: Bool = false) -> CGRect {
        guard frame.width.isFinite, frame.height.isFinite,
              bounds.width.isFinite, bounds.height.isFinite,
              bounds.minX.isFinite, bounds.minY.isFinite,
              frame.width > 0, frame.height > 0, bounds.width > 0, bounds.height > 0 else { return .zero }
        if stretch { return bounds }
        let scale = min(bounds.width / frame.width, bounds.height / frame.height)
        let width = frame.width * scale
        let height = frame.height * scale
        return CGRect(x: bounds.midX - width / 2, y: bounds.midY - height / 2, width: width, height: height)
    }

    // Reject new contacts on the letterbox. Clamp existing contacts so releases always reach the host.
    static func project(_ point: CGPoint, in rect: CGRect, held: Bool) -> CGPoint? {
        guard !rect.isEmpty, rect.width.isFinite, rect.height.isFinite,
              rect.minX.isFinite, rect.minY.isFinite, point.x.isFinite, point.y.isFinite else { return nil }
        let x = (point.x - rect.minX) / rect.width
        let y = (point.y - rect.minY) / rect.height
        guard held || ((0...1).contains(x) && (0...1).contains(y)) else { return nil }
        return CGPoint(x: min(1, max(0, x)), y: min(1, max(0, y)))
    }

    static func moved(_ cursor: CGPoint, by delta: CGPoint, in rect: CGRect) -> CGPoint {
        moved(cursor, by: delta, in: rect, sensitivity: 1.35, accelerate: false, speedPtsPerSec: 0)
    }

    static func moved(_ cursor: CGPoint, by delta: CGPoint, in rect: CGRect,
                      sensitivity: CGFloat, accelerate: Bool, speedPtsPerSec: CGFloat) -> CGPoint {
        guard !rect.isEmpty, delta.x.isFinite, delta.y.isFinite else { return cursor }
        let baseGain = sensitivity.isFinite ? max(0.3, min(4.0, sensitivity)) : 1.35
        var gain = baseGain
        if accelerate, speedPtsPerSec.isFinite, speedPtsPerSec > 180 {
            let boost = min(2.2, 1.0 + (speedPtsPerSec - 180) / 900.0)
            gain *= boost
        }
        let x = cursor.x + delta.x * gain / rect.width
        let y = cursor.y + delta.y * gain / rect.height
        return CGPoint(x: min(1, max(0, x)), y: min(1, max(0, y)))
    }

    /// Converts Apple Pencil altitude (0 = flat, pi/2 = perpendicular) and azimuth radians
    /// into W3C / Windows Ink X/Y plane tilt degrees (-90...90).
    static func pencilTiltDegrees(altitude: CGFloat, azimuth: CGFloat) -> (tiltX: Int32, tiltY: Int32) {
        guard altitude.isFinite, azimuth.isFinite, altitude > 0 else { return (0, 0) }
        if altitude >= (.pi / 2 - 1e-4) { return (0, 0) }
        let tanAlt = tan(max(0.02, altitude))
        let tx = atan(cos(azimuth) / tanAlt) * 180.0 / .pi
        let ty = atan(sin(azimuth) / tanAlt) * 180.0 / .pi
        let clampedX = Int32(min(90, max(-90, tx.rounded())))
        let clampedY = Int32(min(90, max(-90, ty.rounded())))
        return (clampedX, clampedY)
    }

    /// Computes parent path across Windows drive/UNC paths (`C:\Users\Alice`, `\\nas\share\dir`) and POSIX (`/Users/alice`).
    static func remoteParentPath(_ raw: String) -> String {
        let trimmed = raw
        guard !trimmed.isEmpty else { return "" }
        if !trimmed.hasPrefix("/") && (trimmed.contains("\\") || trimmed.dropFirst().first == ":") {
            var win = trimmed.replacingOccurrences(of: "/", with: "\\")
            if win.hasPrefix("\\\\") {
                let parts = win.dropFirst(2).split(separator: "\\", omittingEmptySubsequences: true)
                // `\\server\share` is a UNC root; navigating above it returns to the roots overview ("").
                guard parts.count > 2 else { return "" }
                return "\\\\" + parts.dropLast().joined(separator: "\\")
            }
            while win.count > 3 && win.hasSuffix("\\") { win.removeLast() }
            if win.count <= 3 && win.dropFirst().hasPrefix(":") { return "" }
            guard let slash = win.lastIndex(of: "\\") else { return "" }
            let prefix = String(win[..<slash])
            if prefix.count == 2 && prefix.last == ":" { return prefix + "\\" }
            return prefix
        } else {
            var posix = trimmed
            while posix.count > 1 && posix.hasSuffix("/") { posix.removeLast() }
            if posix == "/" { return "" }
            guard let slash = posix.lastIndex(of: "/") else { return "" }
            return slash == posix.startIndex ? "/" : String(posix[..<slash])
        }
    }

    // USB HID keyboard usage to the same VK + E0/E1 representation used by the SDL player.
    static func key(_ usage: Int) -> UInt16? {
        key(usage, capsLockAsEscape: false)
    }

    static func key(_ usage: Int, capsLockAsEscape: Bool) -> UInt16? {
        if capsLockAsEscape && usage == 57 { return 0x1B }
        switch usage {
        case 4...29: return UInt16(0x41 + usage - 4)
        case 30...38: return UInt16(0x31 + usage - 30)
        case 58...69: return UInt16(0x70 + usage - 58)
        case 89...97: return UInt16(0x61 + usage - 89)
        case 104...115: return UInt16(0x7C + usage - 104)
        default: return keys[usage]
        }
    }

    private static let keys: [Int: UInt16] = [
        39: 0x30, 40: 0x0D, 41: 0x1B, 42: 0x08, 43: 0x09, 44: 0x20,
        45: 0xBD, 46: 0xBB, 47: 0xDB, 48: 0xDD, 49: 0xDC, 50: 0xDC,
        51: 0xBA, 52: 0xDE, 53: 0xC0, 54: 0xBC, 55: 0xBE, 56: 0xBF, 57: 0x14,
        70: 0x12C, 71: 0x91, 72: 0x213, 73: 0x12D, 74: 0x124, 75: 0x121, 76: 0x12E,
        77: 0x123, 78: 0x122, 79: 0x127, 80: 0x125, 81: 0x128, 82: 0x126,
        83: 0x190, 84: 0x16F, 85: 0x6A, 86: 0x6D, 87: 0x6B, 88: 0x10D,
        98: 0x60, 99: 0x6E, 100: 0xE2, 101: 0x15D,
        224: 0xA2, 225: 0xA0, 226: 0xA4, 227: 0x15B,
        228: 0x1A3, 229: 0xA1, 230: 0x1A5, 231: 0x15C
    ]
}
