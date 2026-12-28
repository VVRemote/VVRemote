import XCTest
@testable import VVRemote

final class SheetFeedbackTests: XCTestCase {
    func testDownloadStatusFormatsFilenameWithoutSandboxPath() {
        let sandboxURL = URL(fileURLWithPath: "/var/mobile/Containers/Data/Application/12345678-ABCD/Documents/Downloads/report.pdf")
        let english = RemoteFilesSheet.savedDownloadMessage(for: sandboxURL, preference: "en")
        XCTAssertTrue(english.contains("report.pdf"), "Expected filename in status: \(english)")
        XCTAssertFalse(english.contains("/var/mobile/"))
        XCTAssertFalse(english.contains("/Documents/Downloads/"))
        XCTAssertEqual(english, "Saved “report.pdf”.")

        let chinese = RemoteFilesSheet.savedDownloadMessage(for: sandboxURL, preference: "zh-Hans")
        XCTAssertTrue(chinese.contains("report.pdf"), "Expected filename in status: \(chinese)")
        XCTAssertFalse(chinese.contains("/var/mobile/"))
        XCTAssertFalse(chinese.contains("/Documents/Downloads/"))
        XCTAssertEqual(chinese, "已保存“report.pdf”。")

        let folderURL = URL(fileURLWithPath: "/var/mobile/Containers/Data/Application/12345678-ABCD/Documents/Downloads/Project Assets/")
        let folderMessage = RemoteFilesSheet.savedDownloadMessage(for: folderURL, preference: "en")
        XCTAssertEqual(folderMessage, "Saved “Project Assets”.")
        XCTAssertFalse(folderMessage.contains("/var/mobile/"))
    }

    func testWakeOnLanFeedbackMapping() {
        let sent = VVWakeFeedback.resolve(macAddress: "AA:BB:CC:DD:EE:FF", sent: true)
        XCTAssertEqual(sent.messageKey, "devices.wakeSent")
        XCTAssertFalse(sent.isError)

        let invalid = VVWakeFeedback.resolve(macAddress: "invalid-mac", sent: false)
        XCTAssertEqual(invalid.messageKey, "devices.invalidMAC")
        XCTAssertTrue(invalid.isError)

        let shortMac = VVWakeFeedback.resolve(macAddress: "AA:BB:CC", sent: false)
        XCTAssertEqual(shortMac.messageKey, "devices.invalidMAC")
        XCTAssertTrue(shortMac.isError)

        let failedColon = VVWakeFeedback.resolve(macAddress: "AA:BB:CC:DD:EE:FF", sent: false)
        XCTAssertEqual(failedColon.messageKey, "devices.wakeFailed")
        XCTAssertTrue(failedColon.isError)

        let failedDash = VVWakeFeedback.resolve(macAddress: "aa-bb-cc-dd-ee-ff", sent: false)
        XCTAssertEqual(failedDash.messageKey, "devices.wakeFailed")
        XCTAssertTrue(failedDash.isError)

        let distinctA = VVWakeFeedback.resolve(macAddress: "AA:BB:CC:DD:EE:FF", sent: true)
        let distinctB = VVWakeFeedback.resolve(macAddress: "AA:BB:CC:DD:EE:FF", sent: true)
        XCTAssertNotEqual(distinctA.id, distinctB.id)
    }
}
