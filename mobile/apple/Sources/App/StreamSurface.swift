import SwiftUI
import UIKit

struct StreamSurface: UIViewRepresentable {
    let session: VVSession
    let player: VVMediaPlayer
    let frameSize: CGSize
    let trackpad: Bool
    let active: Bool

    func makeUIView(context: Context) -> InputView {
        InputView(session: session, video: player.view)
    }

    func updateUIView(_ view: InputView, context: Context) {
        view.configure(frame: frameSize, active: active, trackpad: trackpad)
    }

    static func dismantleUIView(_ view: InputView, coordinator: ()) {
        view.configure(frame: .zero, active: false)
    }
}

final class InputView: UIView, UIPointerInteractionDelegate {
    private let session: VVSession
    private let video: UIView
    private var videoSize = CGSize.zero
    private var viewport = CGRect.zero
    private var active = false
    private var trackpad = false
    private var padGestures: [UIGestureRecognizer] = []
    private var dragPoint: CGPoint?
    private var fingers: [ObjectIdentifier: UInt32] = [:]
    private var keys: Set<UInt16> = []
    private var buttons: UInt32 = 0
    private var pointer = CGPoint(x: 0.5, y: 0.5)
    private var wheel = CGPoint.zero
    private lazy var pointerInteraction = UIPointerInteraction(delegate: self)

    init(session: VVSession, video: UIView) {
        self.session = session
        self.video = video
        super.init(frame: .zero)
        isMultipleTouchEnabled = true
        backgroundColor = .black
        video.isUserInteractionEnabled = false
        addSubview(video)

        addInteraction(pointerInteraction)
        let hovering = UIHoverGestureRecognizer(target: self, action: #selector(hover(_:)))
        hovering.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)]
        addGestureRecognizer(hovering)
        let scrolling = UIPanGestureRecognizer(target: self, action: #selector(scroll(_:)))
        scrolling.allowedScrollTypesMask = .all
        scrolling.allowedTouchTypes = []
        addGestureRecognizer(scrolling)
        prepareTrackpad()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func configure(frame: CGSize, active: Bool, trackpad: Bool = false) {
        if active != self.active || trackpad != self.trackpad {
            if self.active { releaseInputs() }
            self.active = active
            self.trackpad = trackpad
            for gesture in padGestures { gesture.isEnabled = active && trackpad }
            if active {
                if window != nil { becomeFirstResponder() }
            } else {
                resignFirstResponder()
            }
            pointerInteraction.invalidate()
        }
        if videoSize != frame {
            videoSize = frame
            setNeedsLayout()
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        video.frame = bounds
        let next = InputMapping.viewport(frame: videoSize, in: bounds)
        if next != viewport {
            if !fingers.isEmpty || buttons != 0 { releaseInputs() }
            viewport = next
            pointerInteraction.invalidate()
        }
    }

    override var canBecomeFirstResponder: Bool { active }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if active {
            if window != nil { becomeFirstResponder() }
            else { releaseInputs() }
        }
    }

    private func releaseInputs() {
        fingers.removeAll(keepingCapacity: true)
        keys.removeAll(keepingCapacity: true)
        buttons = 0
        dragPoint = nil
        wheel = .zero
        session.resetInput()
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 1) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 2) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 3) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 5) }

    private func route(_ touches: Set<UITouch>, _ event: UIEvent?, _ phase: UInt32) {
        guard active else { return }
        for touch in touches {
            if touch.type == .indirectPointer {
                guard let point = InputMapping.project(touch.location(in: self), in: viewport, held: buttons != 0)
                else { continue }
                pointer = point
                switch phase {
                case 1, 2:
                    let mask = UInt32((event?.buttonMask.rawValue ?? 0) & 31)
                    if phase == 1 { buttons = mask == 0 ? 1 : mask }
                    else if mask != 0 { buttons = mask }
                default: buttons = 0
                }
                session.pointer(x: point.x, y: point.y, buttons: buttons)
                continue
            }
            if trackpad && touch.type == .direct { continue }
            let key = ObjectIdentifier(touch)
            if phase == 1 {
                guard let slot = (UInt32(0)..<32).first(where: { !fingers.values.contains($0) }),
                      InputMapping.project(touch.location(in: self), in: viewport, held: false) != nil else { continue }
                fingers[key] = slot
            }
            guard let id = fingers[key] else { continue }
            if phase == 3 || phase == 5 { fingers.removeValue(forKey: key) }
            if let point = InputMapping.project(touch.location(in: self), in: viewport, held: true) {
                session.touch(id: id, phase: phase, x: point.x, y: point.y)
            } else {
                releaseInputs()
            }
        }
    }

    func pointerInteraction(_ interaction: UIPointerInteraction, regionFor request: UIPointerRegionRequest,
                            defaultRegion: UIPointerRegion) -> UIPointerRegion? {
        guard active, viewport.contains(request.location) else { return nil }
        return UIPointerRegion(rect: viewport, identifier: nil)
    }

    func pointerInteraction(_ interaction: UIPointerInteraction, styleFor region: UIPointerRegion) -> UIPointerStyle? {
        .hidden()
    }

    @objc private func hover(_ gesture: UIHoverGestureRecognizer) {
        guard active, buttons == 0, gesture.state == .began || gesture.state == .changed,
              let point = InputMapping.project(gesture.location(in: self), in: viewport, held: false) else { return }
        pointer = point
        session.pointer(x: point.x, y: point.y, buttons: 0)
    }

    @objc private func scroll(_ gesture: UIPanGestureRecognizer) {
        let delta = gesture.translation(in: self)
        gesture.setTranslation(.zero, in: self)
        guard active, gesture.state != .cancelled else { return }
        // One 40-point notch corresponds to WHEEL_DELTA. Preserve fractional trackpad movement.
        wheel.x -= delta.x * 3
        wheel.y += delta.y * 3
        let x = wheel.x.rounded(), y = wheel.y.rounded()
        wheel.x -= x
        wheel.y -= y
        if x != 0 || y != 0 {
            session.pointer(x: pointer.x, y: pointer.y, buttons: buttons, wheel: Int(y), horizontal: Int(x))
        }
    }

    // A touchscreen on a tablet can also serve as a trackpad for hosts without native touch.
    // Restrict this group to fingers so an attached mouse/trackpad retains absolute pointing.
    private func prepareTrackpad() {
        let tap = UITapGestureRecognizer(target: self, action: #selector(click(_:)))
        let right = UITapGestureRecognizer(target: self, action: #selector(click(_:)))
        right.numberOfTouchesRequired = 2
        tap.require(toFail: right)
        let move = UIPanGestureRecognizer(target: self, action: #selector(pan(_:)))
        move.maximumNumberOfTouches = 1
        let scrolling = UIPanGestureRecognizer(target: self, action: #selector(scroll(_:)))
        scrolling.minimumNumberOfTouches = 2
        scrolling.maximumNumberOfTouches = 2
        let dragging = UILongPressGestureRecognizer(target: self, action: #selector(drag(_:)))
        dragging.minimumPressDuration = 0.35
        padGestures = [tap, right, move, scrolling, dragging]
        for gesture in padGestures {
            gesture.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
            gesture.isEnabled = false
            addGestureRecognizer(gesture)
        }
    }

    @objc private func click(_ gesture: UITapGestureRecognizer) {
        guard active, trackpad, buttons == 0 else { return }
        session.pointer(x: pointer.x, y: pointer.y, buttons: gesture.numberOfTouchesRequired == 2 ? 2 : 1)
        session.pointer(x: pointer.x, y: pointer.y, buttons: 0)
    }

    @objc private func pan(_ gesture: UIPanGestureRecognizer) {
        guard active, trackpad, gesture.state == .began || gesture.state == .changed else { return }
        pointer = InputMapping.moved(pointer, by: gesture.translation(in: self), in: viewport)
        gesture.setTranslation(.zero, in: self)
        session.pointer(x: pointer.x, y: pointer.y, buttons: buttons)
    }

    @objc private func drag(_ gesture: UILongPressGestureRecognizer) {
        guard active, trackpad else { return }
        let point = gesture.location(in: self)
        switch gesture.state {
        case .began:
            guard buttons == 0 else { return }
            buttons = 1
            dragPoint = point
        case .changed:
            guard let previous = dragPoint else { return }
            let delta = CGPoint(x: point.x - previous.x, y: point.y - previous.y)
            pointer = InputMapping.moved(pointer, by: delta, in: viewport)
            dragPoint = point
        default:
            guard dragPoint != nil else { return }
            dragPoint = nil
            buttons = 0
        }
        session.pointer(x: pointer.x, y: pointer.y, buttons: buttons)
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let unused = handle(presses, down: true)
        if !unused.isEmpty { super.pressesBegan(unused, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let unused = handle(presses, down: false)
        if !unused.isEmpty { super.pressesEnded(unused, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let unused = handle(presses, down: false)
        if !unused.isEmpty { super.pressesCancelled(unused, with: event) }
    }

    private func handle(_ presses: Set<UIPress>, down: Bool) -> Set<UIPress> {
        guard active else { return presses }
        var unused = Set<UIPress>()
        for press in presses {
            guard let key = press.key, let vk = InputMapping.key(Int(key.keyCode.rawValue)) else {
                unused.insert(press)
                continue
            }
            let changed = down ? keys.insert(vk).inserted : keys.remove(vk) != nil
            if changed { session.key(vk, down: down) }
        }
        return unused
    }
}
