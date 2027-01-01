import XCTest
@testable import VVRemote

private final class MicrophoneProbe: VVMicrophoneSource {
    var changes: [Bool] = []
    var report: ((VVMicrophoneState) -> Void)?

    func setMicUplink(enabled: Bool, onFrame: ((UInt16, Bool, Bool, [UInt8]) -> Void)?,
                      report: ((VVMicrophoneState) -> Void)?) {
        changes.append(enabled)
        self.report = report
        XCTAssertEqual(enabled, onFrame != nil)
    }
}

final class LiveControlsTests: XCTestCase {
    func testGlobalResetLeavesProfilesAndNonStreamPreferencesIntact() throws {
        let suite = "live-defaults-" + UUID().uuidString
        let root = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { root.removePersistentDomain(forName: suite) }
        let global = VVDeviceOptions(defaults: root)
        let device = VVDeviceOptions("one", defaults: root)
        root.set(true, forKey: "video.virtual")
        root.set(false, forKey: "audio.enabled")
        root.set(true, forKey: "mesh.enabled")
        root.set("dark", forKey: "appearance")
        for item in VVDeviceOptions.Option.allCases { global.set(item, true) }
        device.set(.localMbps, 55)
        device.saveScale(175, virtual: true)
        device.saveViewport(.init(zoom: 2))
        device.resetStreamDefaults()
        XCTAssertTrue(global.value(.privacyScreen, false))
        global.resetStreamDefaults()
        for item in VVDeviceOptions.Option.allCases { XCTAssertNil(root.object(forKey: item.rawValue)) }
        let settings = StreamProfile.read(from: root, maxFPS: 120, hevc: true)
        XCTAssertFalse(settings.privacyScreen || settings.privacyCurtain || settings.micUplink)
        XCTAssertEqual(settings.audioMode, .controller)
        XCTAssertEqual(settings.displayMode, .mirror)
        XCTAssertEqual(settings.bitrateKbps, 30_000)
        XCTAssertTrue(root.bool(forKey: "mesh.enabled"))
        XCTAssertEqual(root.string(forKey: "appearance"), "dark")
        XCTAssertEqual(device.value(.localMbps, 30), 55)
        XCTAssertEqual(device.scale(virtual: true), 175)
        XCTAssertEqual(device.viewport.zoom, 2)
    }

    func testPrivacyOfferIncludesCurtainAndRecoveryOnlyOverridesCurrentDevice() throws {
        let suite = "live-privacy-" + UUID().uuidString
        let root = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { root.removePersistentDomain(forName: suite) }
        let global = VVDeviceOptions(defaults: root)
        let device = VVDeviceOptions("one", defaults: root)
        func offer(_ id: String) throws -> [String: Any] {
            let selected = StreamProfile.read(from: root, maxFPS: 60, hevc: false, deviceID: id)
            let json = try selected.catalog(supportsHEVC: false)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        }
        global.set(.privacyScreen, true)
        global.set(.audio, 1)
        global.set(.display, 1)
        let locked = try offer("one")
        XCTAssertEqual(locked["privacyScreen"] as? Bool, true)
        XCTAssertEqual(locked["privacyCurtain"] as? Bool, true)
        // Preserve the base mode. The host forces exclusive display / controller audio while locked.
        XCTAssertEqual(locked["audioOutputMode"] as? Int, 1)
        XCTAssertEqual(locked["virtualDisplayAsSecondary"] as? Bool, true)
        XCTAssertNil(locked["allowSingleSessionRelay"])
        XCTAssertNil(locked["supportsDuplexMicVm"])
        XCTAssertFalse(device.value(.privacyCurtain, false))
        global.set(.privacyCurtain, true)
        VVPrivacyChange.screen(false).save(to: device)
        XCTAssertNil(try offer("one")["privacyScreen"])
        XCTAssertEqual(try offer("one")["privacyCurtain"] as? Bool, true)
        VVPrivacyChange.startupRecovery.save(to: global)
        VVPrivacyChange.startupRecovery.save(to: device)
        XCTAssertNil(try offer("one")["privacyScreen"])
        XCTAssertNil(try offer("one")["privacyCurtain"])
        XCTAssertEqual(try offer("two")["privacyScreen"] as? Bool, true)
        XCTAssertEqual(try offer("two")["privacyCurtain"] as? Bool, true)
        device.set(.mic, true)
        let mic = try offer("one")
        XCTAssertEqual(mic["supportsDuplexMicVm"] as? Bool, true)
        XCTAssertEqual(mic["requestMicUplink"] as? Bool, true)
    }

    func testCurtainReadbackIsIndependentOfLockAndRecoveryNeedsAnActiveRoute() {
        let locked = UInt64(1) << 48
        let limited = UInt64(1) << 49
        let known = UInt64(1) << 50
        let visible = UInt64(1) << 51
        let requested = UInt64(1) << 52
        let mismatch = UInt64(1) << 54
        XCTAssertFalse(VVHostPrivacy(UInt64(1) << 53).displayMismatch)
        XCTAssertTrue(VVHostPrivacy(locked | known | mismatch).displayMismatch)
        XCTAssertEqual(VVHostPrivacy(known | visible | mismatch).curtainVisible, true)
        XCTAssertFalse(VVHostPrivacy(0).supported)
        XCTAssertFalse(VVHostPrivacy(locked | limited).canRecover(awaiting: true, route: .lan))
        XCTAssertFalse(VVHostPrivacy(known | visible).canRecover(awaiting: true, route: .lan))
        XCTAssertNil(VVHostPrivacy(locked | visible).curtainVisible)
        let retrying = VVHostPrivacy(locked | known | requested)
        XCTAssertEqual(retrying.curtainVisible, false)
        XCTAssertTrue(retrying.curtainRequested)
        XCTAssertTrue(retrying.canRecover(awaiting: true, route: .meshP2P))
        XCTAssertFalse(retrying.canRecover(awaiting: false, route: .lan))
        XCTAssertFalse(retrying.canRecover(awaiting: true, route: .relayBlocked))
        XCTAssertFalse(retrying.canRecover(awaiting: true, route: .unknown))
        XCTAssertEqual(VVHostPrivacy(known | visible).curtainVisible, true)
        var request = VVStreamSettings()
        XCTAssertTrue(VVHostPrivacy(limited).accepts(request))
        request.privacyCurtain = true
        XCTAssertFalse(VVHostPrivacy(limited).accepts(request))
        request.privacyScreen = true
        XCTAssertFalse(VVHostPrivacy(known | visible).accepts(request))
        XCTAssertTrue(retrying.accepts(request))
    }

    func testConfirmationHoldsOnlyItsOwnPlaybackAndRenewsDeadlineOnce() {
        let gate = VVPrivacyRecovery()
        XCTAssertFalse(gate.holdDeadline())
        gate.begin()
        XCTAssertTrue(gate.holdDeadline())
        XCTAssertTrue(gate.holdDeadline())
        XCTAssertFalse(VVPrivacyRecovery().holdDeadline())
        gate.finish()
        XCTAssertTrue(gate.holdDeadline())
        XCTAssertFalse(gate.holdDeadline())
        gate.finish()
        XCTAssertFalse(gate.holdDeadline())
        gate.restartClock()
        XCTAssertTrue(gate.holdDeadline())
        XCTAssertFalse(gate.holdDeadline())
    }

    func testRelayRequiresEnabledGrantedCustomServerAndRunningMesh() {
        let official = VVMeshConfig.officialSeed
        let custom = "udp://example.invalid:11010"
        var cfg = VVMeshConfig(enabled: true, customPeers: official, relayGrants: [official], strictP2POnly: false)
        var status = VVMeshStatus(running: true)
        func allowed(_ tier: VVRouteTier = .relayBlocked) -> Bool {
            cfg.permitsSessionRelay(on: tier, status: status, busy: false)
        }
        XCTAssertFalse(allowed())
        cfg.customPeers = custom
        XCTAssertFalse(allowed())
        cfg.relayGrants.insert(custom)
        XCTAssertTrue(allowed())
        XCTAssertTrue(allowed(.meshP2P))
        XCTAssertFalse(allowed(.lan))
        XCTAssertFalse(allowed(.unknown))
        XCTAssertFalse(cfg.permitsSessionRelay(on: .meshP2P, status: status, busy: true))
        cfg.disabledPeers.insert(custom)
        XCTAssertFalse(allowed())
        cfg.disabledPeers = []
        cfg.strictP2POnly = true
        XCTAssertFalse(allowed())
        cfg.strictP2POnly = false
        status.strict_p2p_only = true
        XCTAssertFalse(allowed())
        status.strict_p2p_only = false
        status.running = false
        XCTAssertFalse(allowed())
    }

    func testMicrophoneRequiresNegotiationAndRejectsLatePermissionResults() {
        let audio = MicrophoneProbe()
        let input = VVInput(client: 0)
        let unsupported = VVLiveMicrophone(player: audio, input: input, requested: true, negotiated: false)
        unsupported.start()
        XCTAssertFalse(unsupported.setRequested(true))
        XCTAssertEqual(unsupported.state, .unavailable)
        let unsolicited = VVLiveMicrophone(player: audio, input: input, requested: false, negotiated: true)
        unsolicited.start()
        XCTAssertFalse(unsolicited.setRequested(true))
        XCTAssertTrue(audio.changes.isEmpty)
        let mic = VVLiveMicrophone(player: audio, input: input, requested: true, negotiated: true)
        mic.setObservation(true)
        mic.start()
        XCTAssertTrue(audio.changes.isEmpty)
        XCTAssertEqual(mic.state, .suspended)
        mic.setObservation(false)
        XCTAssertEqual(mic.state, .requesting)
        let previous = audio.report
        XCTAssertTrue(mic.setRequested(false))
        previous?(.capturing)
        XCTAssertEqual(mic.state, .off)
        XCTAssertTrue(mic.setRequested(true))
        audio.report?(.denied)
        XCTAssertEqual(mic.state, .denied)
        XCTAssertTrue(mic.setRequested(true))
        audio.report?(.capturing)
        XCTAssertEqual(mic.state, .capturing)
        mic.setObservation(true)
        XCTAssertEqual(mic.state, .suspended)
        XCTAssertFalse(mic.setRequested(true))
        mic.setObservation(false)
        let pending = audio.report
        mic.stop()
        pending?(.capturing)
        XCTAssertEqual(mic.state, .off)
        XCTAssertFalse(mic.setRequested(true))
        XCTAssertEqual(audio.changes, [true, false, true, true, false, true, false])
    }

    func testHostRevocationStopsCaptureAndCannotBeUndoneByReturningToForeground() {
        let audio = MicrophoneProbe()
        let input = VVInput(client: 0)
        let mic = VVLiveMicrophone(player: audio, input: input, requested: true, negotiated: true)
        mic.start()
        let report = audio.report
        report?(.capturing)
        XCTAssertEqual(mic.state, .capturing)
        mic.revoke()
        report?(.capturing)
        mic.setObservation(true)
        mic.setObservation(false)
        XCTAssertFalse(mic.negotiated)
        XCTAssertFalse(mic.setRequested(true))
        XCTAssertEqual(mic.state, .unavailable)
        XCTAssertEqual(audio.changes, [true, false])
    }

    func testRequestedMicrophoneDoesNotLookActiveAfterPermissionFailure() {
        func live(_ state: VVMicrophoneState, negotiated: Bool = true) -> VVLiveState {
            VVLiveState(client: 1, privacy: VVHostPrivacy(0), curtainPreference: false,
                        microphone: state, microphoneNegotiated: negotiated)
        }
        XCTAssertFalse(live(.denied).microphoneSwitch(saved: true))
        XCTAssertFalse(live(.failed).microphoneSwitch(saved: true))
        XCTAssertTrue(live(.capturing).microphoneSwitch(saved: false))
        XCTAssertTrue(live(.unavailable, negotiated: false).microphoneSwitch(saved: true))
        XCTAssertFalse(live(.off, negotiated: false).microphoneSwitch(saved: false))
    }
}
