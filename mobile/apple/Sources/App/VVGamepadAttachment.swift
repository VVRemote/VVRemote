import Foundation
import GameController

struct VVGamepadPreferences: Equatable {
    var enabled = true
    var vibration = true
    var motion = false

    func request(available: VVGamepadFeatures) -> VVGamepadFeatures {
        guard enabled else { return [] }
        var mask: VVGamepadFeatures = vibration ? .rumble : []
        if motion { mask.formUnion(.motion) }
        return available.intersection(mask)
    }
}

struct VVGamepadSampling {
    private var lastSample: UInt64?

    mutating func accept(_ timestampUs: UInt64) -> Bool {
        guard timestampUs != 0 else { return false }
        if let lastSample, timestampUs <= lastSample || timestampUs - lastSample < 8_000 { return false }
        lastSample = timestampUs
        return true
    }

    // Match the SDL Apple controller axes. Acceleration includes gravity, in
    // m/s². Angular velocity stays in radians/s.
    static func acceleration(_ x: Double, _ y: Double, _ z: Double) -> SIMD3<Float>? {
        checked(-x * 9.80665, -y * 9.80665, -z * 9.80665, limit: 200)
    }

    static func rotation(_ x: Double, _ y: Double, _ z: Double) -> SIMD3<Float>? {
        checked(x, z, -y, limit: 70)
    }

    private static func checked(_ x: Double, _ y: Double, _ z: Double, limit: Double) -> SIMD3<Float>? {
        guard abs(x) <= limit, abs(y) <= limit, abs(z) <= limit else { return nil }
        return SIMD3(Float(x), Float(y), Float(z))
    }
}

@MainActor
final class VVGamepadAttachment {
    let controller: GCController
    let input: VVInput
    let requested: VVGamepadFeatures
    private var channel: VVGamepadChannel?
    private var haptics: VVGamepadHaptics?
    private var sensors: GCMotion?
    private var activated = false
    private var granted: VVGamepadFeatures = []
    private var sampling = VVGamepadSampling()
    private weak var session: VVSession?

    static func available(_ controller: GCController) -> VVGamepadFeatures {
        var features: VVGamepadFeatures = []
        if controller.haptics?.supportedLocalities.isEmpty == false { features.insert(.rumble) }
        if let motion = controller.motion {
            features.insert(.acceleration)
            if motion.hasRotationRate { features.insert(.rotation) }
        }
        return features
    }

    init(controller: GCController, slot: UInt8, session: VVSession, input: VVInput,
         requested: VVGamepadFeatures, report: @escaping @MainActor (VVGamepadFeatures) -> Void) {
        self.controller = controller
        self.session = session
        self.input = input
        self.requested = requested
        let channel = VVGamepadChannel(slot: slot, requested: requested, disconnected: { [weak self] in
            self?.setGrant([])
        }) { [weak self] grant, pulse in
            guard let self, self.current else { return }
            if self.granted != grant {
                self.setGrant(grant)
                report(grant)
            }
            if let pulse, let device = self.controller.haptics {
                if self.haptics == nil { self.haptics = VVGamepadHaptics(device) }
                self.haptics?.play(pulse)
            }
        }
        self.channel = channel
        input.configureGamepad(slot: slot, channel: channel)
    }

    private var current: Bool {
        guard channel?.active == true, let stream = session?.stream else { return false }
        return stream.input === input && stream.allowsLiveChange
    }

    func stop(removed: Bool) {
        guard let channel else { return }
        channel.cancel()
        self.channel = nil
        controller.extendedGamepad?.valueChangedHandler = nil
        setGrant([])
        input.configureGamepad(slot: channel.slot, channel: nil, removed: removed)
    }

    private func setGrant(_ flags: VVGamepadFeatures) {
        granted = flags
        if !flags.contains(.rumble) {
            haptics?.play(nil)
            haptics = nil
        }
        guard !flags.intersection(.motion).isEmpty, let motion = controller.motion else {
            sensors?.valueChangedHandler = nil
            if activated { sensors?.sensorsActive = false }
            activated = false
            sensors = nil
            return
        }
        guard sensors == nil else { return }
        sensors = motion
        // The GCController handler queue is main. Never use device Core Motion.
        motion.valueChangedHandler = { [weak self] profile in
            MainActor.assumeIsolated { self?.sample(profile) }
        }
        if motion.sensorsRequireManualActivation && !motion.sensorsActive {
            activated = true
            motion.sensorsActive = true
        }
    }

    private func sample(_ motion: GCMotion) {
        guard motion === sensors, motion.sensorsActive, let channel, current else { return }
        let timestamp = DispatchTime.now().uptimeNanoseconds / 1_000
        guard sampling.accept(timestamp) else { return }
        var acceleration: SIMD3<Float>?
        var rotation: SIMD3<Float>?
        if granted.contains(.acceleration) {
            let a = motion.acceleration
            acceleration = VVGamepadSampling.acceleration(a.x, a.y, a.z)
        }
        if granted.contains(.rotation), motion.hasRotationRate {
            let r = motion.rotationRate
            rotation = VVGamepadSampling.rotation(r.x, r.y, r.z)
        }
        if acceleration != nil || rotation != nil {
            input.gamepadMotion(channel, timestampUs: timestamp, acceleration: acceleration, rotation: rotation)
        }
    }
}
