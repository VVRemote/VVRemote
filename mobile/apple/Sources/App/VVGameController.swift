import Combine
import Foundation
import SwiftUI
import GameController

/// Deterministic 2-pass collision-free 4-slot (`0...3`) gamepad allocator.
enum VVGamepadSlots {
    static func assign(preferredIndices: [Int]) -> [UInt8?] {
        var result = [UInt8?](repeating: nil, count: preferredIndices.count)
        var used = Set<UInt8>()
        // Pass 1: Honor explicit non-colliding controller playerIndex in 0...3.
        for (i, pref) in preferredIndices.enumerated() where (0...3).contains(pref) {
            let slot = UInt8(pref)
            if !used.contains(slot) {
                used.insert(slot)
                result[i] = slot
            }
        }
        // Pass 2: Assign remaining controllers (unset -1 or colliding playerIndex) to lowest free slots.
        for i in preferredIndices.indices where result[i] == nil {
            guard let free = (UInt8(0)..<4).first(where: { !used.contains($0) }) else { break }
            used.insert(free)
            result[i] = free
        }
        return result
    }
}

/// Bridges up to 4 hardware gamepads (`GCExtendedGamepad`) and opt-in relative FPS hardware mouse (`GCMouse`)
/// to an active `VVSession`.
@MainActor
final class VVGameControllerManager: ObservableObject {
    @Published private(set) var connectedGamepads = 0
    @Published private(set) var hasHardwareMouse = false

    private weak var session: VVSession?
    private var streamActive = false
    private var relativeMouseCapture = false
    private var observers: [NSObjectProtocol] = []
    private var slots: [ObjectIdentifier: UInt8] = [:]
    private var mouseButtons: UInt32 = 0
    private var mouseGeneration = 0
    private var gamepadGeneration = 0
    private var mouseIDs = Set<ObjectIdentifier>()

    func bind(session: VVSession) {
        self.session = session
        guard observers.isEmpty else {
            rebindControllers()
            rebindMice()
            return
        }
        let center = NotificationCenter.default
        let names: [Notification.Name] = [
            .GCControllerDidConnect, .GCControllerDidDisconnect,
            .GCMouseDidConnect, .GCMouseDidDisconnect
        ]
        for name in names {
            let token = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor [weak self] in
                    guard let self, self.session != nil else { return }
                    if name == .GCControllerDidConnect || name == .GCControllerDidDisconnect {
                        self.rebindControllers()
                    } else {
                        self.rebindMice()
                    }
                }
            }
            observers.append(token)
        }
        rebindControllers()
        rebindMice()
    }

    func updateState(active: Bool, relativeMouse: Bool) {
        guard session != nil else { return }
        let wasActive = streamActive
        if wasActive && (!active || !relativeMouse) { releaseMouse() }
        streamActive = active
        relativeMouseCapture = relativeMouse
        if wasActive != active { rebindControllers() }
        rebindMice()
    }

    func unbind() {
        for obs in observers { NotificationCenter.default.removeObserver(obs) }
        observers.removeAll()
        for controller in GCController.controllers() {
            controller.extendedGamepad?.valueChangedHandler = nil
        }
        for mouse in GCMouse.mice() {
            if let input = mouse.mouseInput { Self.clearMouseHandlers(input) }
        }
        gamepadGeneration &+= 1
        mouseGeneration &+= 1
        mouseIDs.removeAll()
        slots.removeAll()
        mouseButtons = 0
        session = nil
        streamActive = false
    }

    private static func clearMouseHandlers(_ input: GCMouseInput) {
        input.mouseMovedHandler = nil
        input.leftButton.pressedChangedHandler = nil
        input.rightButton?.pressedChangedHandler = nil
        input.middleButton?.pressedChangedHandler = nil
        for btn in input.auxiliaryButtons ?? [] {
            btn.pressedChangedHandler = nil
        }
        input.scroll.valueChangedHandler = nil
    }

    private func rebindControllers() {
        let pads = GCController.controllers().filter { $0.extendedGamepad != nil }
        gamepadGeneration &+= 1
        let generation = gamepadGeneration
        connectedGamepads = min(4, pads.count)
        let preferred = pads.map { Int($0.playerIndex.rawValue) }
        let assigned = VVGamepadSlots.assign(preferredIndices: preferred)
        let previous = slots
        slots.removeAll()

        for (index, controller) in pads.enumerated() {
            guard let slot = assigned[index], let gamepad = controller.extendedGamepad else {
                controller.extendedGamepad?.valueChangedHandler = nil
                continue
            }
            let key = ObjectIdentifier(controller)
            slots[key] = slot
            if controller.playerIndex == .indexUnset,
               let pi = GCControllerPlayerIndex(rawValue: Int(slot)) {
                controller.playerIndex = pi
            }
            // Read the gamepad snapshot on the same queue as the changed event.
            // Deferring a second read can lose a quick press followed by release.
            controller.handlerQueue = .main
            gamepad.valueChangedHandler = { [weak self] gp, _ in
                MainActor.assumeIsolated {
                    guard let self, self.gamepadGeneration == generation else { return }
                    self.emitGamepad(gp, slot: slot)
                }
            }
        }
        for (id, slot) in previous where !streamActive || slots[id] != slot {
            session?.gamepad(slot: slot, buttons: 0, lt: 0, rt: 0, lx: 0, ly: 0, rx: 0, ry: 0)
        }
    }

    private func emitGamepad(_ gp: GCExtendedGamepad, slot: UInt8) {
        guard streamActive, let session else { return }
        var mask: UInt32 = 0
        if gp.dpad.up.isPressed { mask |= 0x0001 }
        if gp.dpad.down.isPressed { mask |= 0x0002 }
        if gp.dpad.left.isPressed { mask |= 0x0004 }
        if gp.dpad.right.isPressed { mask |= 0x0008 }
        if gp.buttonMenu.isPressed { mask |= 0x0010 }
        if gp.buttonOptions?.isPressed == true { mask |= 0x0020 }
        if gp.leftThumbstickButton?.isPressed == true { mask |= 0x0040 }
        if gp.rightThumbstickButton?.isPressed == true { mask |= 0x0080 }
        if gp.leftShoulder.isPressed { mask |= 0x0100 }
        if gp.rightShoulder.isPressed { mask |= 0x0200 }
        if gp.buttonHome?.isPressed == true { mask |= 0x0400 }
        if gp.buttonA.isPressed { mask |= 0x1000 }
        if gp.buttonB.isPressed { mask |= 0x2000 }
        if gp.buttonX.isPressed { mask |= 0x4000 }
        if gp.buttonY.isPressed { mask |= 0x8000 }

        let ltVal = gp.leftTrigger.value.isFinite ? max(0, min(1, gp.leftTrigger.value)) : 0
        let rtVal = gp.rightTrigger.value.isFinite ? max(0, min(1, gp.rightTrigger.value)) : 0
        let lt = UInt8(clamping: Int((ltVal * 255.0).rounded()))
        let rt = UInt8(clamping: Int((rtVal * 255.0).rounded()))
        let (lx, ly) = Self.deadzoneStick(x: gp.leftThumbstick.xAxis.value, y: gp.leftThumbstick.yAxis.value)
        let (rx, ry) = Self.deadzoneStick(x: gp.rightThumbstick.xAxis.value, y: gp.rightThumbstick.yAxis.value)
        session.gamepad(slot: slot, buttons: mask, lt: lt, rt: rt, lx: lx, ly: ly, rx: rx, ry: ry)
    }

    private static func deadzoneStick(x: Float, y: Float) -> (Int16, Int16) {
        guard x.isFinite, y.isFinite else { return (0, 0) }
        let dz: Float = 0.07
        let mag = hypot(x, y)
        guard mag > dz else { return (0, 0) }
        let scale = min(1.0, (mag - dz) / (1.0 - dz)) / mag
        let sx = Int16(clamping: Int((Double(x * scale) * 32767.0).rounded()))
        let sy = Int16(clamping: Int((Double(y * scale) * 32767.0).rounded()))
        return (sx, sy)
    }

    private static func clampedDelta(_ raw: Float) -> Int32 {
        guard raw.isFinite else { return 0 }
        let clamped = max(-32768.0, min(32767.0, Double(raw).rounded()))
        return Int32(clamped)
    }

    private static func clampedWheel(_ raw: Float) -> Int {
        guard raw.isFinite else { return 0 }
        let scaled = max(-32768.0, min(32767.0, (Double(raw) * 120.0).rounded()))
        return Int(scaled)
    }

    private func releaseMouse() {
        if mouseButtons != 0 { session?.relativePointer(dx: 0, dy: 0, buttons: 0) }
        mouseButtons = 0
    }

    private func rebindMice() {
        mouseGeneration &+= 1
        let generation = mouseGeneration
        let mice = GCMouse.mice()
        let ids = Set(mice.filter { $0.mouseInput != nil }.map { ObjectIdentifier($0) })
        if !mouseIDs.isSubset(of: ids) { releaseMouse() }
        mouseIDs = ids
        let available = !ids.isEmpty
        if hasHardwareMouse != available { hasHardwareMouse = available }
        let capture = streamActive && relativeMouseCapture
        if !capture { releaseMouse() }
        for mouse in mice {
            guard let input = mouse.mouseInput else { continue }
            guard capture else {
                Self.clearMouseHandlers(input)
                continue
            }
            mouse.handlerQueue = .main
            input.mouseMovedHandler = { [weak self] _, dx, dy in
                MainActor.assumeIsolated {
                    guard let self, self.mouseGeneration == generation else { return }
                    let ix = Self.clampedDelta(dx)
                    // GCMouse deltaY is positive upward; desktop screen coordinates are positive downward.
                    let iy = Self.clampedDelta(-dy)
                    if ix != 0 || iy != 0 {
                        self.session?.relativePointer(dx: ix, dy: iy, buttons: self.mouseButtons)
                    }
                }
            }
            func bindButton(_ button: GCControllerButtonInput?, bit: UInt32) {
                button?.pressedChangedHandler = { [weak self] _, _, pressed in
                    MainActor.assumeIsolated {
                        guard let self, self.mouseGeneration == generation else { return }
                        self.updateMouseButton(bit: bit, pressed: pressed)
                    }
                }
            }
            bindButton(input.leftButton, bit: 1)
            bindButton(input.rightButton, bit: 2)
            bindButton(input.middleButton, bit: 4)
            for (i, button) in (input.auxiliaryButtons ?? []).prefix(2).enumerated() {
                bindButton(button, bit: 1 << (3 + i))
            }
            input.scroll.valueChangedHandler = { [weak self] _, sx, sy in
                MainActor.assumeIsolated {
                    guard let self, self.mouseGeneration == generation else { return }
                    let wy = Self.clampedWheel(sy)
                    let wx = Self.clampedWheel(sx)
                    if wx != 0 || wy != 0 {
                        self.session?.relativePointer(dx: 0, dy: 0, buttons: self.mouseButtons,
                                                      wheel: wy, horizontal: wx)
                    }
                }
            }
        }
    }

    private func updateMouseButton(bit: UInt32, pressed: Bool) {
        guard streamActive, relativeMouseCapture else { return }
        if pressed { mouseButtons |= bit }
        else { mouseButtons &= ~bit }
        session?.relativePointer(dx: 0, dy: 0, buttons: mouseButtons)
    }
}

struct ShortcutAccessoryBar: View {
    let session: VVSession
    let close: () -> Void
    @State private var ctrl = false
    @State private var alt = false
    @State private var input = ""
    @FocusState private var composing: Bool

    var body: some View {
        VStack(spacing: 8) {
            ScrollView(.horizontal, showsIndicators: false) { shortcuts }
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                TextField("stream.text", text: $input)
                    .textFieldStyle(.roundedBorder)
                    .focused($composing)
                    .submitLabel(.send)
                    .onSubmit(sendText)
                Button("stream.send", action: sendText)
                    .buttonStyle(.borderedProminent).disabled(input.isEmpty)
            }
        }
        .font(.subheadline)
        .padding(.horizontal, 14).padding(.vertical, 8)
        .frame(maxWidth: 620)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18))
        .onDisappear {
            if ctrl { session.key(0xA2, down: false); ctrl = false }
            if alt { session.key(0xA4, down: false); alt = false }
        }
    }

    private func sendText() {
        guard !input.isEmpty else { return }
        session.text(input)
        input = ""
        composing = true
    }

    private var shortcuts: some View {
        HStack(spacing: 8) {
            tapKey("Esc", 0x1B)
            tapKey("Tab", 0x09)
            toggleKey("Ctrl", vk: 0xA2, held: $ctrl)
            toggleKey("Alt", vk: 0xA4, held: $alt)
            tapKey("Win", 0x15B)
            Button("Ctrl+Alt+Del") {
                if !ctrl { session.key(0xA2, down: true) }
                if !alt { session.key(0xA4, down: true) }
                session.key(0x12E, down: true)
                session.key(0x12E, down: false)
                if !alt { session.key(0xA4, down: false) }
                if !ctrl { session.key(0xA2, down: false) }
            }.buttonStyle(.bordered)
            Button("action.done") {
                if ctrl { session.key(0xA2, down: false); ctrl = false }
                if alt { session.key(0xA4, down: false); alt = false }
                close()
            }.buttonStyle(.borderedProminent)
        }
    }

    private func tapKey(_ label: String, _ vk: UInt16) -> some View {
        Button {
            session.key(vk, down: true)
            session.key(vk, down: false)
        } label: { Text(verbatim: label) }.buttonStyle(.bordered)
    }

    private func toggleKey(_ label: String, vk: UInt16, held: Binding<Bool>) -> some View {
        Button {
            held.wrappedValue.toggle()
            session.key(vk, down: held.wrappedValue)
        } label: { Text(verbatim: label) }
        .buttonStyle(.bordered)
        .tint(held.wrappedValue ? .accentColor : .primary)
    }
}
