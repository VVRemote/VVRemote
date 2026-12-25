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
        for raw in [uri + "&host=other", uri + "&fp=" + key, uri + "&token=other",
                    uri.replacingOccurrences(of: "vsp:", with: "https:"),
                    uri.replacingOccurrences(of: key, with: "123"),
                    uri.replacingOccurrences(of: "desktop.local", with: "a%00b")] {
            XCTAssertThrowsError(try VVEnrollment(uri: raw))
        }
    }

    func testNegotiationAndAppleOutputCapabilities() throws {
        var settings = VVStreamSettings()
        func offer(_ hevc: Bool) throws -> [String: Any] {
            let data = Data(try settings.catalog(supportsHEVC: hevc).utf8)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }
        let automatic = try offer(true)
        XCTAssertEqual(automatic["desktopOptions"] as? Int, 16)
        XCTAssertEqual(automatic["preferredCodec"] as? String, "auto")
        XCTAssertEqual(automatic["preferLocalCursorChannel"] as? Bool, false)
        XCTAssertEqual(automatic["requestHdr10"] as? Bool, false)
        XCTAssertEqual(automatic["requestMicUplink"] as? Bool, false)
        XCTAssertEqual(automatic["audioOutputMode"] as? Int, 0)
        XCTAssertEqual((automatic["videoProfiles"] as? [[String: Int]])?.count, 2)
        XCTAssertEqual((try offer(false)["videoProfiles"] as? [[String: Int]])?.count, 1)
        settings.codec = .hevc
        XCTAssertThrowsError(try offer(false))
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
        XCTAssertThrowsError(try VVCodec(negotiated: 3))
    }
}
