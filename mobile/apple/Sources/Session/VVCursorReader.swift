import CoreGraphics
import Foundation

/// Event-driven cursor reader that blocks on `vv_wait_cursor` while local cursor
/// rendering is enabled and parks on a semaphore when disabled.
final class VVCursorReader {
    private let client: UInt64
    private let wake = DispatchSemaphore(value: 0)
    private let state = NSLock()
    private var enabled: Bool
    private let cache = VVCursorShapeCache()
    private var cursorX: CGFloat?
    private var cursorY: CGFloat?

    init(client: UInt64, enabled: Bool) {
        self.client = client
        self.enabled = enabled
    }

    func setEnabled(_ value: Bool) {
        let shouldWake = state.withLock { () -> Bool in
            let changed = enabled != value
            enabled = value
            return changed && value
        }
        if shouldWake { wake.signal() }
    }

    func stop() {
        wake.signal()
    }

    func run(isActive: () -> Bool, onCursor: (VVCursorUpdate) -> Void) {
        let rgbaCap = 256 * 256 * 4
        let rgba = UnsafeMutablePointer<UInt8>.allocate(capacity: rgbaCap)
        defer { rgba.deallocate() }
        while isActive() {
            guard state.withLock({ enabled }) else {
                wake.wait()
                continue
            }
            let drained = drain(rgba: rgba, capacity: rgbaCap, isActive: isActive, onCursor: onCursor)
            guard isActive() else { break }
            if drained && state.withLock({ enabled }) {
                if vv_wait_cursor(client, 250) < 0 { return }
            }
        }
    }

    private func drain(rgba: UnsafeMutablePointer<UInt8>, capacity: Int,
                       isActive: () -> Bool, onCursor: (VVCursorUpdate) -> Void) -> Bool {
        var meta = VVCursorPacket()
        var latestUpdate: VVCursorUpdate?
        var drained = false
        for _ in 0..<32 {
            guard isActive(), state.withLock({ enabled }) else { return false }
            let bytes = vv_take_cursor(client, &meta, rgba, capacity)
            if bytes < 0 {
                drained = true
                break
            }
            if (0...65535).contains(meta.x16) { cursorX = CGFloat(meta.x16) / 65535 }
            if (0...65535).contains(meta.y16) { cursorY = CGFloat(meta.y16) / 65535 }
            let width = Int(meta.width), height = Int(meta.height)
            var cached: VVCursorCachedShape?
            if meta.kind == 11 {
                if bytes > 0, bytes <= capacity {
                    cached = cache.record(hash: meta.shape_hash, width: width, height: height,
                                          straightRGBA: UnsafeBufferPointer(start: rgba, count: bytes))
                } else if bytes == 0 {
                    cached = cache.lookup(hash: meta.shape_hash, width: width, height: height)
                }
            }
            latestUpdate = VVCursorUpdate(
                kind: meta.kind, visible: meta.visible != 0 && meta.kind != 10,
                normalizedX: cursorX, normalizedY: cursorY,
                hotX: CGFloat(meta.hot_x), hotY: CGFloat(meta.hot_y),
                width: CGFloat(cached?.width ?? max(16, width)),
                height: CGFloat(cached?.height ?? max(16, height)),
                shapeHash: meta.shape_hash, image: cached?.image
            )
        }
        if isActive(), state.withLock({ enabled }), let latestUpdate { onCursor(latestUpdate) }
        return drained
    }
}
