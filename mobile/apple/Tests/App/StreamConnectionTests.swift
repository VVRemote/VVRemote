import Combine
import XCTest
@testable import VVRemote

final class StreamConnectionTests: XCTestCase {
    @MainActor func testLiveMetricsUpdatesDoNotPublishOnStreamConnection() {
        let connection = StreamConnection(relayPermitted: { _ in false })
        var connectionChanges = 0
        var metricsChanges = 0
        var cancellables: Set<AnyCancellable> = []

        connection.objectWillChange
            .sink { connectionChanges += 1 }
            .store(in: &cancellables)
        connection.metricsStore.objectWillChange
            .sink { metricsChanges += 1 }
            .store(in: &cancellables)

        for tick in 0..<10 {
            var sample = VVStreamMetrics()
            sample.presentedFPS = 55.0 + Double(tick)
            sample.rttMs = 10.0 + Double(tick) * 0.5
            sample.clientDecodeMs = 1.2 + Double(tick) * 0.1
            connection.handleMetrics(sample)
        }

        XCTAssertEqual(connectionChanges, 0)
        XCTAssertEqual(metricsChanges, 10)
        XCTAssertEqual(connection.metricsStore.metrics.presentedFPS, 64.0, accuracy: 1e-6)
        XCTAssertEqual(connection.metricsStore.metrics.rttMs ?? 0, 14.5, accuracy: 1e-6)
        XCTAssertEqual(connection.metricsStore.metrics.clientDecodeMs, 2.1, accuracy: 1e-6)
    }

    @MainActor func testCapabilityTransitionsPublishOnceAndUpdateRelayConsentPrompt() {
        let connection = StreamConnection(relayPermitted: { _ in true })
        var connectionChanges = 0
        var cancellables: Set<AnyCancellable> = []

        connection.objectWillChange
            .sink { connectionChanges += 1 }
            .store(in: &cancellables)

        XCTAssertFalse(connection.relayConsentPrompt)

        var sample = VVStreamMetrics()
        sample.routeTier = .relayBlocked
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 1)
        XCTAssertEqual(connection.capabilities.routeTier, .relayBlocked)
        XCTAssertTrue(connection.relayConsentPrompt)

        // Live telemetry changes with identical capabilities must not re-publish StreamConnection.
        sample.presentedFPS = 119.5
        sample.rttMs = 18.2
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 1)
        XCTAssertTrue(connection.relayConsentPrompt)

        sample.routeTier = .lan
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 2)
        XCTAssertEqual(connection.capabilities.routeTier, .lan)
        XCTAssertFalse(connection.relayConsentPrompt)

        sample.privacyScreenActive = true
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 3)
        XCTAssertTrue(connection.capabilities.privacyScreenActive)

        sample.virtualDisplayCapable = true
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 4)
        XCTAssertTrue(connection.capabilities.virtualDisplayCapable)

        sample.codec = .hevc
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 5)
        XCTAssertEqual(connection.capabilities.codec, .hevc)

        sample.targetFPS = 120
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 6)
        XCTAssertEqual(connection.capabilities.targetFPS, 120)

        sample.performancePlan = (UInt64(1) << 56) | (UInt64(0x05) << 48)
        connection.handleMetrics(sample)
        XCTAssertEqual(connectionChanges, 7)
        XCTAssertEqual(connection.capabilities.supportedExperimentsMask, 0x05)

        // Reconnect reset clears capabilities once and is idempotent on repeat.
        connection.handleMetrics(VVStreamMetrics())
        XCTAssertEqual(connectionChanges, 8)
        XCTAssertEqual(connection.capabilities, StreamCapabilities())
        XCTAssertFalse(connection.relayConsentPrompt)

        connection.handleMetrics(VVStreamMetrics())
        XCTAssertEqual(connectionChanges, 8)

        let relayDisabled = StreamConnection(relayPermitted: { _ in false })
        var blocked = VVStreamMetrics()
        blocked.routeTier = .relayBlocked
        relayDisabled.handleMetrics(blocked)
        XCTAssertEqual(relayDisabled.capabilities.routeTier, .relayBlocked)
        XCTAssertFalse(relayDisabled.relayConsentPrompt)
    }
}
