import Combine
import Foundation
import Network
import XCTest
@testable import VVRemote

final class VVMeshTests: XCTestCase {
    func testPairedUnicastUsesOnlyKnownOnLinkHosts() {
        let known = ["192.168.7.10:47999", "192.168.7.10", "192.168.7.11",
                     "192.168.7.0", "192.168.7.1", "192.168.7.255", "192.168.8.10",
                     "192.168.7.256", "192.168.7.10:0", "[::1]:47999", "host.local"]
        XCTAssertEqual(VVLanDiscovery.pairedTargets(known, local: 0xc0a80701, mask: 0xffffff00),
                       ["192.168.7.10", "192.168.7.11"])
        XCTAssertTrue(VVLanDiscovery.pairedTargets(["10.144.1.3", "10.126.1.4"],
                                                  local: 0x0a000001, mask: 0xff000000).isEmpty)
        XCTAssertTrue(VVLanDiscovery.pairedTargets(known, local: 0xc0a80701, mask: 0).isEmpty)
    }

    func testLinkPermissionsArePerCustomServerAndNeverIncludeOfficialSeed() throws {
        let official = VVMeshConfig.officialSeed
        XCTAssertFalse(official.isEmpty)
        let alias = official.replacingOccurrences(of: "udp://", with: "tcp://") + "/"
        XCTAssertNil(VVMeshConfig.normalizePeerURI(official.replacingOccurrences(of: "udp://", with: "wss://")))
        let first = "udp://first.example:11010", second = "wss://second.example:11010"
        var cfg = VVMeshConfig()
        cfg.enabled = true
        cfg.networkName = "mesh"
        cfg.customPeers = [official, alias, first, second].joined(separator: ", ")
        cfg.relayGrants = [official, alias, first]
        cfg.strictP2POnly = false
        XCTAssertEqual(cfg.customAddresses, [first, second])
        XCTAssertEqual(cfg.resolvedBootstrapPeers(), [official, first, second])
        XCTAssertTrue(cfg.relayAllowed)
        func json(_ cfg: VVMeshConfig) throws -> [String: Any] {
            let bytes = Data(try cfg.pipeConfigJSON(hostname: "tablet").utf8)
            return try XCTUnwrap(try JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        }
        XCTAssertEqual(try json(cfg)["relay_peers"] as? [String], [first])
        cfg.disabledPeers = [first]
        cfg.useOfficialSeed = false
        XCTAssertEqual(try json(cfg)["bootstrap_peers"] as? [String], [second])
        XCTAssertEqual(try json(cfg)["relay_peers"] as? [String], [])
        XCTAssertEqual(try json(cfg)["strict_p2p_only"] as? Bool, true)
        XCTAssertFalse(cfg.relayAllowed)
        cfg.customPeers = second
        cfg.removeMissingRules()
        XCTAssertTrue(cfg.relayGrants.isEmpty && cfg.disabledPeers.isEmpty)
        cfg.customPeers = alias
        XCTAssertThrowsError(try cfg.pipeConfigJSON(hostname: "tablet"))
    }

    func testDesktopInvitationWithFormEncodingRestoresReadOnlySeed() throws {
        let fp = String(repeating: "a0", count: 32)
        let token = String(repeating: "d4", count: 16)
        let uri = "vsp://pair?host=example.org%3A47999&fp=\(fp)&token=\(token)&mesh=10.144.7.2" +
            "&room=studio+room&secret=a%2Bb+c&peers=wss%3A%2F%2Fcustom.example%3A11010%2C+" +
            VVMeshConfig.officialSeed
        let invitation = try XCTUnwrap(try VVMeshInvitation.parse(uri))
        XCTAssertEqual(invitation.room, "studio room")
        XCTAssertEqual(invitation.secret, "a+b c")
        let applied = invitation.appliedConfig()
        XCTAssertEqual(applied.customPeers, "wss://custom.example:11010")
        XCTAssertTrue(applied.useOfficialSeed)
        XCTAssertTrue(invitation.matches(applied))
        XCTAssertFalse(applied.relayAllowed)
        XCTAssertFalse(invitation.cleanRequestURI.contains("room"))
        XCTAssertThrowsError(try VVMeshInvitation.parse(uri + "&room=duplicate"))
    }

    func testDisplayUsesTopologyAndNotMeteredMediaCost() throws {
        let payload = """
        {"running":true,"bootstrap_connected":true,"connected_server_count":1,
         "server_rtt_us":{"udp://node.example:11010":2040},"local_virtual_ipv4":"10.144.1.1/16",
         "my_peer_id":1,"strict_p2p_only":true,"stun_nat_type":"","error_msg":"",
         "reachable_peers":[
          {"peer_id":2,"hostname":"Mac","virtual_ipv4":"10.144.1.2","route_kind":"Direct","cost":2},
          {"peer_id":3,"hostname":"PC","virtual_ipv4":"10.144.1.3","route_kind":"Relay","cost":2},
          {"peer_id":4,"hostname":"PC","virtual_ipv4":"10.144.1.4","route_kind":"Unknown","cost":2}]}
        """
        let status = try JSONDecoder().decode(VVMeshStatus.self, from: Data(payload.utf8))
        XCTAssertEqual(status.server_rtt_us["udp://node.example:11010"], 2040)
        XCTAssertEqual(status.reachable_peers.map(\.isDirect), [true, false, false])
        XCTAssertEqual(status.reachable_peers.map(\.isRelay), [false, true, false])
    }

    func testSameNameUploadsDoNotOverwriteOrDeleteOneAnother() throws {
        let src = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: src) }
        try Data([1]).write(to: src)
        let first = try VVFileStaging.copy(src)
        defer { VVFileStaging.discard(first) }
        try Data([2]).write(to: src)
        let second = try VVFileStaging.copy(src)
        defer { VVFileStaging.discard(second) }
        XCTAssertNotEqual(first, second)
        XCTAssertEqual(first.lastPathComponent, second.lastPathComponent)
        XCTAssertEqual(try Data(contentsOf: first), Data([1]))
        XCTAssertEqual(try Data(contentsOf: second), Data([2]))
    }

    func testInterfaceOrderDoesNotCauseHandover() {
        func signature(_ names: [String]) -> String {
            VVNetworkMonitor.signature(status: .satisfied, interfaces: names, expensive: false, constrained: false)
        }
        XCTAssertEqual(signature(["en0", "en1"]), signature(["en1", "en0"]))
        XCTAssertNotEqual(signature(["en0"]), signature(["pdp_ip0"]))
    }

    func testDecryptsCanonicalRustRelayBundleAndRejectsTampering() throws {
        let rustVector =
            "vsp-relay://enc1/AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHKGBjJIP53e4-M6gfCtMT8TUD-1apjqLi3h1NxFsWKPa5mncDFltYqEJ-tSljqrP5iuPpmRC53soDZfMgp9emTkmGG8Tp_O7UX4aF_c0CzvVQZ6Lwl7AQ6Wzzn2nyna-BFYsR-J1ci_ZafGyNVhbbjCcIb2D-u7pOVJ9rMvgwfWNUmOx8XTzLdGLSVoDo5FYeUZYd7NscK6jjy5P5CNt8i_aAnj7stG6NZNVDGDhMYWM_RjDMf8jYFmPIk3dnQWgAMoA8H6137ulKo9OKLiFCtBnaBMZhUK4cpRw1VL_7P6aD13tK-fT13DD288KcrgiCVDrSa8A11pAmx1y3n9JM5whVQ_X2s5uU4fgfp6PW_-8vxS8FpI2nTNgbAMXobVV0gLYB-UDWM5CTShqGJnVj9Vt5y13_VySq5U_"
        let fp = String(repeating: "a0", count: 32)
        let token = String(repeating: "d4", count: 16)
        let encoded = rustVector.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed)!
        let uri = "vsp://pair?host=example.org%3A47999&fp=\(fp)&token=\(token)&bundle=\(encoded)"
        XCTAssertTrue(VVMeshInvitation.containsMeshParameters(uri))
        let invitation = try XCTUnwrap(try VVMeshInvitation.parse(uri, passphrase: "K7M9-P2Q4-R8T6"))
        XCTAssertEqual(invitation.meshIP, "10.144.8.5")
        XCTAssertEqual(invitation.room, "studio room")
        XCTAssertEqual(invitation.secret, "A+B &#=s3cr3t")
        XCTAssertEqual(invitation.servers, ["wss://relay.example:4443", "udp://mesh.example:11010"])
        XCTAssertEqual(invitation.serverPins.first?.server_pubkey_hex, String(repeating: "0123456789abcdef", count: 4))
        XCTAssertFalse(invitation.cleanRequestURI.contains("bundle"))
        XCTAssertFalse(invitation.cleanRequestURI.contains("secret"))
        XCTAssertFalse(invitation.appliedConfig().relayAllowed)

        XCTAssertThrowsError(try VVMeshInvitation.parse(uri))
        XCTAssertThrowsError(try VVMeshInvitation.parse(uri, passphrase: "WRONG-PASS"))
        let tampered = String(rustVector.dropLast()) + (rustVector.hasSuffix("A") ? "B" : "A")
        XCTAssertThrowsError(try VVRelayBundleCodec.decode(tampered, passphrase: "K7M9-P2Q4-R8T6"))
        XCTAssertFalse(VVRelayBundleCodec.isValidServerPubkeyHex(String(repeating: "0123456789ABCDEF", count: 4)))
    }

    @MainActor func testSetPollingActivePausesAndResumesWithImmediateRefresh() async throws {
        var cfg = VVMeshConfig()
        cfg.enabled = true
        let activeStatus = VVMeshStatus(running: true, bootstrap_connected: true, local_virtual_ipv4: "10.144.1.1/16")
        var pollCount = 0
        let service = VVMeshService(config: cfg, pollInterval: 0.03, pollStatus: { completion in
            pollCount += 1
            completion(activeStatus)
        })
        defer { service.setPollingActive(false) }

        XCTAssertFalse(service.isPollingScheduled)
        XCTAssertEqual(pollCount, 0)

        service.setPollingActive(true)
        XCTAssertTrue(service.isPollingScheduled)

        let resumeDeadline = ContinuousClock.now + .seconds(1)
        while pollCount < 2 && ContinuousClock.now < resumeDeadline {
            try await Task.sleep(for: .milliseconds(15))
        }
        XCTAssertGreaterThanOrEqual(pollCount, 2, "setPollingActive(true) should perform an immediate poll and schedule periodic ticks")
        XCTAssertEqual(service.status, activeStatus)

        service.setPollingActive(false)
        XCTAssertFalse(service.isPollingScheduled)
        try await Task.sleep(for: .milliseconds(25))
        let countAfterPause = pollCount
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertEqual(pollCount, countAfterPause, "setPollingActive(false) must stop periodic polling ticks")
    }

    @MainActor func testSetPollingActiveTriggersImmediateRefreshBeforeFirstTimerTick() async throws {
        var cfg = VVMeshConfig()
        cfg.enabled = true
        let activeStatus = VVMeshStatus(running: true, bootstrap_connected: true, local_virtual_ipv4: "10.144.1.1/16")
        var pollCount = 0
        let service = VVMeshService(config: cfg, pollInterval: 60.0, pollStatus: { completion in
            pollCount += 1
            completion(activeStatus)
        })
        defer { service.setPollingActive(false) }

        service.setPollingActive(true)
        XCTAssertTrue(service.isPollingScheduled)

        let deadline = ContinuousClock.now + .seconds(1)
        while pollCount < 1 && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(pollCount, 1)
        XCTAssertEqual(service.status, activeStatus)

        // Repeated activation while already active is a no-op.
        service.setPollingActive(true)
        try await Task.sleep(for: .milliseconds(40))
        XCTAssertEqual(pollCount, 1)
    }

    @MainActor func testSetPollingActiveDoesNotPollWhenDisabled() async throws {
        var cfg = VVMeshConfig()
        cfg.enabled = false
        var pollCount = 0
        let service = VVMeshService(config: cfg, pollInterval: 0.02, pollStatus: { completion in
            pollCount += 1
            completion(VVMeshStatus())
        })
        defer { service.setPollingActive(false) }

        service.setPollingActive(true)
        XCTAssertFalse(service.isPollingScheduled)
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(pollCount, 0)
    }

    @MainActor func testPollOnceDeduplicatesUnchangedStatusEmissions() async {
        var cfg = VVMeshConfig()
        cfg.enabled = true
        let initial = VVMeshStatus(running: true, bootstrap_connected: true, local_virtual_ipv4: "10.144.1.1/16")
        let updated = VVMeshStatus(running: true, bootstrap_connected: true, local_virtual_ipv4: "10.144.1.2/16")
        var currentSnap = initial
        let service = VVMeshService(config: cfg, pollInterval: 2.0, pollStatus: { completion in
            completion(currentSnap)
        })
        var emissions = 0
        let cancellable = service.objectWillChange.sink { _ in
            emissions += 1
        }
        defer { cancellable.cancel() }

        _ = await service.pollOnce()
        XCTAssertEqual(service.status, initial)
        XCTAssertEqual(emissions, 1)

        _ = await service.pollOnce()
        _ = await service.pollOnce()
        XCTAssertEqual(emissions, 1, "Unchanged VVMeshStatus snapshots must not emit objectWillChange")

        currentSnap = updated
        _ = await service.pollOnce()
        XCTAssertEqual(service.status, updated)
        XCTAssertEqual(emissions, 2)
    }

    @MainActor func testActivateOnlyStartsPollingWhenActive() async throws {
        var cfg = VVMeshConfig()
        cfg.enabled = true
        let runningStatus = VVMeshStatus(running: true, bootstrap_connected: true, local_virtual_ipv4: "10.144.1.1/16")
        var pollCount = 0
        let service = VVMeshService(
            config: VVMeshConfig(),
            pollInterval: 0.03,
            pollStatus: { completion in
                pollCount += 1
                completion(runningStatus)
            },
            reconcile: { _, _, completion in
                completion(runningStatus, true)
            }
        )
        defer { service.setPollingActive(false) }

        service.activate(cfg)
        let deadline = ContinuousClock.now + .seconds(1)
        while service.busy && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertFalse(service.busy)
        XCTAssertEqual(service.status, runningStatus)
        XCTAssertFalse(service.isPollingScheduled, "activate(_:) must not start pollTimer while pollingActive is false")
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(pollCount, 0)

        service.setPollingActive(true)
        XCTAssertTrue(service.isPollingScheduled)
        let resumeDeadline = ContinuousClock.now + .seconds(1)
        while pollCount < 1 && ContinuousClock.now < resumeDeadline {
            try await Task.sleep(for: .milliseconds(15))
        }
        XCTAssertGreaterThanOrEqual(pollCount, 1)
    }

    @MainActor func testSuspensionCancelsAnInFlightRefreshAndTimerDoesNotPileUp() async throws {
        var cfg = VVMeshConfig()
        cfg.enabled = true
        var completions: [@Sendable (VVMeshStatus) -> Void] = []
        let service = VVMeshService(config: cfg, pollInterval: 0.02, pollStatus: { completion in
            completions.append(completion)
        })
        service.setPollingActive(true)
        try await Task.sleep(for: .milliseconds(100))
        service.setPollingActive(false)
        XCTAssertEqual(completions.count, 1)
        for finish in completions { finish(VVMeshStatus(running: true)) }
        await Task.yield()
        XCTAssertFalse(service.status.running)
    }
}
