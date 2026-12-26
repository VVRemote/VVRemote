import XCTest
@testable import VVRemote

#if targetEnvironment(simulator)
private final class TestReceiver: VVMediaSink {
    var onStage: ((UInt32, VVVideoStage) -> Void)?
    let videoReceived = XCTestExpectation(description: "VSP video delivery")

    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool {
        XCTAssertEqual(codec, .h264)
        XCTAssertTrue(keyframe)
        XCTAssertEqual(frameID, 1)
        XCTAssertEqual(Data(bytes).base64EncodedString(), avcFixture)
        XCTAssertTrue(VVAccessUnit(bytes, codec: codec)?.randomAccess == true)
        videoReceived.fulfill()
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
        var profile = VVStreamSettings()
        profile.codec = .h264
        profile.audio = false
        try await session.connect(computer, settings: profile, sink: receiver) { error in
            XCTAssertEqual(error as? VVSessionError, .hostDisconnected)
            disconnected.fulfill()
        }
        let packet = try XCTUnwrap(Data(base64Encoded: avcFixture))
        let sent = packet.withUnsafeBytes {
            vv_test_frame(host, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
        }
        XCTAssertGreaterThan(sent, 0)
        await fulfillment(of: [receiver.videoReceived], timeout: 5)
        session.touch(id: 1, phase: 1, x: 0.25, y: 0.75)
        var received = Int32(0)
        for _ in 0..<300 {
            received = vv_test_touch_received(host)
            if received != 0 { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(received, 1)
        session.touch(id: 1, phase: 3, x: 0.25, y: 0.75)
        XCTAssertEqual(vv_test_disconnect(host), 1)
        await fulfillment(of: [disconnected], timeout: 5)
    }
}
#endif
