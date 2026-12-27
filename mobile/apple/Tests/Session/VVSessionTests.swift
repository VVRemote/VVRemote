import XCTest
@testable import VVRemote

final class VVSessionTests: XCTestCase {
    func testEndpointNormalization() throws {
        XCTAssertEqual(try VVEnrollment.endpoint(" 192.0.2.1 "), "192.0.2.1:47999")
        XCTAssertEqual(try VVEnrollment.endpoint("mac.local:51111"), "mac.local:51111")
        XCTAssertEqual(try VVEnrollment.endpoint("[2001:db8::2]:5555"), "[2001:db8::2]:5555")
        XCTAssertEqual(try VVEnrollment.endpoint("2001:db8::2"), "[2001:db8::2]:47999")
        for raw in ["", "host:0", "host:65536", "host:1/2", "host:", "bad address",
                    "host\0:123", "host:123:456", "vsp://pair", "name@host", ":123", "[::1]:"] {
            XCTAssertThrowsError(try VVEnrollment.endpoint(raw), raw)
        }
    }

    func testPINOnlyAllowsSixASCIIDigits() throws {
        let valid = try VVEnrollment(address: "host", pin: "000042")
        XCTAssertEqual(valid.address, "host:47999")
        for pin in ["٤٥٦", "1234", "1234567", "wait:123456", "1a3456"] {
            XCTAssertThrowsError(try VVEnrollment(address: "host", pin: pin))
        }
    }

    func testInvitationMustIdentifyOneEndpointAndOneKey() throws {
        let key = String(repeating: "a3", count: 32)
        let uri = "vsp://pair?host=desktop.local%3A47999&fp=\(key)&token=0123456789abcdef0123456789abcdef"
        let valid = try VVEnrollment(uri: uri)
        XCTAssertEqual(valid.address, "desktop.local:47999")
        let upper = try VVEnrollment(uri: "  " + uri.replacingOccurrences(of: "vsp://pair?", with: "VSP://PAIR?") + "\n")
        XCTAssertEqual(upper.address, "desktop.local:47999")
        let meshVirtual = uri.replacingOccurrences(of: "desktop.local%3A47999", with: "10.144.8.5%3A47999")
        XCTAssertEqual(try VVEnrollment(uri: meshVirtual).address, "10.144.8.5:47999")
        for field in ["mesh", "secret", "room", "peers"] {
            XCTAssertThrowsError(try VVEnrollment(uri: uri + "&" + field + "=unexpected"))
        }
        for raw in [uri + "&host=other", uri + "&fp=" + key, uri + "&token=other",
                    uri.replacingOccurrences(of: "vsp:", with: "https:"),
                    uri.replacingOccurrences(of: key, with: "123"),
                    uri.replacingOccurrences(of: "desktop.local", with: "a%00b")] {
            XCTAssertThrowsError(try VVEnrollment(uri: raw))
        }
    }

    func testNegotiationAndAppleOutputCapabilities() throws {
        var settings = VVStreamSettings()
        func offer(_ hevc: Bool, av1: Bool = false) throws -> [String: Any] {
            let data = Data(try settings.catalog(supportsHEVC: hevc, supportsAV1: av1).utf8)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }
        let automatic = try offer(true)
        XCTAssertEqual(automatic["desktopOptions"] as? Int, 16)
        XCTAssertEqual(automatic["preferredCodec"] as? String, "auto")
        XCTAssertEqual((automatic["lanProfile"] as? [String: Int])?["bitrateKbps"], 30_000)
        XCTAssertEqual((automatic["p2pProfile"] as? [String: Int])?["bitrateKbps"], 15_000)
        XCTAssertEqual((automatic["relayProfile"] as? [String: Int])?["bitrateKbps"], 12_000)
        XCTAssertNil(automatic["allowSingleSessionRelay"])
        XCTAssertEqual(automatic["experimentRequests"] as? Int, 0)
        XCTAssertEqual(automatic["preferLocalCursorChannel"] as? Bool, true)
        XCTAssertEqual(automatic["requestHdr10"] as? Bool, false)
        XCTAssertEqual(automatic["requestMicUplink"] as? Bool, false)
        XCTAssertEqual(automatic["audioOutputMode"] as? Int, 0)
        XCTAssertEqual((automatic["videoProfiles"] as? [[String: Int]])?.count, 2)
        XCTAssertEqual((try offer(true, av1: true)["videoProfiles"] as? [[String: Int]])?.count, 3)
        XCTAssertEqual((try offer(false)["videoProfiles"] as? [[String: Int]])?.count, 1)
        settings.codec = .hevc
        XCTAssertThrowsError(try offer(false))
        settings.codec = .av1
        XCTAssertThrowsError(try offer(true, av1: false))
        settings.codec = .h264
        settings.virtualDisplay = true
        settings.audio = false
        let manual = try offer(true)
        XCTAssertEqual(manual["audioOutputMode"] as? Int, 1)
        XCTAssertEqual(manual["requestVirtualDisplay"] as? Bool, true)
        XCTAssertEqual((manual["videoProfiles"] as? [[String: Int]])?.count, 1)
        settings.width = -1
        XCTAssertThrowsError(try offer(true))
    }

    func testOnlyExplicitRejectionRequiresPairing() throws {
        XCTAssertEqual(VVSessionError.connection(-403), .authorizationDenied)
        for code: Int64 in [0, -1, -408, -409, -410, -411, -412] {
            XCTAssertNotEqual(VVSessionError.connection(code), .authorizationDenied)
        }
        XCTAssertEqual(try VVCodec(negotiated: 1), .h264)
        XCTAssertEqual(try VVCodec(negotiated: 2), .hevc)
        XCTAssertEqual(try VVCodec(negotiated: 3), .av1)
        XCTAssertThrowsError(try VVCodec(negotiated: 4))
    }

    func testLanP2PAndConsentUseCoreRouteCodes() {
        let settings = VVStreamSettings()
        XCTAssertEqual(VVRouteTier(rawValue: 0), .lan)
        XCTAssertEqual(VVRouteTier(rawValue: 1), .meshP2P)
        XCTAssertEqual(VVRouteTier(rawValue: 2), .meshRelay)
        XCTAssertEqual(VVRouteTier(rawValue: 3), .relayBlocked)
        XCTAssertTrue(VVStreamSettings.isLikelyLocalAddress("172.20.10.2:47999"))
        XCTAssertTrue(VVStreamSettings.isLikelyLocalAddress("192.168.137.1:47999"))
        XCTAssertFalse(VVStreamSettings.isLikelyLocalAddress("10.144.0.2:47999"))
        XCTAssertFalse(VVStreamSettings.isLikelyLocalAddress("203.0.113.9:47999"))
        XCTAssertEqual(settings.effectiveBitrateKbps(forAddress: "172.20.10.2:47999"), 30_000)
        XCTAssertEqual(settings.effectiveBitrateKbps(forAddress: "203.0.113.9:47999"), 15_000)
        XCTAssertEqual(settings.effectiveBitrateKbps(forAddress: "203.0.113.9:47999", routeCost: 0), 30_000)
        XCTAssertEqual(settings.effectiveBitrateKbps(forAddress: "192.168.1.5:47999", routeCost: 1), 15_000)
    }

    func testFeaturesAreRequestsAndCannotAdvertiseUnsupportedDecoders() throws {
        let originalVDP1 = VVStreamSettings.compositorSupportsVDP1
        defer { VVStreamSettings.compositorSupportsVDP1 = originalVDP1 }

        var settings = VVStreamSettings()
        settings.experimentsMask = 255
        func offer() throws -> [String: Any] {
            let data = Data(try settings.catalog(supportsHEVC: true, supportsAV1: true).utf8)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }

        VVStreamSettings.compositorSupportsVDP1 = false
        var response = try offer()
        XCTAssertEqual(response["desktopOptions"] as? Int, 16)
        XCTAssertEqual(response["experimentRequests"] as? Int, 7)
        XCTAssertNil(response["supportsDesktopPatches"])

        VVStreamSettings.compositorSupportsVDP1 = true
        response = try offer()
        XCTAssertEqual(response["experimentRequests"] as? Int, 0xEF)
        XCTAssertEqual(response["supportsDesktopPatches"] as? Bool, true)

        settings.hdr10 = true
        response = try offer()
        XCTAssertEqual(response["requestHdr10"] as? Bool, true)
        XCTAssertEqual(response["desktopOptions"] as? Int, 0)
        XCTAssertEqual(response["experimentRequests"] as? Int, 7)
        XCTAssertEqual(response["supportsDesktopPatches"] as? Bool, false)
        settings.remoteBitrateKbps = -1
        XCTAssertThrowsError(try offer())

        var metrics = VVStreamMetrics()
        XCTAssertNil(metrics.supportedExperimentsMask)
        metrics.performancePlan = 1 << 56
        XCTAssertEqual(metrics.supportedExperimentsMask, 0)
        metrics.performancePlan |= 0xFF << 48
        XCTAssertEqual(metrics.supportedExperimentsMask, VVStreamSettings.clientExperiments)
    }

    func testDesktopPatchParserHandlesMoveAndDirtyRects() throws {
        var bytes = Data([0x56, 0x44, 0x50, 0x31]) // "VDP1"
        func appendLE<T: FixedWidthInteger>(_ v: T) {
            var le = v.littleEndian
            withUnsafeBytes(of: &le) { bytes.append(contentsOf: $0) }
        }
        appendLE(UInt32(42))   // baseFrameID
        appendLE(UInt16(640))  // canvasWidth
        appendLE(UInt16(480))  // canvasHeight
        appendLE(UInt16(1))    // moveCount
        appendLE(UInt16(1))    // dirtyCount
        // Move rect: src(10,20) -> dst(30,40) size(100x50)
        appendLE(UInt16(10)); appendLE(UInt16(20))
        appendLE(UInt16(30)); appendLE(UInt16(40))
        appendLE(UInt16(100)); appendLE(UInt16(50))
        // Dirty rect: (4,8) 2x2 BGRA (16 bytes)
        appendLE(UInt16(4)); appendLE(UInt16(8))
        appendLE(UInt16(2)); appendLE(UInt16(2))
        appendLE(UInt32(16))
        bytes.append(Data(repeating: 0xAB, count: 16))

        let patch = try XCTUnwrap(VVDesktopPatch.parse(bytes))
        XCTAssertEqual(patch.baseFrameID, 42)
        XCTAssertEqual(patch.canvasWidth, 640)
        XCTAssertEqual(patch.canvasHeight, 480)
        XCTAssertEqual(patch.moves.count, 1)
        XCTAssertEqual(patch.moves[0].dstX, 30)
        XCTAssertEqual(patch.dirtyRects.count, 1)
        XCTAssertEqual(patch.dirtyRects[0].bgraPixels.count, 16)

        // Truncated or wrong magic returns nil
        XCTAssertNil(VVDesktopPatch.parse(bytes.dropLast()))
        var badMagic = bytes
        badMagic[0] = 0x00
        XCTAssertNil(VVDesktopPatch.parse(badMagic))
    }

    func testCandidatesRespectLanAndMeshHintsWithoutDuplicates() {
        let device = VVDevice(id: "id", address: "old.local:47999", name: "test",
                              lanAddress: "new.local", meshAddress: "10.144.8.2:47999")
        XCTAssertEqual(device.candidateAddresses(), ["new.local:47999", "old.local:47999", "10.144.8.2:47999"])
        XCTAssertEqual(device.candidateAddresses(reachableMeshIPs: ["10.144.8.2"]),
                       ["new.local:47999", "10.144.8.2:47999", "old.local:47999"])
        var same = device
        same.address = "new.local:47999"
        XCTAssertEqual(same.candidateAddresses(), ["new.local:47999", "10.144.8.2:47999"])
    }

    func testAutoReconnectPolicyAndNetworkMonitorHints() {
        XCTAssertTrue(VVSessionError.disconnected.shouldAutoReconnect)
        XCTAssertTrue(VVSessionError.unreachable.shouldAutoReconnect)
        XCTAssertTrue(VVSessionError.hostUpdating.shouldAutoReconnect)

        XCTAssertFalse(VVSessionError.hostDisconnected.shouldAutoReconnect)
        XCTAssertFalse(VVSessionError.authorizationDenied.shouldAutoReconnect)
        XCTAssertFalse(VVSessionError.selfConnection.shouldAutoReconnect)
        XCTAssertFalse(VVSessionError.unavailable.shouldAutoReconnect)
        XCTAssertFalse(VVSessionError.firstFrame.shouldAutoReconnect)

        XCTAssertEqual(VVNetworkMonitor.generationHint(epoch: 5, metered: false), 5)
        XCTAssertEqual(VVNetworkMonitor.generationHint(epoch: 5, metered: true), (1 << 63) | 5)
        XCTAssertNotEqual(
            VVNetworkMonitor.signature(status: .satisfied, interfaces: ["en0:wifi"], expensive: false, constrained: false),
            VVNetworkMonitor.signature(status: .satisfied, interfaces: ["pdp_ip0:cellular"], expensive: true, constrained: false)
        )
        XCTAssertEqual(
            VVNetworkMonitor.signature(status: .unsatisfied, interfaces: ["en0:wifi"], expensive: false, constrained: false),
            "unsatisfied"
        )
    }
}
