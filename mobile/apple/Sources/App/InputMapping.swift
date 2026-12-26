import CoreGraphics

enum InputMapping {
    static func viewport(frame: CGSize, in bounds: CGRect) -> CGRect {
        guard frame.width > 0, frame.height > 0, bounds.width > 0, bounds.height > 0 else { return .zero }
        let scale = min(bounds.width / frame.width, bounds.height / frame.height)
        let width = frame.width * scale
        let height = frame.height * scale
        return CGRect(x: bounds.midX - width / 2, y: bounds.midY - height / 2, width: width, height: height)
    }

    // Reject new contacts on the letterbox. Clamp existing contacts so releases always reach the host.
    static func project(_ point: CGPoint, in rect: CGRect, held: Bool) -> CGPoint? {
        guard !rect.isEmpty, point.x.isFinite, point.y.isFinite else { return nil }
        let x = (point.x - rect.minX) / rect.width
        let y = (point.y - rect.minY) / rect.height
        guard held || ((0...1).contains(x) && (0...1).contains(y)) else { return nil }
        return CGPoint(x: min(1, max(0, x)), y: min(1, max(0, y)))
    }

    static func moved(_ cursor: CGPoint, by delta: CGPoint, in rect: CGRect) -> CGPoint {
        guard !rect.isEmpty, delta.x.isFinite, delta.y.isFinite else { return cursor }
        let x = cursor.x + delta.x * 1.35 / rect.width
        let y = cursor.y + delta.y * 1.35 / rect.height
        return CGPoint(x: min(1, max(0, x)), y: min(1, max(0, y)))
    }

    // USB HID keyboard usage to the same VK + E0/E1 representation used by the SDL player.
    static func key(_ usage: Int) -> UInt16? {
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
