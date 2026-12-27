import CoreGraphics
import Foundation

/// The last persisted viewport and the live gesture are separate. Repeated SwiftUI
/// updates from stream metrics must not rewind a pinch that's still in progress.
struct VVViewportEditor {
    private(set) var saved = VVViewport()
    private(set) var state = VVViewport()
    private var contacts: [ObjectIdentifier: CGPoint] = [:]

    mutating func load(_ value: VVViewport) {
        saved = value
        cancel()
    }

    mutating func cancel() {
        contacts.removeAll(keepingCapacity: true)
        state = saved
    }

    private var focus: (point: CGPoint, span: CGFloat)? {
        var points = contacts.values.makeIterator()
        guard let a = points.next() else { return nil }
        guard let b = points.next() else { return (a, 0) }
        return (CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2), hypot(a.x - b.x, a.y - b.y))
    }

    /// One finger pans. With two, keep the same desktop pixel under the moving
    /// midpoint. Changing the touch count establishes a new baseline without a jump.
    mutating func handle(_ phase: VVSurfacePhase, changes: [ObjectIdentifier: CGPoint],
                         frame: CGSize, bounds: CGRect, stretch: Bool) -> VVViewport? {
        if phase == .cancel {
            cancel()
            return nil
        }
        if phase == .down {
            for (id, point) in changes where contacts.count < 2 && point.x.isFinite && point.y.isFinite {
                contacts[id] = point
            }
            return nil
        }
        guard let before = focus else { return nil }
        for (id, point) in changes where contacts[id] != nil && point.x.isFinite && point.y.isFinite {
            contacts[id] = point
        }
        if let after = focus, before != after {
            let old = state.rect(frame: frame, bounds: bounds, stretch: stretch)
            if !old.isEmpty {
                let factor = before.span >= 1 && after.span >= 1 ? after.span / before.span : 1
                let zoom = VVViewport(zoom: state.zoom * factor).zoom
                let ratio = zoom / state.zoom
                func center(_ position: CGFloat, _ target: CGFloat, _ origin: CGFloat,
                            _ extent: CGFloat, _ middle: CGFloat, _ available: CGFloat) -> CGFloat {
                    let scaled = extent * ratio
                    guard scaled > available else { return 0.5 }
                    let edge = available / (2 * scaled)
                    let value = (position - origin) / extent + (middle - target) / scaled
                    return min(1 - edge, max(edge, value))
                }
                let x = center(before.point.x, after.point.x, old.minX, old.width, bounds.midX, bounds.width)
                let y = center(before.point.y, after.point.y, old.minY, old.height, bounds.midY, bounds.height)
                state = VVViewport(zoom: zoom, center: CGPoint(x: x, y: y))
            }
        }
        guard phase == .up else { return nil }
        for id in changes.keys { contacts.removeValue(forKey: id) }
        guard contacts.isEmpty, state != saved else { return nil }
        saved = state
        return state
    }
}
