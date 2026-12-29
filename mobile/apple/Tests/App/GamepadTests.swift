import XCTest
@testable import VVRemote

final class GamepadTests: XCTestCase {
    func testMotionIsSessionOnlyAndRequiresHardwareUserAndHost() {
        let all: VVGamepadFeatures = [.rumble, .motion]
        var preferences = VVGamepadPreferences()
        XCTAssertEqual(preferences.request(available: all), .rumble)
        preferences.motion = true
        XCTAssertEqual(preferences.request(available: []), [])
        XCTAssertEqual(preferences.request(available: .acceleration), .acceleration)
        XCTAssertEqual(preferences.request(available: all).allowed(by: -1), [])
        XCTAssertEqual(preferences.request(available: all).allowed(by: 0), [])
        XCTAssertEqual(preferences.request(available: all).allowed(by: 8), [])
        XCTAssertEqual(preferences.request(available: all).allowed(by: 5), [.rumble, .rotation])
        preferences.vibration = false
        XCTAssertEqual(preferences.request(available: all).allowed(by: 7), .motion)
        preferences.enabled = false
        XCTAssertEqual(preferences.request(available: all), [])
        XCTAssertFalse(VVGamepadPreferences().motion)
    }

    func testGamepadOverridesFollowVerifiedDeviceAndCanBeCleared() throws {
        let name = "gamepad-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let global = VVDeviceOptions(defaults: defaults)
        global.set(.gamepadVibration, false)
        let first = VVDeviceOptions("first", defaults: defaults)
        let other = VVDeviceOptions("other", defaults: defaults)
        XCTAssertFalse(first.value(.gamepadVibration, true))
        first.set(.gamepadVibration, true)
        first.set(.gamepad, false)
        XCTAssertEqual(Set(first.overrides), [.gamepad, .gamepadVibration])
        XCTAssertFalse(other.value(.gamepadVibration, true))
        XCTAssertTrue(other.value(.gamepad, true))
        first.follow([.gamepadVibration])
        XCTAssertFalse(first.value(.gamepadVibration, true))
        VVDeviceOptions.forget("first", defaults: defaults)
        XCTAssertTrue(VVDeviceOptions("first", defaults: defaults).value(.gamepad, true))
    }

    func testCaptureRequiresCurrentStreamAndKeyWindow() {
        var state = VVControllerState(active: true, client: 12)
        XCTAssertTrue(state.canCapture(windowFocused: true, currentClient: 12))
        XCTAssertFalse(state.canCapture(windowFocused: false, currentClient: 12))
        XCTAssertFalse(state.canCapture(windowFocused: true, currentClient: nil))
        XCTAssertFalse(state.canCapture(windowFocused: true, currentClient: 13))
        state.active = false
        XCTAssertFalse(state.canCapture(windowFocused: true, currentClient: 12))
        state.active = true
        state.client = nil
        XCTAssertFalse(state.canCapture(windowFocused: true, currentClient: nil))
    }

    func testMotionAxesSIUnitsAndBoundedSampling() throws {
        let gravity = try XCTUnwrap(VVGamepadSampling.acceleration(0, -1, 0))
        XCTAssertEqual(gravity, SIMD3<Float>(0, 9.80665, 0))
        XCTAssertEqual(VVGamepadSampling.rotation(1, 2, 3), SIMD3<Float>(1, 3, -2))
        XCTAssertNil(VVGamepadSampling.acceleration(.nan, 0, 0))
        XCTAssertNil(VVGamepadSampling.acceleration(0, 22, 0))
        XCTAssertNil(VVGamepadSampling.rotation(0, .infinity, 0))
        XCTAssertNil(VVGamepadSampling.rotation(0, 0, -71))
        var sampling = VVGamepadSampling()
        XCTAssertFalse(sampling.accept(0))
        XCTAssertTrue(sampling.accept(50))
        XCTAssertFalse(sampling.accept(49))
        XCTAssertFalse(sampling.accept(8049))
        XCTAssertTrue(sampling.accept(8050))
    }

    func testRumbleHonorsStopAndDoesNotExtendExpiredCommands() {
        let pulse = VVGamepadPulse(low: 123, high: .max, milliseconds: .max, now: 40)
        XCTAssertEqual(pulse.remaining(now: 40), 0.5)
        XCTAssertEqual(pulse.remaining(now: 150_000_040), 0.35, accuracy: 0.0001)
        XCTAssertEqual(pulse.remaining(now: 500_000_040), 0)
        let stop = VVGamepadPulse(low: 0, high: 0, milliseconds: 400, now: 40)
        XCTAssertEqual(stop.remaining(now: 41), 0)
    }

    func testStationaryControllerRetriesAreBoundedAndNeverOverrideHeldInput() {
        let still = VVGamepadChannel(slot: 0, requested: .motion) { _, _ in }
        XCTAssertFalse(still.shouldRetryNeutral(now: 0))
        XCTAssertFalse(still.shouldRetryNeutral(now: 249_999_999))
        XCTAssertTrue(still.shouldRetryNeutral(now: 250_000_000))
        XCTAssertTrue(still.shouldRetryNeutral(now: 750_000_000))
        XCTAssertFalse(still.shouldRetryNeutral(now: 2_000_000_000))
        let held = VVGamepadChannel(slot: 1, requested: .motion) { _, _ in }
        XCTAssertFalse(held.shouldRetryNeutral(now: 0))
        held.receivedInput()
        XCTAssertFalse(held.shouldRetryNeutral(now: 1_000_000_000))
    }

    func testRumbleWakeDuringReadQueuesOneMorePassWithoutWaitingForVideo() {
        var feedback = VVGamepadFeedbackGate()
        XCTAssertFalse(feedback.schedule()) // No focused controller.
        feedback.enabled = true
        XCTAssertTrue(feedback.schedule())
        for _ in 0..<64 { XCTAssertFalse(feedback.schedule()) }
        XCTAssertTrue(feedback.begin())
        // A pulse races the final empty pop. It must not wait for another
        // datagram, a video frame or the next idle timeout.
        XCTAssertTrue(feedback.schedule())
        XCTAssertFalse(feedback.schedule())
        XCTAssertTrue(feedback.begin())
        XCTAssertTrue(feedback.schedule())
        feedback.enabled = false // Lost focus before the queued read began.
        XCTAssertFalse(feedback.begin())
        XCTAssertFalse(feedback.schedule())
    }

    @MainActor
    func testTransportLossDropsPendingRumbleAndStopsOnlyOnce() async {
        var ends = 0
        let pad = VVGamepadChannel(slot: 0, requested: .rumble, disconnected: {
            ends += 1
        }) { _, _ in XCTFail("Queued pulse survived transport loss") }
        pad.update(grant: 1, pulse: VVGamepadPulse(low: 432, high: 0, milliseconds: 20, now: 0))
        pad.streamEnded()
        pad.streamEnded()
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            DispatchQueue.main.async { done.resume() }
        }
        XCTAssertFalse(pad.active)
        XCTAssertEqual(ends, 1)
    }

    @MainActor
    func testLateRumbleDroppedAfterSlotReplacement() async {
        var events: [UInt16] = []
        let old = VVGamepadChannel(slot: 2, requested: .rumble) { _, pulse in
            events.append(pulse?.low ?? 0)
        }
        let current = VVGamepadChannel(slot: 2, requested: .rumble) { _, pulse in
            events.append(pulse?.low ?? 0)
        }
        old.update(grant: 1, pulse: VVGamepadPulse(low: 111, high: 0, milliseconds: 30, now: 0))
        old.cancel()
        current.update(grant: 1, pulse: VVGamepadPulse(low: 222, high: 0, milliseconds: 30, now: 0))
        current.update(grant: 0)
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            DispatchQueue.main.async { done.resume() }
        }
        XCTAssertEqual(events, [222, 0])
    }
}
