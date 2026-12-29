import XCTest
@testable import VVRemote

final class PlaybackLinkTests: XCTestCase {
    func testStillDesktopDoesNotImplyLossOrFirstPicture() {
        var link = VVPlaybackLink()
        XCTAssertFalse(link.observe(.receivedMedia))
        XCTAssertFalse(link.observe(.wait(0, now: 3_000_000_000)))
        XCTAssertNil(link.health)
        XCTAssertFalse(link.submitted)
        XCTAssertFalse(link.observe(.submitted))
        XCTAssertTrue(link.submitted)
        for second in UInt64(4)...30 {
            XCTAssertFalse(link.observe(.wait(0, now: second * 1_000_000_000)))
            XCTAssertEqual(link.health, .healthy)
        }
    }

    func testRecoveryWithoutNewFramesClearsStallAndBoundsRepair() {
        var link = VVPlaybackLink()
        XCTAssertFalse(link.observe(.submitted))
        XCTAssertTrue(link.observe(.wait(2, now: 3_000_000_000)))
        XCTAssertFalse(link.observe(.wait(2, now: 8_500_000_000)))
        XCTAssertEqual(link.health, .stalled)
        XCTAssertTrue(link.observe(.wait(0, now: 9_000_000_000)))
        XCTAssertEqual(link.health, .healthy)
        XCTAssertFalse(link.observe(.wait(0, now: 10_499_999_999)))
        XCTAssertTrue(link.observe(.wait(0, now: 10_500_000_000)))
        XCTAssertFalse(link.observe(.wait(0, now: 20_000_000_000)))
    }

    func testWakeupAndOldPresentationCannotMaskStallButPatchCanRecover() {
        var link = VVPlaybackLink()
        XCTAssertFalse(link.observe(.submitted))
        XCTAssertTrue(link.observe(.wait(2, now: 3_000_000_000)))
        XCTAssertFalse(link.observe(.submitted))
        XCTAssertFalse(link.observe(.wait(1, now: 4_000_000_000)))
        XCTAssertEqual(link.health, .stalled)
        XCTAssertFalse(link.observe(.receivedMedia))
        XCTAssertEqual(link.health, .healthy)
        XCTAssertFalse(link.observe(.wait(0, now: 7_000_000_000)))
        XCTAssertTrue(link.observe(.wait(2, now: 10_000_000_000)))
        XCTAssertTrue(link.observe(.wait(0, now: 11_000_000_000)))
        XCTAssertFalse(link.observe(.receivedMedia))
        XCTAssertFalse(link.observe(.wait(0, now: 13_000_000_000)))
    }

    func testStartupStillRequiresSubmissionAfterLinkReturns() {
        var link = VVPlaybackLink()
        XCTAssertTrue(link.observe(.wait(2, now: 3_000_000_000)))
        XCTAssertFalse(link.observe(.wait(0, now: 4_000_000_000)))
        XCTAssertFalse(link.observe(.receivedMedia))
        XCTAssertNotEqual(link.health, .healthy)
        XCTAssertFalse(link.submitted)
        XCTAssertFalse(link.observe(.submitted))
        XCTAssertEqual(link.health, .healthy)
    }

    func testTerminalStatusesDoNotLookLikeARecovery() {
        var link = VVPlaybackLink()
        XCTAssertFalse(link.observe(.submitted))
        XCTAssertTrue(link.observe(.wait(2, now: 3_000_000_000)))
        for status in [Int32(-1), -410, -411, -414] {
            XCTAssertFalse(link.observe(.wait(status, now: 10_000_000_000)))
            XCTAssertEqual(link.health, .stalled)
        }
        XCTAssertTrue(VVSessionError.connection(-1).shouldAutoReconnect)
        XCTAssertFalse(VVSessionError.connection(-410).shouldAutoReconnect)
        XCTAssertFalse(VVSessionError.connection(-414).shouldAutoReconnect)
        XCTAssertEqual(VVSessionError.connection(-411), .hostUpdating)
    }
}
