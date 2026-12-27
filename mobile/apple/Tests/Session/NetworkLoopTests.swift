import XCTest
@testable import VVRemote

#if targetEnvironment(simulator)
private final class SilentNetworkReceiver: VVMediaSink {
    var onStage: ((UInt32, VVVideoStage) -> Void)?
    func video(_ bytes: UnsafeRawBufferPointer, codec: VVCodec, frameID: UInt32, keyframe: Bool) -> Bool {
        XCTFail("The loopback host never starts capture")
        return false
    }
    func audio(_ bytes: UnsafeRawBufferPointer, channels: UInt16) {}
}

final class NetworkLoopTests: XCTestCase {
    func testRouteCheckedReconfigurationAndBothEndsOnOneStream() async throws {
        let host = vv_test_start()
        guard host.server != 0 else { return XCTFail("Loopback host failed to start") }
        defer { vv_test_stop(host) }
        let session = VVSession()
        let computer = try await session.pair(address: "127.0.0.1:\(host.port)", pin: "003141", name: "Loopback")
        defer { try? VVKeychain.update { $0.removeAll { $0.id == computer.id } } }
        defer { session.close() }
        let suite = "network-loop-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let options = VVDeviceOptions(computer.id, defaults: defaults)
        options.set(.codec, "h264")
        options.set(.size, "1280×720")
        options.set(.rate, 30)
        let settings = StreamProfile.read(from: defaults, maxFPS: 120, hevc: false, deviceID: computer.id)
        let paired = expectation(description: "Both halves of a network sample arrived")
        var seen = false
        session.onMetrics = { metrics in
            guard !seen, let sample = metrics.networkSample, let controller = sample.controller else { return }
            XCTAssertEqual(sample.host.tier, .lan)
            XCTAssertEqual(controller.tier, .lan)
            seen = true
            paired.fulfill()
        }
        try await session.connect(computer, settings: settings, sink: SilentNetworkReceiver()) { error in
            XCTFail("Unexpected disconnect \(error)")
        }
        let client = try XCTUnwrap(session.activeClient(for: computer.id))
        XCTAssertNil(VVNetworkSample.read(client, full: false))
        func edit(_ tier: VVRouteTier) -> VVLiveVideo {
            VVLiveVideo(tier: tier, size: "1920×1080", rate: 60, mbps: 10,
                        native: CGSize(width: 1920, height: 1080), maximumFPS: 120)
        }
        let stale = await session.applyVideo(edit(.lan), client: client &+ 1)
        let wrongRoute = await session.applyVideo(edit(.meshRelay), client: client)
        XCTAssertFalse(stale)
        XCTAssertFalse(wrongRoute)
        XCTAssertEqual(session.stream?.currentTargetFPS, 30)
        let changed = await session.applyVideo(edit(.lan), client: client)
        XCTAssertTrue(changed)
        XCTAssertEqual(session.stream?.currentTargetFPS, 60)
        XCTAssertEqual(session.stream?.currentSettings.width, 1920)
        let started = expectation(description: "Diagnostics acknowledged")
        session.setObservability(true, client: client) { ok in
            XCTAssertTrue(ok)
            started.fulfill()
        }
        await fulfillment(of: [started, paired], timeout: 5)
        let stopped = expectation(description: "Stopped diagnostics")
        session.setObservability(false, client: client) { ok in
            XCTAssertTrue(ok)
            stopped.fulfill()
        }
        await fulfillment(of: [stopped], timeout: 2)
        let history = try XCTUnwrap(VVNetworkSample.read(client, full: true))
        XCTAssertFalse(history.contains("127.0.0.1"))
        XCTAssertFalse(history.contains(computer.id))
        XCTAssertEqual(session.activeClient, client)
    }
}
#endif
