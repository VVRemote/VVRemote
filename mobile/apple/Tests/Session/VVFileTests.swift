import XCTest
@testable import VVRemote

final class VVFileTests: XCTestCase {
    func testRootsKeepRedirectedFoldersAndDriveLabels() throws {
        let listing = try VVSession.parseDirectoryJSON(#"""
        {"ok":true,"mode":"roots","quick_dirs":[
            {"kind":"desktop","label":"桌面","path":"D:\\Work"},
            {"kind":"documents","label":"文档","path":"D:\\Work"}
        ],"drives":[{"label":"C:","path":"C:\\"}]}
        """#, requestedPath: "")
        XCTAssertEqual(listing.currentPath, "")
        XCTAssertEqual(listing.quickDirs.map(\.label), ["桌面", "文档"])
        XCTAssertNotEqual(listing.quickDirs.first?.id, listing.quickDirs.last?.id)
        XCTAssertEqual(listing.drives.first?.path, "C:\\")
        let empty = try VVSession.parseDirectoryJSON(#"{"ok":true,"mode":"roots","drives":[]}"#, requestedPath: "")
        XCTAssertNotEqual(listing, empty)
    }

    func testRemotePathUsesHostSeparatorsAndRejectsInvalidChildren() throws {
        let listing = try VVSession.parseDirectoryJSON(#"""
        {"ok":true,"mode":"dir","path":"C:\\Work","parent":"C:\\","entries":[
            {"name":"文档","is_dir":true,"size":0,"mtime_ms":100},
            {"name":"video.mov","is_dir":false,"size":4294967297,"mtime_ms":123456789},
            {"name":"..\\escape","is_dir":false,"size":1,"mtime_ms":1},
            {"name":"nul\u0000file","is_dir":false,"size":1,"mtime_ms":1}
        ]}
        """#, requestedPath: "C:\\Work")
        XCTAssertEqual(listing.parentPath, "C:\\")
        XCTAssertEqual(listing.entries.map(\.fullPath), ["C:\\Work\\文档", "C:\\Work\\video.mov"])
        XCTAssertTrue(listing.entries.first?.isDirectory == true)
        XCTAssertEqual(listing.entries.last?.sizeBytes, 4_294_967_297)
        XCTAssertEqual(listing.entries.last?.modifiedMs, 123_456_789)

        let root = try VVSession.parseDirectoryJSON(#"""
        {"ok":true,"mode":"dir","path":"/","entries":[
            {"name":"Users","is_dir":true,"size":0,"mtime_ms":0}
        ]}
        """#, requestedPath: "/")
        XCTAssertEqual(root.entries.first?.fullPath, "/Users")
    }

    func testMissingFolderAndInvalidReplyAreNotEmptyDirectories() {
        for reply in [#"{"ok":false,"error":"directory not found"}"#,
                      #"{"ok":true,"mode":"dir"}"#, "not JSON"] {
            XCTAssertThrowsError(try VVSession.parseDirectoryJSON(reply, requestedPath: "/gone"))
        }
    }

    func testCreateOnlyOneNamedFolder() {
        XCTAssertTrue(VVSession.isFolderName("Team 项目"))
        for name in ["", " ", ".", "..", ".. ", "a/b", "a\\b", "bad\0name", "D:"] {
            XCTAssertFalse(VVSession.isFolderName(name))
        }
    }

    func testUploadSpecTargetsCurrentPathAndSanitizesRelativePaths() throws {
        let json = try XCTUnwrap(VVFileTransfer.uploadSpecJSON(
            baseDir: "D:\\Projects\\Demo",
            relPath: "Folder/notes.txt",
            batchId: 42,
            batchIdx: 1,
            batchTotal: 3,
            batchDoneBytes: 512,
            batchTotalBytes: 2048,
            batchTitle: "Folder"
        ))
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        XCTAssertEqual(obj["base_dir"] as? String, "D:\\Projects\\Demo")
        XCTAssertEqual(obj["rel_path"] as? String, "Folder/notes.txt")
        XCTAssertEqual(obj["batch_total"] as? Int, 3)

        XCTAssertEqual(VVFileTransfer.sanitizeRelativeComponents("Sub\\Leaf/file.txt"), ["Sub", "Leaf", "file.txt"])
        XCTAssertNil(VVFileTransfer.sanitizeRelativeComponents("../escape.txt"))
        XCTAssertNil(VVFileTransfer.sanitizeRelativeComponents("/abs/path"))
        XCTAssertNil(VVFileTransfer.sanitizeRelativeComponents("C:/drive"))
    }

    func testTransferCancelTokenTransitionsCleanly() {
        let token = VVTransferCancelToken()
        XCTAssertFalse(token.isCancelled)
        token.cancel()
        XCTAssertTrue(token.isCancelled)
    }

    func testClipboardGuardSuppressesHostEchoAndBackgroundReads() {
        var guardState = VVClipboardSyncGuard(initialChangeCount: 10)
        // Host write updates changeCount to 11; same text must not echo back.
        guardState.recordHostWrite("from-host", changeCountAfterWrite: 11)
        XCTAssertNil(guardState.shouldPushLocalChange(
            text: "from-host", changeCount: 11, isActive: true, liveSyncEnabled: true
        ))
        // Even if iOS bumps changeCount again with identical host text, suppress echo.
        XCTAssertNil(guardState.shouldPushLocalChange(
            text: "from-host", changeCount: 12, isActive: true, liveSyncEnabled: true
        ))
        // Backgrounded or live sync disabled must never push.
        XCTAssertNil(guardState.shouldPushLocalChange(
            text: "local-edit", changeCount: 13, isActive: false, liveSyncEnabled: true
        ))
        XCTAssertNil(guardState.shouldPushLocalChange(
            text: "local-edit", changeCount: 13, isActive: true, liveSyncEnabled: false
        ))
        // Returning active with live sync enabled pushes the genuine local edit once.
        XCTAssertEqual(
            guardState.shouldPushLocalChange(
                text: "local-edit", changeCount: 13, isActive: true, liveSyncEnabled: true
            ),
            "local-edit"
        )
        // Same changeCount does not re-send.
        XCTAssertNil(guardState.shouldPushLocalChange(
            text: "local-edit", changeCount: 13, isActive: true, liveSyncEnabled: true
        ))
    }
}
