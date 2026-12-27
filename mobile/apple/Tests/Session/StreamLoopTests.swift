import XCTest
@testable import VVRemote

#if targetEnvironment(simulator)
private final class TestReceiver: VVMediaSink {
    var onStage: ((UInt32, VVVideoStage) -> Void)?

    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool {
        XCTAssertEqual(codec, .h264)
        XCTAssertTrue(keyframe)
        XCTAssertEqual(frameID, 1)
        XCTAssertEqual(Data(bytes).base64EncodedString(), avcFixture)
        XCTAssertTrue(VVAccessUnit(bytes, codec: codec)?.randomAccess == true)
        onStage?(frameID, .decoded(microseconds: 500))
        onStage?(frameID, .submitted)
        return true
    }

    func audio(_ bytes: UnsafeRawBufferPointer, channels: UInt16) {
        XCTFail("The stream requested no audio")
    }
}

final class StreamLoopTests: XCTestCase {
    func testSavedIdentityLaunchVideoInputAndHostDisconnect() async throws {
        let host = vv_test_start()
        guard host.server != 0 else { return XCTFail("Failed to start loopback host") }
        defer { vv_test_stop(host) }
        let library = VVSession()
        let computer = try await library.pair(address: "127.0.0.1:\(host.port)", pin: "003141", name: "Loopback")
        defer { try? VVKeychain.update { $0.removeAll { $0.id == computer.id } } }
        let session = VVSession()
        defer { session.close() }
        let saved = try await session.devices()
        XCTAssertTrue(saved.contains(computer))
        let receiver = TestReceiver()
        let disconnected = expectation(description: "explicit host disconnect")
        let healthy = expectation(description: "first picture submitted")
        let recovering = expectation(description: "transport loss triggers recovery")
        let recovered = expectation(description: "new transport submitted its own first frame")
        var restoring = false
        let route = expectation(description: "physical loopback retains LAN bitrate")
        var profile = VVStreamSettings()
        profile.codec = .h264
        profile.audio = false
        let lanLimit = profile.bitrateKbps
        try await session.connect(computer, settings: profile, clipboardSync: true, sink: receiver,
                                  onHealth: { state in
            switch state {
            case .healthy: (restoring ? recovered : healthy).fulfill()
            case .reconnecting(let hostUpdating):
                XCTAssertFalse(hostUpdating)
                restoring = true
                recovering.fulfill()
            case .stalled: break
            }
        }, onRouteTier: { local, kbps in
            XCTAssertTrue(local)
            XCTAssertEqual(kbps, lanLimit)
            if !restoring { route.fulfill() }
        }) { error in
            XCTAssertEqual(error as? VVSessionError, .hostDisconnected)
            disconnected.fulfill()
        }
        let packet = try XCTUnwrap(Data(base64Encoded: avcFixture))
        let sent = packet.withUnsafeBytes {
            vv_test_frame(host, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
        }
        XCTAssertGreaterThan(sent, 0)
        await fulfillment(of: [healthy, route], timeout: 5)
        session.touch(id: 1, phase: 1, x: 0.25, y: 0.75)
        var received = Int32(0)
        for _ in 0..<300 {
            received = vv_test_touch_received(host)
            if received != 0 { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(received, 1)
        session.touch(id: 1, phase: 3, x: 0.25, y: 0.75)

        // Simulate a disappearing transport without a host-side kick. Frame 1 on the
        // replacement transport must not be rejected as a duplicate of the old Frame 1.
        let previous = try XCTUnwrap(session.activeClient)
        vv_drop_abrupt(previous)
        await fulfillment(of: [recovering], timeout: 5)
        for _ in 0..<700 {
            if let next = session.activeClient, next != previous { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        let next = try XCTUnwrap(session.activeClient)
        XCTAssertNotEqual(next, previous)
        let resent = packet.withUnsafeBytes {
            vv_test_frame(host, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
        }
        XCTAssertGreaterThan(resent, 0)
        await fulfillment(of: [recovered], timeout: 5)
        XCTAssertEqual(vv_test_disconnect(host), 1)
        await fulfillment(of: [disconnected], timeout: 5)
        XCTAssertNil(session.activeClient)

        // A sheet opened before a new LAN announcement / explicit denial only writes user fields.
        try VVKeychain.update { devices in
            if let i = devices.firstIndex(where: { $0.id == computer.id }) {
                devices[i].lanAddress = "192.0.2.9:47999"
                devices[i].requiresPairing = true
            }
        }
        var oldEditor = computer
        oldEditor.name = "Renamed"
        try await library.updateDevice(oldEditor)
        let retained = try await library.devices().first { $0.id == computer.id }
        XCTAssertEqual(retained?.name, "Renamed")
        XCTAssertEqual(retained?.lanAddress, "192.0.2.9:47999")
        XCTAssertEqual(retained?.requiresPairing, true)
    }
}
#endif
