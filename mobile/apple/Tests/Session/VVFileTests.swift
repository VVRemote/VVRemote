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
}
