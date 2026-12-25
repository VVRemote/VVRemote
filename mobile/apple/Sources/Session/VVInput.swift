import Foundation

/// The Rust touch and IME lanes can wait on a stream write. Serialize input off
/// the UI thread, and issue releases before the graceful close.
final class VVInput {
    private let client: UInt64
    private let queue = DispatchQueue(label: "vv.ipad.input", qos: .userInteractive)
    private var closed = false
    private var point = VVPointer()
    private var keys = Set<UInt16>()
    private var pointerSeq: UInt32 = 0
    private var touchSeq: UInt32 = 0
    private var syncSeq: UInt32 = 0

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

    func text(_ text: String) {
        guard !text.isEmpty, !text.utf8.contains(0) else { return }
        queue.async { [self] in if !closed { vv_text(client, text) } }
    }

    func touch(id: UInt32, phase: UInt32, x: Double, y: Double) {
        guard x.isFinite, y.isFinite else { return }
        queue.async { [self] in
            guard !closed else { return }
            touchSeq &+= 1
            vv_touch(client, touchSeq, id, phase, Float(min(1, max(0, x))), Float(min(1, max(0, y))))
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
    }

    func reset() {
        queue.async { [self] in if !closed { releaseAll() } }
    }

    func finish() {
        queue.async { [self] in
            guard !closed else { return }
            closed = true
            releaseAll()
            vv_close(client)
        }
    }
}
