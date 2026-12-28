import CoreHaptics
import Foundation
import GameController

/// Only engines created by the paired controller. Never use the iPad's engine.
final class VVGamepadHaptics {
    private let haptics: GCDeviceHaptics
    private let queue = DispatchQueue(label: "vv.ipad.gamepad.haptics", qos: .userInitiated)
    private let lock = NSLock()
    private var revision: UInt64 = 0
    private var engines: [GCHapticsLocality: CHHapticEngine] = [:]
    private var players: [CHHapticPatternPlayer] = []

    init(_ haptics: GCDeviceHaptics) { self.haptics = haptics }

    // Engine startup may block. Supersede queued effects, including a start that
    // completes after a stop, and subtract queue/startup time from the duration.
    func play(_ pulse: VVGamepadPulse?) {
        let ticket = lock.withLock { revision &+= 1; return revision }
        queue.async { [self] in
            guard lock.withLock({ revision == ticket }) else { return }
            for player in players { try? player.cancel() }
            players.removeAll(keepingCapacity: true)
            guard let pulse else {
                for engine in engines.values { engine.stop(completionHandler: nil) }
                engines.removeAll()
                return
            }
            guard pulse.remaining(now: DispatchTime.now().uptimeNanoseconds) > 0 else { return }
            let locations = haptics.supportedLocalities
            if locations.contains(.leftHandle), locations.contains(.rightHandle) {
                start(.leftHandle, intensity: pulse.low, sharpness: 0, pulse: pulse, ticket: ticket)
                start(.rightHandle, intensity: pulse.high, sharpness: 1, pulse: pulse, ticket: ticket)
            } else {
                let high = Float(pulse.high)
                start(.default, intensity: max(pulse.low, pulse.high),
                      sharpness: high / (Float(pulse.low) + high), pulse: pulse, ticket: ticket)
            }
        }
    }

    private func start(_ location: GCHapticsLocality, intensity: UInt16, sharpness: Float,
                       pulse: VVGamepadPulse, ticket: UInt64) {
        guard intensity > 0, lock.withLock({ revision == ticket }),
              let engine = engines[location] ?? haptics.createEngine(withLocality: location) else { return }
        do {
            if engines[location] == nil {
                engine.playsHapticsOnly = true
                engine.isAutoShutdownEnabled = true
                engines[location] = engine
            }
            try engine.start()
            let duration = pulse.remaining(now: DispatchTime.now().uptimeNanoseconds)
            guard duration > 0, lock.withLock({ revision == ticket }) else { return }
            let event = CHHapticEvent(eventType: .hapticContinuous, parameters: [
                CHHapticEventParameter(parameterID: .hapticIntensity, value: Float(intensity) / 65_535),
                CHHapticEventParameter(parameterID: .hapticSharpness, value: sharpness)
            ], relativeTime: 0, duration: duration)
            let pattern = try CHHapticPattern(events: [event], parameters: [])
            let player = try engine.makePlayer(with: pattern)
            guard lock.withLock({ revision == ticket }) else { return }
            try player.start(atTime: CHHapticTimeImmediate)
            players.append(player)
        } catch {
            // Recreate a disconnected or reset engine on the next command.
            engine.stop(completionHandler: nil)
            engines.removeValue(forKey: location)
        }
    }
}
