import XCTest
@testable import VVRemote

#if targetEnvironment(simulator)
private final class WaitingForVideo: VVMediaSink {
    var onStage: ((UInt32, VVVideoStage) -> Void)?

    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool {
        XCTFail("The simulated computer never starts capture")
        return false
    }

    func audio(_ bytes: UnsafeRawBufferPointer, channels: UInt16) {}
}

final class PrivacyLoopTests: XCTestCase {
    func testOnlyCurrentForegroundSessionCanReleaseBeforeFirstPicture() async throws {
        let host = vv_test_start()
        guard host.server != 0 else { return XCTFail("Loopback host failed to start") }
        defer { vv_test_stop(host) }
        XCTAssertEqual(vv_test_privacy_support(host, 1), 0)
        let session = VVSession()
        let computer = try await session.pair(address: "127.0.0.1:\(host.port)", pin: "003141", name: "Loopback")
        defer { try? VVKeychain.update { $0.removeAll { $0.id == computer.id } } }
        defer { session.close() }
        var profile = VVStreamSettings()
        profile.codec = .h264
        profile.privacyScreen = true
        profile.privacyCurtain = true
        try await session.connect(computer, settings: profile, sink: WaitingForVideo()) { error in
            XCTFail("Unexpected disconnect \(error)")
        }
        let client = try XCTUnwrap(session.activeClient(for: computer.id))
        XCTAssertEqual(vv_test_privacy_lock(host), 1)
        XCTAssertEqual(session.liveState?.privacy.locked, true)
        XCTAssertNil(session.liveState?.privacy.curtainVisible)
        for visible in [false, true] {
            XCTAssertEqual(vv_test_report_curtain(host, 1, visible ? 1 : 0), 0)
            for _ in 0..<200 {
                if session.liveState?.privacy.curtainVisible == visible { break }
                try await Task.sleep(for: .milliseconds(10))
            }
            XCTAssertEqual(session.liveState?.privacy.curtainRequested, true)
            XCTAssertEqual(session.liveState?.privacy.curtainVisible, visible)
        }
        XCTAssertFalse(session.beginRecovery(client: client, route: .relayBlocked))
        XCTAssertFalse(session.beginRecovery(client: client &+ 1, route: .lan))
        XCTAssertTrue(session.beginRecovery(client: client, route: .lan))
        session.finishRecovery(client: client) // cancel
        XCTAssertEqual(vv_test_privacy_lock(host), 1)
        let curtain = await session.setPrivacyCurtain(false, client: client)
        XCTAssertFalse(curtain)
        let stale = await session.setPrivacyScreen(false, client: client &+ 1, startupRecovery: true)
        XCTAssertFalse(stale)
        session.setObservation(true)
        let background = await session.setPrivacyScreen(false, client: client, startupRecovery: true)
        XCTAssertFalse(background)
        XCTAssertEqual(vv_test_privacy_lock(host), 1)
        session.setObservation(false)
        XCTAssertTrue(session.beginRecovery(client: client, route: .lan))
        session.finishRecovery(client: client)
        let released = await session.setPrivacyScreen(false, client: client, startupRecovery: true)
        XCTAssertTrue(released)
        XCTAssertEqual(vv_test_privacy_lock(host), 0)
        XCTAssertEqual(session.stream?.currentSettings.privacyScreen, false)
        XCTAssertEqual(session.stream?.currentSettings.privacyCurtain, false)
        XCTAssertFalse(session.beginRecovery(client: client, route: .lan))
        XCTAssertEqual(session.activeClient, client)
        XCTAssertEqual(vv_test_report_curtain(host, 0, 0), 0)
        for _ in 0..<200 {
            if session.liveState?.privacy.curtainVisible == false { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(session.liveState?.privacy.curtainVisible, false)
        XCTAssertEqual(session.liveState?.privacy.curtainRequested, false)
    }

    func testUnsupportedPrivacyDoesNotLaunchUnprotectedOrRevokePairing() async throws {
        let host = vv_test_start()
        guard host.server != 0 else { return XCTFail("Loopback host failed to start") }
        defer { vv_test_stop(host) }
        XCTAssertEqual(vv_test_privacy_support(host, 0), 0)
        let session = VVSession()
        let computer = try await session.pair(address: "127.0.0.1:\(host.port)", pin: "003141", name: "Loopback")
        defer { try? VVKeychain.update { $0.removeAll { $0.id == computer.id } } }
        defer { session.close() }
        var profile = VVStreamSettings()
        profile.codec = .h264
        profile.privacyCurtain = true
        do {
            try await session.connect(computer, settings: profile, sink: WaitingForVideo()) { _ in }
            XCTFail("An unprotected fallback must require a new user decision")
        } catch {
            XCTAssertEqual(error as? VVSessionError, .unavailable)
        }
        XCTAssertNil(session.activeClient)
        let saved = try await session.devices().first { $0.id == computer.id }
        XCTAssertEqual(saved?.requiresPairing, false)
    }
}
#endif
