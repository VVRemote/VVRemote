import XCTest
@testable import VVRemote

final class ControllerTests: XCTestCase {
    func testLetterboxingAndReleaseOutsideVideo() {
        let rect = InputMapping.viewport(frame: CGSize(width: 1920, height: 1080),
                                         in: CGRect(x: 0, y: 0, width: 1024, height: 768))
        XCTAssertEqual(rect, CGRect(x: 0, y: 96, width: 1024, height: 576))
        XCTAssertEqual(InputMapping.project(CGPoint(x: 512, y: 384), in: rect, held: false),
                       CGPoint(x: 0.5, y: 0.5))
        let outside = CGPoint(x: 1030, y: 15)
        XCTAssertNil(InputMapping.project(outside, in: rect, held: false))
        XCTAssertEqual(InputMapping.project(outside, in: rect, held: true), CGPoint(x: 1, y: 0))
        XCTAssertNil(InputMapping.project(.zero, in: .zero, held: true))
        XCTAssertNil(InputMapping.project(CGPoint(x: CGFloat.nan, y: 0), in: rect, held: true))
    }

    func testPortraitAndUnusualAspectRatios() {
        let rect = InputMapping.viewport(frame: CGSize(width: 1080, height: 1920),
                                         in: CGRect(x: 12, y: 24, width: 1024, height: 768))
        XCTAssertEqual(rect, CGRect(x: 308, y: 24, width: 432, height: 768))
        XCTAssertNil(InputMapping.project(CGPoint(x: 100, y: 400), in: rect, held: false))
        XCTAssertEqual(InputMapping.project(CGPoint(x: 308, y: 792), in: rect, held: false),
                       CGPoint(x: 0, y: 1))
    }

    func testKeyEdgesRetainExtendedFlags() {
        XCTAssertEqual(InputMapping.key(4), 0x41)
        XCTAssertEqual(InputMapping.key(29), 0x5A)
        XCTAssertEqual(InputMapping.key(39), 0x30)
        XCTAssertEqual(InputMapping.key(40), 0x0D)
        XCTAssertEqual(InputMapping.key(88), 0x10D)
        XCTAssertEqual(InputMapping.key(72), 0x213)
        XCTAssertEqual(InputMapping.key(224), 0xA2)
        XCTAssertEqual(InputMapping.key(228), 0x1A3)
        XCTAssertNil(InputMapping.key(0))
    }

    func testTrackpadMotionScalesToViewport() {
        let rect = CGRect(x: 100, y: 20, width: 1000, height: 500)
        let moved = InputMapping.moved(CGPoint(x: 0.5, y: 0.5), by: CGPoint(x: 100, y: -100), in: rect)
        XCTAssertEqual(moved.x, 0.635, accuracy: 0.00001)
        XCTAssertEqual(moved.y, 0.23, accuracy: 0.00001)
        XCTAssertEqual(InputMapping.moved(moved, by: CGPoint(x: -900, y: 450), in: rect), CGPoint(x: 0, y: 1))
        XCTAssertEqual(InputMapping.moved(moved, by: CGPoint(x: 200, y: 200), in: .zero), moved)
    }

    func testSettingsRespectDisplayAndDecoder() throws {
        let suite = "VVRemoteTests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let initial = StreamProfile.read(from: defaults, maxFPS: 120, hevc: true)
        XCTAssertEqual(initial.fps, 60)
        XCTAssertEqual(initial.bitrateKbps, 30_000)
        XCTAssertTrue(initial.audio)
        XCTAssertNil(initial.codec)
        defaults.set("2732×2048", forKey: "video.size")
        defaults.set(120, forKey: "video.rate")
        defaults.set(75, forKey: "video.mbps")
        defaults.set("hevc", forKey: "video.codec")
        defaults.set(true, forKey: "video.virtual")
        defaults.set(false, forKey: "audio.enabled")
        let clipped = StreamProfile.read(from: defaults, maxFPS: 60, hevc: false)
        XCTAssertEqual(clipped.fps, 60)
        XCTAssertEqual(clipped.bitrateKbps, 75_000)
        XCTAssertNil(clipped.codec)
        let requested = StreamProfile.read(from: defaults, maxFPS: 120, hevc: true)
        XCTAssertEqual([requested.width, requested.height, requested.fps], [2732, 2048, 120])
        XCTAssertEqual(requested.codec, .hevc)
        XCTAssertTrue(requested.virtualDisplay)
        XCTAssertFalse(requested.audio)
    }

    @MainActor func testInvitationPreviewUsesTheVerifiedEndpointParser() async {
        let fp = String(repeating: "a", count: 64)
        let host = "192.0.2.1:47999"
        let invite = "vsp://pair?host=\(host)&fp=\(fp)&token=\(UUID().uuidString)"
        XCTAssertEqual(PairComputer.invitedHost(invite), host)
        XCTAssertNil(PairComputer.invitedHost(invite + "&host=another.example"))
        XCTAssertNil(PairComputer.invitedHost("https://example.com"))
        XCTAssertNil(PairComputer.invitedHost("vsp://pair?host=\(host)"))
    }
}
