import XCTest
@testable import VVRemote

/// No system pasteboard or real host is involved.
final class ClipboardTests: XCTestCase {
    func testMarkedSecretsDiagnosticItemsAndOwnWritesNeverAutoSend() {
        let plain = "public.utf8-plain-text"
        XCTAssertTrue(VVClipboardPolicy.permits(types: [plain], count: 1, automatic: true))
        XCTAssertFalse(VVClipboardPolicy.permits(types: [plain], count: 2, automatic: true))
        for type in ["org.nspasteboard.ConcealedType", "com.agilebits.onepassword",
                     VVClipboardPolicy.localOnly, "org.nspasteboard.TransientType"] {
            XCTAssertFalse(VVClipboardPolicy.permits(types: [plain, type], count: 1, automatic: false))
            XCTAssertFalse(VVClipboardPolicy.permits(types: [plain, type], count: 1, automatic: true))
        }
        for type in [VVClipboardPolicy.received, "public.png", "arbitrary.custom"] {
            XCTAssertFalse(VVClipboardPolicy.permits(types: [plain, type], count: 1, automatic: true))
        }
    }

    func testPlainTextBoundaryAndSensitivePatterns() {
        XCTAssertTrue(VVClipboardPolicy.automatic("示例文本\nhello"))
        XCTAssertTrue(VVClipboardPolicy.valid(String(repeating: "🟢", count: 65_536)))
        XCTAssertFalse(VVClipboardPolicy.valid(String(repeating: "🟢", count: 65_537)))
        for value in ["", " ", "\0", "123456", "密码示例", "password:", "Bearer sample", "vsp://pair"] {
            XCTAssertFalse(VVClipboardPolicy.automatic(value))
        }
    }

    func testNoInitialSendNoDuplicateDeliveryAndNoDelayedEcho() {
        var policy = VVClipboardPolicy(baseline: 77)
        XCTAssertFalse(policy.changed(77))
        XCTAssertTrue(policy.changed(78))
        XCTAssertFalse(policy.changed(78))
        policy.sent("one", now: 5)
        policy.sent("two", now: 5.1)
        XCTAssertFalse(policy.accepts("one", now: 6))
        XCTAssertTrue(policy.accepts("remote", now: 6))
        XCTAssertFalse(policy.accepts("two", now: 7))
        policy.sent("new copy", now: 10)
        XCTAssertTrue(policy.accepts("new copy", now: 16))
    }

    func testSendingNeedsItsOwnChoiceEvenAfterAReceiveOnlyUpgrade() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let first = VVDeviceOptions("first", defaults: defaults)
        let second = VVDeviceOptions("second", defaults: defaults)
        defaults.set(true, forKey: "clipboard.sync")
        XCTAssertTrue(first.value(.clipboard, false))
        XCTAssertFalse(first.value(.sendClipboard, false))
        first.set(.sendClipboard, true)
        XCTAssertTrue(first.value(.sendClipboard, false))
        XCTAssertFalse(second.value(.sendClipboard, false))
        first.follow([.sendClipboard])
        XCTAssertFalse(first.value(.sendClipboard, false))
    }

    func testClosedAndMissingClientsCannotSendOrFetch() {
        let session = VVSession()
        let missing = VVClipboardChannel(session, target: .stream(peer: "test", client: nil))
        XCTAssertFalse(missing.active)
        XCTAssertThrowsError(try missing.exchange(nil))
        XCTAssertThrowsError(try missing.exchange("data"))
        let inactive = VVClipboardChannel(session, target: .standalone(peer: "invalid"))
        inactive.stop()
        XCTAssertFalse(inactive.active)
        XCTAssertThrowsError(try inactive.exchange(nil))
    }
}
