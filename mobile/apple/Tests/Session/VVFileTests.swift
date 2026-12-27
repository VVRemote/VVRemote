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

    func testStandaloneFileSessionCacheReusesHandleRetriesOnceAndClosesOnTeardown() throws {
        var nextHandle: UInt64 = 100
        var connectCalls: [(UInt64, String, String)] = []
        var listCalls: [(UInt64, String)] = []
        var closedHandles: [UInt64] = []
        var failHandle: UInt64?

        let bridge = VVFileBridge(
            connectAny: { identity, candidatesJSON, hostKey in
                connectCalls.append((identity, candidatesJSON, hostKey))
                nextHandle += 1
                return nextHandle
            },
            listJSON: { handle, streaming, path in
                XCTAssertEqual(streaming, 0)
                listCalls.append((handle, path))
                if handle == failHandle { return nil }
                if path.isEmpty {
                    return #"{"ok":true,"mode":"roots","drives":[{"label":"C:","path":"C:\\"}]}"#
                }
                return #"{"ok":true,"mode":"dir","path":"C:\\Work","parent":"C:\\","entries":[]}"#
            },
            close: { handle in
                closedHandles.append(handle)
            }
        )

        var cache: VVStandaloneFileSessionCache? = VVStandaloneFileSessionCache(bridge: bridge)
        let deviceID = String(repeating: "a1", count: 32)
        let candidates = ["10.144.8.2:47999", "192.168.1.5:47999"]
        var openCount = 0
        var destroyCount = 0

        let first = try cache!.listDirectory(
            deviceID: deviceID, candidates: candidates, path: "",
            openIdentity: { openCount += 1; return 7 },
            destroyIdentity: { _ in destroyCount += 1 }
        )
        XCTAssertEqual(first.mode, "roots")
        XCTAssertEqual(connectCalls.count, 1)
        XCTAssertEqual(connectCalls[0].1, #"["10.144.8.2:47999","192.168.1.5:47999"]"#)

        // Consecutive folder taps reuse the cached handle with zero new handshakes.
        let second = try cache!.listDirectory(
            deviceID: deviceID, candidates: candidates, path: "C:\\Work",
            openIdentity: { openCount += 1; return 7 },
            destroyIdentity: { _ in destroyCount += 1 }
        )
        XCTAssertEqual(second.currentPath, "C:\\Work")
        XCTAssertEqual(connectCalls.count, 1)
        XCTAssertEqual(listCalls.map(\.0), [101, 101])
        XCTAssertEqual(openCount, 1)
        XCTAssertEqual(destroyCount, 1)

        // Simulate a stale/broken transport on handle 101: invalidates and reconnects once.
        failHandle = 101
        let recovered = try cache!.listDirectory(
            deviceID: deviceID, candidates: candidates, path: "C:\\Work",
            openIdentity: { openCount += 1; return 8 },
            destroyIdentity: { _ in destroyCount += 1 }
        )
        XCTAssertEqual(recovered.currentPath, "C:\\Work")
        XCTAssertEqual(connectCalls.count, 2)
        XCTAssertEqual(closedHandles, [101])
        XCTAssertEqual(cache!.cachedHandle(for: deviceID), 102)

        // Teardown (deinit) closes the remaining cached handle via vv_file_close.
        cache = nil
        XCTAssertEqual(closedHandles, [101, 102])
    }
}
