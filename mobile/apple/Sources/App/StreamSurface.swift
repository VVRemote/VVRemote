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
    var viewportState: VVViewport = .init()
    var editingViewport: Bool = false
    var commitViewport: (VVViewport) -> Void = { _ in }
    var localCursor: Bool = true
    var virtualMouse: Bool = false
    var onControllerFocus: ((Bool) -> Void)?

    func makeUIView(context: Context) -> InputView {
        let view = InputView(session: session, video: player.view)
        view.onControllerFocus = onControllerFocus
        return view
    }

    func updateUIView(_ view: InputView, context: Context) {
        view.configure(frame: frameSize, active: active, trackpad: trackpad,
                       sensitivity: CGFloat(sensitivity), accelerate: accelerate,
                       capsLockAsEsc: capsLockAsEsc, relativeMouse: relativeMouse,
                       softwareKeyboard: softwareKeyboard, stretch: stretch,
                       viewportState: viewportState, editingViewport: editingViewport,
                       commitViewport: commitViewport, localCursor: localCursor, virtualMouse: virtualMouse)
    }

    static func dismantleUIView(_ view: InputView, coordinator: ()) {
        view.onControllerFocus?(false)
        view.onControllerFocus = nil
        view.configure(frame: .zero, active: false)
    }
}

final class InputView: UIView, UIPointerInteractionDelegate, UIKeyInput, UIGestureRecognizerDelegate {
    var onControllerFocus: ((Bool) -> Void)?
    private let session: VVSession
    private let video: UIView
    private let cursorOverlay = VVCursorOverlayView(frame: .zero)
    private var localCursor = true
    private var virtualMouse = false
    private var stretch = false
    private let suppressedKeyboardView = UIView(frame: .zero)

    private var videoSize = CGSize.zero
    private var viewport = CGRect.zero
    private var editor = VVViewportEditor()
    private var editingViewport = false
    private var commitViewport: (VVViewport) -> Void = { _ in }
    private lazy var contacts = VVSurfaceContacts(session: session, cursorOverlay: cursorOverlay)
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
    private var keys: Set<UInt16> = []
    private var wheel = CGPoint.zero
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
        clipsToBounds = true
        backgroundColor = .black
        video.isUserInteractionEnabled = false
        addSubview(video)

        addSubview(cursorOverlay)
        // Cursor updates already arrive on main. Keep them out of SwiftUI's high-frequency body updates.
        session.onCursor = { [weak self] cursor in
            guard let self, self.localCursor else { return }
            self.contacts.noteRemoteCursor(cursor)
            self.cursorOverlay.apply(cursor)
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
        scrolling.cancelsTouchesInView = false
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
                   softwareKeyboard: Bool = false, stretch: Bool = false,
                   viewportState: VVViewport = .init(), editingViewport: Bool = false,
                   commitViewport: @escaping (VVViewport) -> Void = { _ in }, localCursor: Bool = true,
                   virtualMouse: Bool = false) {
        let active = active && !editingViewport
        self.commitViewport = commitViewport
        self.virtualMouse = virtualMouse
        if self.localCursor != localCursor {
            self.localCursor = localCursor
            contacts.noteRemoteCursor(nil)
            cursorOverlay.apply(nil)
        }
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

        if videoSize != frame || stretch != self.stretch || editingViewport != self.editingViewport ||
            editor.saved != viewportState {
            self.editingViewport = editingViewport
            self.stretch = stretch
            videoSize = frame
            editor.load(viewportState)
            setNeedsLayout()
        }
        updateMouseVisibility()
        cursorOverlay.updateLayout(viewport: viewport, frameSize: videoSize, active: active && localCursor)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if cursorOverlay.frame != bounds {
            editor.cancel()
            cursorOverlay.frame = bounds
        }
        let next = editor.state.rect(frame: videoSize, bounds: bounds, stretch: stretch)
        // Keep the AV renderer at the original view size. The compositor can
        // position its existing layer without allocating a larger video buffer.
        video.bounds = CGRect(origin: .zero, size: bounds.size)
        let target = next.isEmpty ? bounds : next
        video.center = CGPoint(x: target.midX, y: target.midY)
        let zoom = next.isEmpty ? 1 : editor.state.zoom
        video.transform = CGAffineTransform(scaleX: zoom, y: zoom)
        if next != viewport {
            if contacts.busy { releaseInputs() }
            viewport = next
            if active { pointerInteraction.invalidate() }
        }
        if let mouse = contacts.mouse {
            mouse.place(at: contacts.pointer, viewport: viewport, in: self)
            if mouse.isHidden { contacts.cancelVirtualMouse() }
        }
        cursorOverlay.updateLayout(viewport: viewport, frameSize: videoSize, active: active && localCursor)
    }

    override var canBecomeFirstResponder: Bool { active }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        onControllerFocus?(window?.isKeyWindow == true)
        let center = NotificationCenter.default
        for name in [UIWindow.didBecomeKeyNotification, UIWindow.didResignKeyNotification] {
            center.removeObserver(self, name: name, object: nil)
            if let window {
                center.addObserver(self, selector: #selector(windowFocusChanged(_:)), name: name, object: window)
            }
        }
        if window == nil { contacts.showMouse(false, in: self, viewport: viewport) }
        else { updateMouseVisibility() }
        if window == nil && editingViewport {
            editor.cancel()
            setNeedsLayout()
        }
        if active {
            if window != nil { _ = becomeFirstResponder() }
            else { releaseInputs() }
        }
    }

    @objc private func windowFocusChanged(_ notification: Notification) {
        onControllerFocus?(notification.name == UIWindow.didBecomeKeyNotification)
        if notification.name == UIWindow.didResignKeyNotification {
            contacts.showMouse(false, in: self, viewport: viewport)
        } else {
            updateMouseVisibility()
        }
    }

    private func updateMouseVisibility() {
        // The opt-in relative mouse is owned by GCMouse outside this view.
        let show = active && virtualMouse && !relativeMouse && window?.isKeyWindow != false
        contacts.showMouse(show, in: self, viewport: viewport)
    }

    private func releaseInputs() {
        contacts.reset()
        keys.removeAll(keepingCapacity: true)
        dragPoint = nil
        lastSingleTapTime = 0
        doubleTapDragging = false
        wheel = .zero
        session.resetInput()
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, .down) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, .move) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, .up) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { route(touches, event, .cancel) }

    private func route(_ touches: Set<UITouch>, _ event: UIEvent?, _ phase: VVSurfacePhase) {
        if editingViewport {
            var changes: [ObjectIdentifier: CGPoint] = [:]
            for touch in touches where touch.type == .direct || touch.type == .indirectPointer {
                changes[ObjectIdentifier(touch)] = touch.location(in: self)
            }
            guard !changes.isEmpty else { return }
            let old = editor.state
            let commit = editor.handle(phase, changes: changes, frame: videoSize, bounds: bounds, stretch: stretch)
            if editor.state != old { setNeedsLayout() }
            if let commit { commitViewport(commit) }
        } else if active {
            contacts.route(touches, event, phase, in: self, viewport: viewport,
                           trackpad: trackpad, relativeMouse: relativeMouse)
        }
    }

    func pointerInteraction(_ interaction: UIPointerInteraction, regionFor request: UIPointerRegionRequest,
                            defaultRegion: UIPointerRegion) -> UIPointerRegion? {
        let visible = viewport.intersection(bounds)
        guard active, visible.contains(request.location) else { return nil }
        return UIPointerRegion(rect: visible, identifier: nil)
    }

    func pointerInteraction(_ interaction: UIPointerInteraction, styleFor region: UIPointerRegion) -> UIPointerStyle? {
        .hidden()
    }

    @objc private func hoverPointer(_ gesture: UIHoverGestureRecognizer) {
        guard active, !relativeMouse, !contacts.virtualActive, contacts.buttons == 0 || contacts.hardwareHeld,
              gesture.state == .began || gesture.state == .changed,
              let point = InputMapping.project(gesture.location(in: self), in: viewport, held: contacts.hardwareHeld),
              point != contacts.pointer else { return }
        contacts.sendPointer(at: point)
    }

    @objc private func hoverPencil(_ gesture: UIHoverGestureRecognizer) {
        if active { contacts.hoverPencil(gesture, in: self, viewport: viewport) }
    }

    @objc private func scroll(_ gesture: UIPanGestureRecognizer) {
        let delta = gesture.translation(in: self)
        gesture.setTranslation(.zero, in: self)
        guard active, !contacts.virtualActive, gesture.state != .cancelled, delta.x.isFinite, delta.y.isFinite,
              !relativeMouse || padGestures.contains(gesture) else { return }
        wheel.x -= delta.x * 3
        wheel.y += delta.y * 3
        let x = wheel.x.rounded(), y = wheel.y.rounded()
        wheel.x -= x
        wheel.y -= y
        if x != 0 || y != 0 {
            session.pointer(x: contacts.pointer.x, y: contacts.pointer.y, buttons: contacts.buttons,
                            wheel: Int(y), horizontal: Int(x))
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
            gesture.delegate = self
            gesture.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
            gesture.isEnabled = false
            addGestureRecognizer(gesture)
        }
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        guard touch.type == .direct, let mouse = contacts.mouse else { return true }
        return mouse.key(at: touch.location(in: self)) == nil
    }

    @objc private func click(_ gesture: UITapGestureRecognizer) {
        guard active, trackpad, !contacts.virtualActive, contacts.buttons == 0 else { return }
        lastSingleTapTime = gesture.numberOfTouchesRequired == 1 ? ProcessInfo.processInfo.systemUptime : 0
        let point = contacts.pointer
        session.pointer(x: point.x, y: point.y, buttons: gesture.numberOfTouchesRequired == 2 ? 2 : 1)
        session.pointer(x: point.x, y: point.y, buttons: 0)
    }

    @objc private func pan(_ gesture: UIPanGestureRecognizer) {
        guard active, trackpad, !contacts.virtualActive, !contacts.hardwareHeld else { return }
        switch gesture.state {
        case .began:
            if contacts.buttons == 0 && lastSingleTapTime > 0 && ProcessInfo.processInfo.systemUptime - lastSingleTapTime < 0.28 {
                doubleTapDragging = true
                contacts.padHeld = true
                contacts.sendPointer(at: contacts.pointer)
            }
            lastSingleTapTime = 0
            fallthrough
        case .changed:
            let velocityVec = gesture.velocity(in: self)
            let point = InputMapping.moved(contacts.pointer, by: gesture.translation(in: self), in: viewport,
                                           sensitivity: sensitivity, accelerate: accelerate,
                                           speedPtsPerSec: hypot(velocityVec.x, velocityVec.y))
            gesture.setTranslation(.zero, in: self)
            contacts.sendPointer(at: point)
        default:
            if doubleTapDragging {
                doubleTapDragging = false
                contacts.padHeld = false
                contacts.sendPointer(at: contacts.pointer)
            }
        }
    }

    @objc private func drag(_ gesture: UILongPressGestureRecognizer) {
        guard active, trackpad, !contacts.virtualActive else { return }
        let point = gesture.location(in: self)
        var next = contacts.pointer
        switch gesture.state {
        case .began:
            guard contacts.buttons == 0 else { return }
            contacts.padHeld = true
            dragPoint = point
        case .changed:
            guard let previous = dragPoint else { return }
            let delta = CGPoint(x: point.x - previous.x, y: point.y - previous.y)
            next = InputMapping.moved(next, by: delta, in: viewport, sensitivity: sensitivity,
                                      accelerate: accelerate, speedPtsPerSec: 0)
            dragPoint = point
        default:
            guard dragPoint != nil else { return }
            dragPoint = nil
            contacts.padHeld = false
        }
        contacts.sendPointer(at: next)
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
