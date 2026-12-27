import XCTest
@testable import VVRemote

final class NetworkDiagnosticsTests: XCTestCase {
    private let row = """
    {"schema":1,"session":"00000000000000ab","sample":3,
     "host":{"route":1,"rtt_us":5432,"tx_kbps":7000,"lost_packets":0},
     "controller":{"route":1,"rtt_us":6001,"jitter_us":0,"dgram_missing":2,
                   "dgram_expected":30,"input_frame_gaps":7,"presentation_drops":1}}
    """

    func testSampleRetainsIndependentTimingGapsAndMissingFields() throws {
        let sample = try XCTUnwrap(VVNetworkSample.decode(row))
        XCTAssertEqual(sample.host.rttMs, 5.432)
        XCTAssertEqual(sample.controller?.rttMs, 6.001)
        XCTAssertEqual(sample.controller?.jitterMs, 0)
        XCTAssertNil(sample.host.jitterMs)
        XCTAssertNil(sample.controller?.rx_kbps)
        XCTAssertEqual(sample.host.lost_packets, 0)
        XCTAssertEqual(sample.controller?.datagramGaps, "2/30")
        XCTAssertEqual(sample.controller?.input_frame_gaps, 7)
        XCTAssertEqual(sample.controller?.presentation_drops, 1)
        XCTAssertNil(VVNetworkSample.decode(row.replacingOccurrences(of: "\"schema\":1", with: "\"schema\":2")))
        let missing = #"{"schema":1,"session":"a","sample":1,"host":{"route":-1,"rtt_us":0},"controller":null}"#
        let partial = try XCTUnwrap(VVNetworkSample.decode(missing))
        XCTAssertNil(partial.controller)
        XCTAssertNil(partial.host.rttMs)
        XCTAssertEqual(partial.host.tier, .unknown)
    }

    func testStartupMappingWaitUsesTheControllerSampleAndNeverReplacesRTT() throws {
        let startup = #""p2p_startup":{"stun_us":23001,"mapping_source":1,"warmed":true},"route":1"#
        let source = row.replacingOccurrences(of: #""route":1"#, with: startup)
        let sample = try XCTUnwrap(VVNetworkSample.decode(source))
        let timing = try XCTUnwrap(sample.controller?.p2p_startup)
        XCTAssertEqual(timing.mappingWaitMs, 23.001)
        XCTAssertEqual(timing.mapping_source, 1)
        XCTAssertEqual(timing.warmed, true)
        XCTAssertEqual(sample.controller?.rttMs, 6.001)
        XCTAssertNil(VVNetworkSample.decode(row)?.controller?.p2p_startup)
        let absent = source.replacingOccurrences(of: "23001", with: "null")
        XCTAssertNil(VVNetworkSample.decode(absent)?.controller?.p2p_startup?.mappingWaitMs)
    }

    func testPresentationModeRequiresTheNegotiatedPlanAndASupportedRenderer() {
        var sample = VVStreamMetrics()
        XCTAssertEqual(sample.compositorLabel, "AVSampleBuffer")
        sample.performancePlan = 0x40
        XCTAssertEqual(sample.compositorLabel, "Metal VDP1")
        sample.performancePlan = 0x80
        XCTAssertEqual(sample.compositorLabel, "Metal")
        sample.hdrActive = true
        XCTAssertEqual(sample.compositorLabel, "AVSampleBuffer")
        sample.hdrActive = false
        sample.clientOptions = 7
        XCTAssertEqual(sample.compositorLabel, "AVSampleBuffer")
    }

    func testDiagnosticsFollowTheHostAndExpireOnClientReplacement() throws {
        var state = VVNetworkDiagnostics()
        state.observe(client: 8, sample: nil)
        XCTAssertFalse(state.isOn)
        let value = try XCTUnwrap(VVNetworkSample.decode(row))
        state.observe(client: 8, sample: value)
        XCTAssertTrue(state.isOn)
        XCTAssertTrue(state.hasHistory)
        state.observe(client: 8, sample: nil)
        XCTAssertFalse(state.isOn)
        XCTAssertTrue(state.hasHistory)
        let ticket = try XCTUnwrap(state.request(client: 8, enabled: true))
        state.observe(client: 9, sample: nil)
        state.complete(ticket, accepted: true)
        XCTAssertFalse(state.isOn)
        XCTAssertFalse(state.hasHistory)
        XCTAssertFalse(state.busy)
    }

    func testClosingHUDDuringEnableAndRejectionNeverForceOn() throws {
        var state = VVNetworkDiagnostics()
        let start = try XCTUnwrap(state.request(client: 4, enabled: true))
        let stop = try XCTUnwrap(state.request(client: 4, enabled: false))
        state.complete(start, accepted: true)
        XCTAssertFalse(state.isOn)
        XCTAssertTrue(state.busy)
        state.complete(stop, accepted: true)
        XCTAssertFalse(state.isOn)
        let retry = try XCTUnwrap(state.request(client: 4, enabled: true))
        state.complete(retry, accepted: false)
        XCTAssertFalse(state.isOn)
        XCTAssertTrue(state.failed)
    }

    func testPairedLatencyOnlyUsesMatchingDirectSources() {
        let key = String(repeating: "a3", count: 32)
        var device = VVDevice(id: key, address: "192.0.2.1:47999", name: "Test", meshAddress: "10.144.1.2:47999")
        var lan = VVLanHost(id: key, name: "Test", ip: "192.0.2.1", quicPort: 47999,
                            virtualDisplayCapable: false, responseUs: 1789)
        let unrelated = VVLanHost(id: String(repeating: "f0", count: 32), name: lan.name,
                                  ip: lan.ip, quicPort: lan.quicPort, virtualDisplayCapable: false, responseUs: 10)
        var mesh = VVMeshStatus()
        mesh.running = true
        mesh.server_rtt_us = ["gateway": 500]
        func peer(_ kind: String, _ us: UInt64?) -> VVMeshPeer {
            VVMeshPeer(peer_id: 3, hostname: device.name, virtual_ipv4: "10.144.1.2",
                       ula_endpoint: nil, route_kind: kind, rtt_us: us, tunnel_proto: nil)
        }
        func resolve(_ discovery: [VVLanHost]) -> VVPairedRoute {
            VVPairedRoute(device: device, discovered: discovery, mesh: mesh)
        }
        XCTAssertNil(resolve([unrelated]).directMs)
        mesh.reachable_peers = [peer("Relay", 4000)]
        XCTAssertEqual(resolve([]).tier, .meshRelay)
        XCTAssertNil(resolve([]).directMs)
        mesh.reachable_peers = [peer("Direct", 0)]
        XCTAssertNil(resolve([]).directMs)
        mesh.reachable_peers = [peer("Direct", 6421)]
        XCTAssertEqual(resolve([unrelated]).directMs, 6.421)
        XCTAssertEqual(resolve([lan]).directMs, 1.789)
        let previous = lan
        lan.responseUs = 1100
        XCTAssertTrue(lan.sameRoute(as: previous))
        XCTAssertFalse(lan.sameRoute(as: unrelated))
        device.requiresPairing = true
        XCTAssertNil(resolve([lan]).directMs)
        XCTAssertEqual(resolve([lan]).tier, .unknown)
    }
}
