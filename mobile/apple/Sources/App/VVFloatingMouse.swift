import UIKit

/// Only touches that start on a key belong to the floating controls. All
/// distances are measured in the stationary parent, even as the strip moves.
struct VVVirtualMouseGesture {
    enum Key: Int, CaseIterable {
        case move, left, middle, right
        var held: UInt32 {
            switch self {
            case .left: 1
            case .right: 2
            default: 0
            }
        }
    }
    struct Event: Equatable {
        var delta = CGPoint.zero
        var buttons: UInt32 = 0
        var wheel = 0
    }

    private(set) var owner: ObjectIdentifier?
    private(set) var key: Key?
    private var start = CGPoint.zero
    private var previous = CGPoint.zero
    private var remainder: CGFloat = 0
    private var moved = false

    mutating func begin(_ key: Key, id: ObjectIdentifier, at point: CGPoint) -> [Event] {
        guard owner == nil, point.x.isFinite, point.y.isFinite else { return [] }
        self.key = key
        owner = id
        start = point
        previous = point
        return key.held == 0 ? [] : [Event(buttons: key.held)]
    }

    mutating func cancel() -> [Event] {
        let held = key?.held ?? 0
        self = Self()
        return held == 0 ? [] : [Event()]
    }

    mutating func update(_ phase: VVSurfacePhase, id: ObjectIdentifier, at point: CGPoint) -> [Event] {
        guard id == owner, let key else { return [] }
        guard phase != .cancel, point.x.isFinite, point.y.isFinite else { return cancel() }
        var events: [Event] = []
        if moved || hypot(point.x - start.x, point.y - start.y) > 5 {
            moved = true
            let delta = CGPoint(x: point.x - previous.x, y: point.y - previous.y)
            previous = point
            if key == .middle {
                remainder -= delta.y
                let ticks = Int(max(-127, min(127, remainder / 18)))
                remainder -= CGFloat(ticks) * 18
                if ticks != 0 { events.append(Event(wheel: ticks * 120)) }
            } else if delta != .zero {
                events.append(Event(delta: delta, buttons: key.held))
            }
        }
        if phase == .up {
            if key == .middle && !moved { events += [Event(buttons: 4), Event()] }
            events += cancel()
        }
        return events
    }

    static func position(from pointer: CGPoint, delta: CGPoint, viewport: CGRect, bounds: CGRect) -> CGPoint {
        let visible = viewport.intersection(bounds)
        guard !visible.isEmpty else { return pointer }
        let x = viewport.minX + pointer.x * viewport.width + delta.x
        let y = viewport.minY + pointer.y * viewport.height + delta.y
        let screen = CGPoint(x: min(visible.maxX, max(visible.minX, x)),
                             y: min(visible.maxY, max(visible.minY, y)))
        return InputMapping.project(screen, in: viewport, held: true) ?? pointer
    }
}

/// A passive overlay. InputView keeps ownership of the UIKit touch sequence so
/// indirect pointers and Pencil events can pass directly through the strip.
final class VVFloatingMouse: UIView {
    typealias Key = VVVirtualMouseGesture.Key
    private var keys: [UILabel] = []
    private var above = false
    private var selected: Key?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        backgroundColor = UIColor(white: 0.09, alpha: 0.94)
        layer.cornerRadius = 16
        layer.cornerCurve = .continuous
        layer.borderWidth = 1
        layer.borderColor = UIColor.white.withAlphaComponent(0.22).cgColor
        let titles = [VVAppLocale.string("mouse.move"), VVAppLocale.string("mouse.left"),
                      VVAppLocale.string("mouse.middle"), VVAppLocale.string("mouse.right")]
        for key in Key.allCases {
            let label = UILabel()
            let title = titles[key.rawValue]
            label.text = key == .middle ? title + " ↕" : title
            label.accessibilityLabel = title
            if key == .middle { label.accessibilityHint = VVAppLocale.string("mouse.scroll") }
            label.textAlignment = .center
            label.numberOfLines = 2
            label.adjustsFontSizeToFitWidth = true
            label.minimumScaleFactor = 0.72
            label.font = .systemFont(ofSize: 13, weight: .semibold)
            label.textColor = key == .move ? .systemMint : .white
            label.layer.cornerRadius = 11
            label.layer.cornerCurve = .continuous
            label.clipsToBounds = true
            label.backgroundColor = UIColor.white.withAlphaComponent(0.12)
            addSubview(label)
            keys.append(label)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func select(_ key: Key?) {
        guard key != selected else { return }
        selected = key
        for (index, label) in keys.enumerated() {
            label.backgroundColor = index == key?.rawValue
                ? UIColor.systemTeal.withAlphaComponent(0.55) : UIColor.white.withAlphaComponent(0.12)
        }
    }

    func key(at point: CGPoint) -> Key? {
        guard !isHidden, frame.contains(point) else { return nil }
        let local = CGPoint(x: point.x - frame.minX, y: point.y - frame.minY)
        return Key.allCases.first { keys[$0.rawValue].frame.contains(local) }
    }

    func place(at pointer: CGPoint, viewport: CGRect, in surface: UIView) {
        var safe = surface.bounds.inset(by: surface.safeAreaInsets).insetBy(dx: 8, dy: 8)
        let keyboard = surface.keyboardLayoutGuide.layoutFrame
        if !keyboard.isEmpty && keyboard.intersects(safe) {
            safe.size.height = max(0, min(safe.height, keyboard.minY - safe.minY - 6))
        }
        isHidden = viewport.isEmpty || safe.height < 54 || safe.width < 196
        guard !isHidden else { return }
        let size = CGSize(width: min(268, safe.width), height: 54)
        let x = viewport.minX + viewport.width * pointer.x
        let y = viewport.minY + viewport.height * pointer.y
        if y + 32 + size.height > safe.maxY { above = true }
        else if y - 32 - size.height < safe.minY { above = false }
        let top = above ? y - 32 - size.height : y + 32
        let resize = size != bounds.size
        frame = CGRect(x: min(safe.maxX - size.width, max(safe.minX, x - size.width / 8)),
                       y: min(safe.maxY - size.height, max(safe.minY, top)),
                       width: size.width, height: size.height)
        if resize {
            let width = (size.width - 20) / 4
            for (index, label) in keys.enumerated() {
                label.frame = CGRect(x: 4 + CGFloat(index) * (width + 4), y: 4, width: width, height: 46)
            }
        }
    }
}
