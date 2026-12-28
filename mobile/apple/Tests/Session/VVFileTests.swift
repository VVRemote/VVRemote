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

    func testBrowserOnlyReusesScopedSessionsAndRetriesAStaleReadOnce() throws {
        let sheet = UUID()
        func scope(_ peer: String, _ epoch: UInt64 = 1) -> VVFileScope {
            let route = VVFileRoute(sheet: sheet, network: epoch, mesh: 1, meshIPs: [], lanConfirmed: false)
            return VVFileScope(route: route, peer: peer, controller: "local", addresses: ["host.local:47999"])
        }
        var statuses: [UInt64: Int32] = [:]
        var opened: UInt64 = 0
        var closed: [UInt64] = []
        let browser = VVFileBrowser(state: { statuses[$0] ?? 1 }, release: { closed.append($0) })
        func open() -> UInt64 { opened += 1; return opened }
        let first = scope("a")
        for _ in 0..<5 {
            XCTAssertEqual(try browser.use(scope: first, listing: true, open: open) { $0 }, 1)
        }
        let read = try browser.use(scope: first, listing: true, open: open) { handle -> UInt64 in
            if handle == 1 {
                statuses[handle] = 0
                throw VVSessionError.disconnected
            }
            return handle
        }
        XCTAssertEqual(read, 2)
        XCTAssertEqual(try browser.use(scope: scope("a", 2), listing: true, open: open) { $0 }, 3)
        XCTAssertEqual(try browser.use(scope: scope("b"), listing: true, open: open) { $0 }, 4)
        browser.close(sheet: UUID())
        XCTAssertEqual(closed, [1, 2, 3])
        statuses[4] = -403
        XCTAssertThrowsError(try browser.use(scope: scope("b"), listing: true, open: open) { $0 }) {
            XCTAssertEqual($0 as? VVSessionError, .authorizationDenied)
        }
        XCTAssertEqual(opened, 4)
        XCTAssertEqual(try browser.use(scope: first, listing: true, open: open) { $0 }, 5)
        XCTAssertThrowsError(try browser.use(scope: first, listing: false, open: open) { handle -> Int in
            statuses[handle] = 0
            throw VVSessionError.disconnected
        })
        XCTAssertEqual(opened, 5)
        XCTAssertEqual(try browser.use(scope: first, listing: true, open: open) { $0 }, 6)
        browser.close(sheet: sheet)
        browser.close()
        XCTAssertEqual(closed, [1, 2, 3, 4, 5, 6])
    }

    func testFileBrowserDropsAnIdleConnectionWhenSamePublicKeyIsPairedAgain() throws {
        let device = VVDevice(id: UUID().uuidString, address: "example.local", name: "Desk")
        let sheet = VVFileRoute(sheet: UUID(), network: 1, mesh: 1, meshIPs: [], lanConfirmed: true)
        var scope = VVFileScope(route: sheet, peer: device.id, controller: "local",
                                addresses: [device.address], pairingEpoch: VVFileGeneration(peer: device.id).epoch)
        var closed: [UInt64] = []
        let browser = VVFileBrowser(state: { _ in 1 }, release: { closed.append($0) })
        XCTAssertEqual(try browser.use(scope: scope, listing: false, open: { 1 }) { $0 }, 1)
        VVFileGeneration.invalidateLostPeers(from: [device], to: [])
        scope.pairingEpoch = VVFileGeneration(peer: device.id).epoch
        XCTAssertEqual(try browser.use(scope: scope, listing: false, open: { 2 }) { $0 }, 2)
        XCTAssertEqual(closed, [1])
        browser.close()
        XCTAssertEqual(closed, [1, 2])
    }

    func testCreateOnlyOneNamedFolder() {
        XCTAssertTrue(VVSession.isFolderName("Team 项目"))
        for name in ["", " ", ".", "..", ".. ", "a/b", "a\\b", "bad\0name", "D:"] {
            XCTAssertFalse(VVSession.isFolderName(name))
        }
    }
}
