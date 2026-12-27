import QuartzCore
import SwiftUI
import UIKit

struct StreamSurface: UIViewRepresentable {
    let session: VVSession
    let player: VVMediaPlayer
    let frameSize: CGSize
    let trackpad: Bool
    let sensitivity: Double
    let accelerate: Bool
    let capsLockAsEsc: Bool
    let relativeMouse: Bool
    let softwareKeyboard: Bool
    let stretch: Bool
    let active: Bool

    func makeUIView(context: Context) -> InputView {
        InputView(session: session, video: player.view)
    }

    func updateUIView(_ view: InputView, context: Context) {
        view.configure(frame: frameSize, active: active, trackpad: trackpad,
                       sensitivity: CGFloat(sensitivity), accelerate: accelerate,
                       capsLockAsEsc: capsLockAsEsc, relativeMouse: relativeMouse,
                       softwareKeyboard: softwareKeyboard, stretch: stretch)
    }

    static func dismantleUIView(_ view: InputView, coordinator: ()) {
        view.configure(frame: .zero, active: false)
    }
}

final class InputView: UIView, UIPointerInteractionDelegate, UIKeyInput {
    private let session: VVSession
    private let video: UIView
    private let cursorOverlay = VVCursorOverlayView(frame: .zero)
    private var stretch = false
    private let suppressedKeyboardView = UIView(frame: .zero)

    private var videoSize = CGSize.zero
    private var viewport = CGRect.zero
    private var active = false
    private var trackpad = false
    private var sensitivity: CGFloat = 1.35
    private var accelerate = true
    private var capsLockAsEsc = false
    private var relativeMouse = false
    private var softwareKeyboard = false

    private var padGestures: [UIGestureRecognizer] = []
    private var dragPoint: CGPoint?
    private var lastSingleTapTime: TimeInterval = 0
    private var doubleTapDragging = false
    private var fingers: [ObjectIdentifier: UInt32] = [:]
    private var keys: Set<UInt16> = []
    private var buttons: UInt32 = 0
    private var pointer = CGPoint(x: 0.5, y: 0.5) {
        didSet { cursorOverlay.setPointer(pointer) }
    }
    private var wheel = CGPoint.zero
    private var pencilHovering = false
    private lazy var pointerInteraction = UIPointerInteraction(delegate: self)

    var autocorrectionType: UITextAutocorrectionType = .no
    var autocapitalizationType: UITextAutocapitalizationType = .none
    var spellCheckingType: UITextSpellCheckingType = .no
    var smartQuotesType: UITextSmartQuotesType = .no
    var smartDashesType: UITextSmartDashesType = .no
    var smartInsertDeleteType: UITextSmartInsertDeleteType = .no
    var keyboardAppearance: UIKeyboardAppearance = .default

    override var inputView: UIView? {
        softwareKeyboard ? nil : suppressedKeyboardView
    }

    var hasText: Bool { true }

    init(session: VVSession, video: UIView) {
        self.session = session
        self.video = video
        super.init(frame: .zero)
        isMultipleTouchEnabled = true
        backgroundColor = .black
        video.isUserInteractionEnabled = false
        addSubview(video)

        addSubview(cursorOverlay)
        // Cursor updates already arrive on main. Keep them out of SwiftUI's high-frequency body updates.
        session.onCursor = { [weak self] cursor in
            self?.cursorOverlay.apply(cursor)
        }

        addInteraction(pointerInteraction)
        // Separate indirect pointer hover from Apple Pencil hover via allowedTouchTypes so
        // Magic Trackpad / mouse hover and vertical Apple Pencil hover never misclassify each other.
        let mouseHover = UIHoverGestureRecognizer(target: self, action: #selector(hoverPointer(_:)))
        mouseHover.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)]
        addGestureRecognizer(mouseHover)

        let stylusHover = UIHoverGestureRecognizer(target: self, action: #selector(hoverPencil(_:)))
        stylusHover.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.pencil.rawValue)]
        addGestureRecognizer(stylusHover)

        let scrolling = UIPanGestureRecognizer(target: self, action: #selector(scroll(_:)))
        scrolling.allowedScrollTypesMask = .all
        scrolling.allowedTouchTypes = []
        addGestureRecognizer(scrolling)
        prepareTrackpad()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func insertText(_ text: String) {
        guard active, !text.isEmpty else { return }
        if text == "\n" {
            session.key(0x0D, down: true)
            session.key(0x0D, down: false)
        } else if text == "\t" {
            session.key(0x09, down: true)
            session.key(0x09, down: false)
        } else {
            session.text(text)
        }
    }

    func deleteBackward() {
        guard active else { return }
        session.key(0x08, down: true)
        session.key(0x08, down: false)
    }

    func configure(frame: CGSize, active: Bool, trackpad: Bool = false,
                   sensitivity: CGFloat = 1.35, accelerate: Bool = true,
                   capsLockAsEsc: Bool = false, relativeMouse: Bool = false,
                   softwareKeyboard: Bool = false, stretch: Bool = false) {
        self.sensitivity = sensitivity
        self.accelerate = accelerate
        let modeChanged = self.capsLockAsEsc != capsLockAsEsc || self.relativeMouse != relativeMouse
        self.capsLockAsEsc = capsLockAsEsc
        self.relativeMouse = relativeMouse

        let keyboardChanged = softwareKeyboard != self.softwareKeyboard
        self.softwareKeyboard = softwareKeyboard

        if active != self.active || trackpad != self.trackpad || modeChanged {
            if self.active { releaseInputs() }
            self.active = active
            self.trackpad = trackpad
            for gesture in padGestures { gesture.isEnabled = active && trackpad }
            if active {
                if window != nil {
                    _ = becomeFirstResponder()
                    if keyboardChanged { reloadInputViews() }
                }
            } else {
                _ = resignFirstResponder()
            }
            pointerInteraction.invalidate()
        } else if keyboardChanged && active && window != nil {
            if !isFirstResponder { _ = becomeFirstResponder() }
            reloadInputViews()
        }

        if videoSize != frame || stretch != self.stretch {
            self.stretch = stretch
            videoSize = frame
            setNeedsLayout()
        }
        cursorOverlay.updateLayout(viewport: viewport, frameSize: videoSize, active: active)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        video.frame = bounds
        cursorOverlay.frame = bounds
        let next = InputMapping.viewport(frame: videoSize, in: bounds, stretch: stretch)
        if next != viewport {
            if !fingers.isEmpty || buttons != 0 || pencilHovering { releaseInputs() }
            viewport = next
            pointerInteraction.invalidate()
        }
        cursorOverlay.updateLayout(viewport: viewport, frameSize: videoSize, active: active)
    }

    override var canBecomeFirstResponder: Bool { active }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if active {
            if window != nil { _ = becomeFirstResponder() }
            else { releaseInputs() }
        }
    }

    private func releaseInputs() {
        fingers.removeAll(keepingCapacity: true)
        keys.removeAll(keepingCapacity: true)
        buttons = 0
        dragPoint = nil
        lastSingleTapTime = 0
        doubleTapDragging = false
        pencilHovering = false
        wheel = .zero
        session.resetInput()
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 1) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 2) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 3) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, 5) }

    private func route(_ touches: Set<UITouch>, _ event: UIEvent?, _ phase: UInt32) {
        guard active else { return }
        var batch: [VVTouchPoint] = []
        let tsUs = UInt64(DispatchTime.now().uptimeNanoseconds / 1000)

        for touch in touches {
            if touch.type == .indirectPointer {
                guard !relativeMouse else { continue }
                guard let point = InputMapping.project(touch.location(in: self), in: viewport, held: buttons != 0)
                else {
                    if buttons != 0 { releaseInputs() }
                    continue
                }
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
                // Reserve contact 31 for the Pencil in hover and contact phases.
                let slot: UInt32? = touch.type == .pencil ? 31 : (UInt32(0)..<31).first { !fingers.values.contains($0) }
                guard let slot, InputMapping.project(touch.location(in: self), in: viewport, held: false) != nil
                else { continue }
                fingers[key] = slot
            }
            guard let id = fingers[key] else { continue }
            if phase == 3 || phase == 5 { fingers.removeValue(forKey: key) }

            guard let point = InputMapping.project(touch.location(in: self), in: viewport, held: true) else {
                releaseInputs()
                return
            }

            if touch.type == .pencil {
                pencilHovering = false
                let maxForce = max(touch.maximumPossibleForce, 1.0)
                let rawPressure = (phase == 1 || phase == 2)
                    ? (touch.force > 0 ? Float(min(1.0, touch.force / maxForce)) : 0.5)
                    : 0.0
                let tilt = InputMapping.pencilTiltDegrees(
                    altitude: touch.altitudeAngle,
                    azimuth: touch.azimuthAngle(in: self)
                )
                batch.append(VVTouchPoint(
                    id: id,
                    tool: 2, // VSP_TOUCH_TOOL_PEN_STYLUS
                    phase: phase,
                    x: Float(point.x),
                    y: Float(point.y),
                    pressure: rawPressure,
                    tilt_x_deg: tilt.tiltX,
                    tilt_y_deg: tilt.tiltY,
                    twist_deg: 0,
                    buttons: 0
                ))
            } else {
                batch.append(VVTouchPoint(
                    id: id,
                    tool: 1, // VSP_TOUCH_TOOL_FINGER
                    phase: phase,
                    x: Float(point.x),
                    y: Float(point.y),
                    pressure: (phase == 1 || phase == 2) ? 1.0 : 0.0,
                    tilt_x_deg: 0,
                    tilt_y_deg: 0,
                    twist_deg: 0,
                    buttons: 0
                ))
            }
        }

        if !batch.isEmpty {
            session.touchContacts(batch, timestampUs: tsUs)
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

    @objc private func hoverPointer(_ gesture: UIHoverGestureRecognizer) {
        guard active, !relativeMouse, buttons == 0,
              gesture.state == .began || gesture.state == .changed,
              let point = InputMapping.project(gesture.location(in: self), in: viewport, held: false) else { return }
        pointer = point
        session.pointer(x: point.x, y: point.y, buttons: 0)
    }

    @objc private func hoverPencil(_ gesture: UIHoverGestureRecognizer) {
        guard active, !fingers.values.contains(31) else { return }
        let tsUs = UInt64(DispatchTime.now().uptimeNanoseconds / 1000)
        switch gesture.state {
        case .began, .changed:
            guard let point = InputMapping.project(gesture.location(in: self), in: viewport, held: false) else {
                if pencilHovering {
                    pencilHovering = false
                    let leave = VVTouchPoint(id: 31, tool: 2, phase: 7,
                                             x: Float(pointer.x), y: Float(pointer.y),
                                             pressure: 0, tilt_x_deg: 0, tilt_y_deg: 0, twist_deg: 0, buttons: 0)
                    session.touchContacts([leave], timestampUs: tsUs)
                }
                return
            }
            pointer = point
            pencilHovering = true
            let tilt = InputMapping.pencilTiltDegrees(
                altitude: gesture.altitudeAngle,
                azimuth: gesture.azimuthAngle(in: self)
            )
            let hoverPt = VVTouchPoint(
                id: 31, tool: 2, phase: 4, // VSP_TOUCH_PHASE_HOVER
                x: Float(point.x), y: Float(point.y),
                pressure: 0, tilt_x_deg: tilt.tiltX, tilt_y_deg: tilt.tiltY, twist_deg: 0, buttons: 0
            )
            session.touchContacts([hoverPt], timestampUs: tsUs)
        default:
            if pencilHovering {
                pencilHovering = false
                let leave = VVTouchPoint(id: 31, tool: 2, phase: 7, // VSP_TOUCH_PHASE_HOVER_LEAVE
                                         x: Float(pointer.x), y: Float(pointer.y),
                                         pressure: 0, tilt_x_deg: 0, tilt_y_deg: 0, twist_deg: 0, buttons: 0)
                session.touchContacts([leave], timestampUs: tsUs)
            }
        }
    }

    @objc private func scroll(_ gesture: UIPanGestureRecognizer) {
        let delta = gesture.translation(in: self)
        gesture.setTranslation(.zero, in: self)
        guard active, gesture.state != .cancelled, delta.x.isFinite, delta.y.isFinite,
              !relativeMouse || padGestures.contains(gesture) else { return }
        wheel.x -= delta.x * 3
        wheel.y += delta.y * 3
        let x = wheel.x.rounded(), y = wheel.y.rounded()
        wheel.x -= x
        wheel.y -= y
        if x != 0 || y != 0 {
            session.pointer(x: pointer.x, y: pointer.y, buttons: buttons, wheel: Int(y), horizontal: Int(x))
        }
    }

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
        lastSingleTapTime = gesture.numberOfTouchesRequired == 1 ? ProcessInfo.processInfo.systemUptime : 0
        session.pointer(x: pointer.x, y: pointer.y, buttons: gesture.numberOfTouchesRequired == 2 ? 2 : 1)
        session.pointer(x: pointer.x, y: pointer.y, buttons: 0)
    }

    @objc private func pan(_ gesture: UIPanGestureRecognizer) {
        guard active, trackpad else { return }
        switch gesture.state {
        case .began:
            if buttons == 0 && lastSingleTapTime > 0 && ProcessInfo.processInfo.systemUptime - lastSingleTapTime < 0.28 {
                doubleTapDragging = true
                buttons = 1
                session.pointer(x: pointer.x, y: pointer.y, buttons: buttons)
            }
            lastSingleTapTime = 0
            fallthrough
        case .changed:
            let velocityVec = gesture.velocity(in: self)
            let speed = hypot(velocityVec.x, velocityVec.y)
            pointer = InputMapping.moved(pointer, by: gesture.translation(in: self), in: viewport,
                                         sensitivity: sensitivity, accelerate: accelerate,
                                         speedPtsPerSec: speed)
            gesture.setTranslation(.zero, in: self)
            session.pointer(x: pointer.x, y: pointer.y, buttons: buttons)
        default:
            if doubleTapDragging {
                doubleTapDragging = false
                buttons = 0
                session.pointer(x: pointer.x, y: pointer.y, buttons: 0)
            }
        }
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
            pointer = InputMapping.moved(pointer, by: delta, in: viewport,
                                         sensitivity: sensitivity, accelerate: accelerate,
                                         speedPtsPerSec: 0)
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
            guard let key = press.key,
                  let vk = InputMapping.key(Int(key.keyCode.rawValue), capsLockAsEscape: capsLockAsEsc) else {
                unused.insert(press)
                continue
            }
            let changed = down ? keys.insert(vk).inserted : keys.remove(vk) != nil
            if changed { session.key(vk, down: down) }
        }
        return unused
    }
}
