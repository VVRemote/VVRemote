import UIKit

enum VVSurfacePhase: UInt32 {
    case down = 1, move = 2, up = 3, cancel = 5
}

/// Match the Android direct-touch gesture. A hold by itself stays a native
/// contact. The first movement beyond the tolerance decides scroll vs. drag.
struct VVFingerDrag {
    enum Action: Equatable { case nativeTouch, promote(CGPoint), move, release }

    private var slot: UInt32?
    private var origin = CGPoint.zero
    private var deadline: TimeInterval = 0
    private(set) var dragging = false

    mutating func arm(id: UInt32, at point: CGPoint, time: TimeInterval) {
        slot = id
        origin = point
        deadline = time + 0.25
        dragging = false
    }

    mutating func interrupt() -> UInt32? {
        let promoted = dragging ? slot : nil
        slot = nil
        dragging = false
        return promoted
    }

    func needsHistory(id: UInt32, time: TimeInterval) -> Bool {
        slot == id && !dragging && time >= deadline
    }

    mutating func sample(id: UInt32, phase: VVSurfacePhase, at point: CGPoint, time: TimeInterval) -> Action {
        guard id == slot else { return .nativeTouch }
        if phase == .up || phase == .cancel {
            return interrupt() != nil ? .release : .nativeTouch
        }
        if dragging { return .move }
        guard phase == .move, hypot(point.x - origin.x, point.y - origin.y) > 8 else { return .nativeTouch }
        guard time >= deadline else {
            slot = nil
            return .nativeTouch
        }
        dragging = true
        return .promote(origin)
    }
}

/// Only the contact whose press was accepted can move or release the mouse.
/// Some trackpads report a zero button mask during a held movement.
struct VVPointerPress {
    private var contact: ObjectIdentifier?
    private var last = CGPoint.zero
    private(set) var buttons: UInt32 = 0

    mutating func handle(_ phase: VVSurfacePhase, id: ObjectIdentifier, mask: UInt32,
                         at location: CGPoint, in viewport: CGRect) -> CGPoint? {
        guard phase == .down ? contact == nil : contact == id else { return nil }
        let point = InputMapping.project(location, in: viewport, held: contact != nil)
        if phase == .cancel || phase == .up || point == nil {
            guard contact != nil else { return nil }
            contact = nil
            buttons = 0
            return phase == .cancel ? last : (point ?? last)
        }
        contact = id
        let pressed = mask & 31
        if pressed != 0 { buttons = pressed }
        else if phase == .down { buttons = 1 }
        if let point { last = point }
        return point
    }
}

@MainActor
final class VVSurfaceContacts {
    private let session: VVSession
    private let cursorOverlay: VVCursorOverlayView
    private var fingers: [ObjectIdentifier: UInt32] = [:]
    private var drag = VVFingerDrag()
    private var hardware = VVPointerPress()
    private var virtual = VVVirtualMouseGesture()
    private(set) var mouse: VVFloatingMouse?
    private var remotePointer: CGPoint?
    private var pencilHover: CGPoint?
    var padHeld = false
    var pointer = CGPoint(x: 0.5, y: 0.5) {
        didSet { cursorOverlay.setPointer(pointer) }
    }

    init(session: VVSession, cursorOverlay: VVCursorOverlayView) {
        self.session = session
        self.cursorOverlay = cursorOverlay
    }

    var buttons: UInt32 { hardware.buttons | (drag.dragging || padHeld ? 1 : 0) }
    var virtualActive: Bool { virtual.owner != nil }
    var busy: Bool { !fingers.isEmpty || buttons != 0 || pencilHover != nil || virtualActive }
    var hardwareHeld: Bool { hardware.buttons != 0 }

    func reset() {
        cancelVirtualMouse()
        fingers.removeAll(keepingCapacity: true)
        drag = VVFingerDrag()
        hardware = VVPointerPress()
        pencilHover = nil
        padHeld = false
    }

    func showMouse(_ visible: Bool, in view: UIView, viewport: CGRect) {
        guard visible != (mouse != nil) else { return }
        if visible {
            if let remotePointer, !busy { pointer = remotePointer }
            let strip = VVFloatingMouse(frame: .zero)
            mouse = strip
            view.addSubview(strip)
            strip.place(at: pointer, viewport: viewport, in: view)
        } else {
            cancelVirtualMouse()
            mouse?.removeFromSuperview()
            mouse = nil
        }
    }

    func noteRemoteCursor(_ update: VVCursorUpdate?) {
        guard let x = update?.normalizedX, let y = update?.normalizedY,
              (0...1).contains(x), (0...1).contains(y) else {
            remotePointer = nil
            return
        }
        remotePointer = CGPoint(x: x, y: y)
    }

    func cancelVirtualMouse() {
        guard virtualActive else { return }
        if !virtual.cancel().isEmpty {
            session.pointer(x: pointer.x, y: pointer.y, buttons: buttons)
        }
        mouse?.select(nil)
    }

    private func routeVirtual(_ phase: VVSurfacePhase, id: ObjectIdentifier, at location: CGPoint,
                              viewport: CGRect, in view: UIView, single: Bool) -> Bool {
        guard let mouse else { return false }
        let commands: [VVVirtualMouseGesture.Event]
        if phase == .down {
            guard let key = mouse.key(at: location) else { return false }
            guard single, !busy else { return true }
            commands = virtual.begin(key, id: id, at: location)
        } else {
            guard virtual.owner == id else { return false }
            commands = virtual.update(phase, id: id, at: location)
        }
        mouse.select(virtual.key)
        for command in commands {
            pointer = VVVirtualMouseGesture.position(from: pointer, delta: command.delta,
                                                     viewport: viewport, bounds: view.bounds)
            session.pointer(x: pointer.x, y: pointer.y, buttons: command.buttons, wheel: command.wheel)
        }
        if !commands.isEmpty { mouse.place(at: pointer, viewport: viewport, in: view) }
        return true
    }

    func sendPointer(at point: CGPoint) {
        pointer = point
        session.pointer(x: pointer.x, y: pointer.y, buttons: buttons)
    }

    private func interruptDrag() {
        if let slot = drag.interrupt() {
            fingers = fingers.filter { $0.value != slot }
            sendPointer(at: pointer)
        }
    }

    func route(_ touches: Set<UITouch>, _ event: UIEvent?, _ phase: VVSurfacePhase, in view: UIView,
               viewport: CGRect, trackpad: Bool, relativeMouse: Bool) {
        let canArm = phase == .down && touches.count == 1 && fingers.isEmpty && buttons == 0 && pencilHover == nil
        let canBeginVirtual = canArm && !virtualActive
        if phase == .down {
            cancelVirtualMouse()
            interruptDrag()
        }
        var batch: [VVTouchPoint] = []
        let tsUs = DispatchTime.now().uptimeNanoseconds / 1000
        for touch in touches {
            let key = ObjectIdentifier(touch)
            let location = touch.location(in: view)
            if touch.type == .direct, mouse != nil,
               routeVirtual(phase, id: key, at: location, viewport: viewport, in: view, single: canBeginVirtual) {
                continue
            }
            if touch.type == .indirectPointer {
                guard !relativeMouse, !padHeld else { continue }
                let mask = UInt32((event?.buttonMask.rawValue ?? 0) & 31)
                if let point = hardware.handle(phase, id: key, mask: mask, at: location, in: viewport) {
                    sendPointer(at: point)
                }
                continue
            }
            guard touch.type == .pencil || (touch.type == .direct && !trackpad) else { continue }
            if phase == .down {
                // Reserve contact 31 for the Pencil in hover and contact phases.
                let slot: UInt32? = touch.type == .pencil ? 31 : (UInt32(0)..<31).first { !fingers.values.contains($0) }
                guard let slot, InputMapping.project(location, in: viewport, held: false) != nil else { continue }
                fingers[key] = slot
                if canArm && touch.type == .direct { drag.arm(id: slot, at: location, time: touch.timestamp) }
            }
            guard let id = fingers[key] else { continue }
            if phase == .up || phase == .cancel { fingers.removeValue(forKey: key) }
            guard let point = InputMapping.project(location, in: viewport, held: true) else {
                reset()
                session.resetInput()
                return
            }

            if touch.type == .pencil {
                pencilHover = nil
                let force = touch.force / max(touch.maximumPossibleForce, 1)
                let pressure: Float = (phase == .down || phase == .move) ? (force > 0 ? Float(min(1, force)) : 0.5) : 0
                let tilt = InputMapping.pencilTiltDegrees(altitude: touch.altitudeAngle, azimuth: touch.azimuthAngle(in: view))
                batch.append(VVTouchPoint(id: id, tool: 2, phase: phase.rawValue, x: Float(point.x), y: Float(point.y),
                                          pressure: pressure, tilt_x_deg: tilt.tiltX, tilt_y_deg: tilt.tiltY,
                                          twist_deg: 0, buttons: 0))
                continue
            }

            // A batched quick swipe might be delivered after the deadline.
            if phase == .move, drag.needsHistory(id: id, time: touch.timestamp),
               let history = event?.coalescedTouches(for: touch) {
                for sample in history where !drag.needsHistory(id: id, time: sample.timestamp) {
                    _ = drag.sample(id: id, phase: .move, at: sample.location(in: view), time: sample.timestamp)
                }
            }
            switch drag.sample(id: id, phase: phase, at: location, time: touch.timestamp) {
            case .nativeTouch:
                batch.append(VVTouchPoint(id: id, tool: 1, phase: phase.rawValue, x: Float(point.x), y: Float(point.y),
                                          pressure: (phase == .down || phase == .move) ? 1 : 0,
                                          tilt_x_deg: 0, tilt_y_deg: 0, twist_deg: 0, buttons: 0))
            case .promote(let origin):
                // Only this finger was sent. Cancel its touch before beginning
                // the left-button drag at the original desktop pixel.
                let start = InputMapping.project(origin, in: viewport, held: true) ?? point
                session.touch(id: id, phase: VVSurfacePhase.cancel.rawValue, x: start.x, y: start.y)
                sendPointer(at: start)
                sendPointer(at: point)
            case .move:
                sendPointer(at: point)
            case .release:
                sendPointer(at: phase == .cancel ? pointer : point)
            }
        }
        if !batch.isEmpty { session.touchContacts(batch, timestampUs: tsUs) }
    }

    func hoverPencil(_ gesture: UIHoverGestureRecognizer, in view: UIView, viewport: CGRect) {
        guard !virtualActive, !fingers.values.contains(31) else { return }
        let tsUs = DispatchTime.now().uptimeNanoseconds / 1000
        guard gesture.state == .began || gesture.state == .changed,
              let point = InputMapping.project(gesture.location(in: view), in: viewport, held: false) else {
            guard let last = pencilHover else { return }
            pencilHover = nil
            let leave = VVTouchPoint(id: 31, tool: 2, phase: 7, x: Float(last.x), y: Float(last.y),
                                     pressure: 0, tilt_x_deg: 0, tilt_y_deg: 0, twist_deg: 0, buttons: 0)
            session.touchContacts([leave], timestampUs: tsUs)
            return
        }
        if pencilHover == nil { interruptDrag() }
        pencilHover = point
        pointer = point
        let tilt = InputMapping.pencilTiltDegrees(altitude: gesture.altitudeAngle, azimuth: gesture.azimuthAngle(in: view))
        let hover = VVTouchPoint(id: 31, tool: 2, phase: 4, x: Float(point.x), y: Float(point.y), pressure: 0,
                                 tilt_x_deg: tilt.tiltX, tilt_y_deg: tilt.tiltY, twist_deg: 0, buttons: 0)
        session.touchContacts([hover], timestampUs: tsUs)
    }
}
