import SwiftUI

struct VVGamepadOptions: View {
    @ObservedObject var options: VVDeviceOptions

    var body: some View {
        Toggle("gamepad.enabled", isOn: options.binding(.gamepad, true))
        if options.value(.gamepad, true) {
            Toggle("gamepad.vibration", isOn: options.binding(.gamepadVibration, true))
        }
    }
}

@MainActor
struct VVLiveGamepadOptions: View {
    @ObservedObject var options: VVDeviceOptions
    @ObservedObject var manager: VVGameControllerManager
    @Binding var motion: Bool

    private var motionAvailable: Bool {
        !manager.available.intersection(.motion).isEmpty
    }

    private var help: LocalizedStringKey {
        if manager.connectedGamepads == 0 { return "gamepad.connect" }
        if !motionAvailable { return "gamepad.noMotion" }
        if !motion { return "gamepad.motionHelp" }
        if manager.lastMotionGrant.isEmpty { return "gamepad.awaiting" }
        if manager.lastMotionGrant == .acceleration { return "gamepad.accelerationOnly" }
        if manager.lastMotionGrant == .rotation { return "gamepad.rotationOnly" }
        return "gamepad.motionAllowed"
    }

    var body: some View {
        VVGamepadOptions(options: options)
        if options.value(.gamepad, true) {
            if manager.connectedGamepads > 0 && !manager.available.contains(.rumble) {
                Text("gamepad.noVibration").font(.footnote).foregroundStyle(.secondary)
            }
            Toggle("gamepad.motion", isOn: $motion).disabled(!motionAvailable && !motion)
            Text(help).font(.footnote).foregroundStyle(.secondary)
        }
    }
}
