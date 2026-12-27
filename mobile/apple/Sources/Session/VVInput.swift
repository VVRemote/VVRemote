import Foundation

/// IME may wait on a stream write. Keep it away from pointer events and teardown.
final class VVInput {
    private let client: UInt64
    private let queue = DispatchQueue(label: "vv.ipad.input", qos: .userInteractive)
    private let imeQueue = DispatchQueue(label: "vv.ipad.ime", qos: .userInitiated)
    private let lock = NSLock()
    private var closing = false
    private var closed: Bool { lock.withLock { closing } }
    private var point = VVPointer()
    private var relAccumX: Int32 = 0
    private var relAccumY: Int32 = 0
    private var keys = Set<UInt16>()
    private var pointerSeq: UInt32 = 0
    private var touchSeq: UInt32 = 0
    private var syncSeq: UInt32 = 0
    private var gamepadSeq: [UInt32] = [0, 0, 0, 0]

    init(client: UInt64) { self.client = client }

    private func sendKeyOrPointer(vk: UInt16 = 0, down: Bool = false) {
        pointerSeq &+= 1
        vv_pointer(client, pointerSeq, point, vk, down ? 1 : 0)
    }

    func pointer(x: Double, y: Double, buttons: UInt32, wheel: Int, horizontal: Int) {
        guard x.isFinite, y.isFinite else { return }
        queue.async { [self] in
            guard !closed else { return }
            point.absolute = 1
            point.x = Int32((min(1, max(0, x)) * 65535).rounded())
            point.y = Int32((min(1, max(0, y)) * 65535).rounded())
            point.buttons = buttons
            point.vertical &+= Int16(truncatingIfNeeded: wheel)
            point.horizontal &+= Int16(truncatingIfNeeded: horizontal)
            sendKeyOrPointer()
        }
    }

    func relativePointer(dx: Int32, dy: Int32, buttons: UInt32, wheel: Int = 0, horizontal: Int = 0) {
        queue.async { [self] in
            guard !closed else { return }
            relAccumX &+= dx
            relAccumY &+= dy
            point.absolute = 0
            point.x = relAccumX
            point.y = relAccumY
            point.buttons = buttons
            point.vertical &+= Int16(truncatingIfNeeded: wheel)
            point.horizontal &+= Int16(truncatingIfNeeded: horizontal)
            sendKeyOrPointer()
        }
    }

    func key(_ vk: UInt16, down: Bool) {
        guard vk & 255 != 0 else { return }
        queue.async { [self] in
            guard !closed else { return }
            if down {
                guard keys.insert(vk).inserted else { return }
            } else {
                guard keys.remove(vk) != nil else { return }
            }
            sendKeyOrPointer(vk: vk, down: down)
        }
    }

    // Emit a complete click/chord in one queue turn. A key held on the
    // physical keyboard is neither replayed nor released by the virtual deck.
    func tapKeys(_ chord: [UInt16]) {
        queue.async { [self] in
            guard !closed else { return }
            let owned = Self.ownedKeys(chord, held: keys)
            for vk in owned { sendKeyOrPointer(vk: vk, down: true) }
            for vk in owned.reversed() { sendKeyOrPointer(vk: vk, down: false) }
        }
    }

    static func ownedKeys(_ chord: [UInt16], held: Set<UInt16>) -> [UInt16] {
        var seen = held
        return chord.filter { $0 & 255 != 0 && seen.insert($0).inserted }
    }

    func text(_ text: String) {
        guard !text.isEmpty, !text.utf8.contains(0) else { return }
        imeQueue.async { [self] in if !closed { vv_text(client, text) } }
    }

    func touch(id: UInt32, phase: UInt32, x: Double, y: Double) {
        guard x.isFinite, y.isFinite else { return }
        queue.async { [self] in
            guard !closed else { return }
            touchSeq &+= 1
            vv_touch(client, touchSeq, id, phase, Float(min(1, max(0, x))), Float(min(1, max(0, y))))
        }
    }

    func touchContacts(_ contacts: [VVTouchPoint], timestampUs: UInt64) {
        guard !contacts.isEmpty else { return }
        queue.async { [self] in
            guard !closed else { return }
            touchSeq &+= 1
            _ = contacts.withUnsafeBufferPointer { buf in
                vv_touch_contacts(client, touchSeq, timestampUs, buf.baseAddress, buf.count)
            }
        }
    }

    func gamepad(slot: UInt8, buttons: UInt32, lt: UInt8, rt: UInt8,
                 lx: Int16, ly: Int16, rx: Int16, ry: Int16) {
        guard slot < 4 else { return }
        queue.async { [self] in
            guard !closed else { return }
            let idx = Int(slot)
            gamepadSeq[idx] &+= 1
            _ = vv_gamepad(client, slot, gamepadSeq[idx], buttons, lt, rt, lx, ly, rx, ry)
        }
    }

    func sendMicVm(seq: UInt16, speech: Bool, hwAec: Bool, packet: [UInt8],
                   authorized: @escaping () -> Bool, revoked: @escaping () -> Void) {
        guard packet.count == 164 else { return }
        queue.async { [self] in
            guard !closed, authorized() else { return }
            let result = packet.withUnsafeBufferPointer { buf in
                vv_send_mic_vm(client, seq, speech ? 1 : 0, hwAec ? 1 : 0, buf.baseAddress, buf.count)
            }
            if result != 0 && vv_mic_active(client) != 1 { revoked() }
        }
    }

    private func releaseAll() {
        point.buttons = 0
        for vk in keys { sendKeyOrPointer(vk: vk) }
        keys.removeAll()
        sendKeyOrPointer()
        syncSeq &+= 1
        vv_release_keys(client, syncSeq)
        touchSeq &+= 1
        vv_touch(client, touchSeq, 0, 8, 0, 0)
        for slot: UInt8 in 0..<4 where gamepadSeq[Int(slot)] > 0 {
            gamepadSeq[Int(slot)] &+= 1
            _ = vv_gamepad(client, slot, gamepadSeq[Int(slot)], 0, 0, 0, 0, 0, 0, 0)
        }
    }

    func reset() {
        queue.async { [self] in if !closed { releaseAll() } }
    }

    func finish(abrupt: Bool, completion: (() -> Void)? = nil) {
        guard lock.withLock({ () -> Bool in
            guard !closing else { return false }
            closing = true
            return true
        }) else { completion?(); return }
        queue.async { [self] in
            if abrupt {
                vv_drop_abrupt(client)
            } else {
                releaseAll()
                vv_close(client)
            }
            completion?()
        }
    }
}
