import XCTest
@testable import VVRemote

final class VVFileTransferTests: XCTestCase {
    private let fm = FileManager.default

    private func scratch() throws -> URL {
        let path = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try fm.createDirectory(at: path, withIntermediateDirectories: false)
        return path
    }

    func testAdvertisedReceiveDirectoryCanBeChosenWithoutDuplicatingQuickLocations() throws {
        let raw = #"{"ok":true,"mode":"roots","default_receive_dir":"/shared","quick_dirs":[]}"#
        let result = try VVSession.parseDirectoryJSON(raw, requestedPath: "")
        XCTAssertEqual(result.quickDirs.first?.path, "/shared")
        let same = raw.replacingOccurrences(of: "[]", with: #"[{"label":"Shared","path":"/shared"}]"#)
        XCTAssertEqual(try VVSession.parseDirectoryJSON(same, requestedPath: "").quickDirs.count, 1)
    }

    func testFolderManifestMustStayUnderTheSelectedRoot() throws {
        let folder = VVRemoteFileItem(name: "Team", fullPath: #"C:\Team"#, isDirectory: true,
                                      sizeBytes: 0, modifiedMs: 0)
        let json = #"""
        {"ok":true,"root_name":"Team","is_folder":true,"dirs":["Team/empty"],"total_bytes":42,
         "files":[{"rel":"Team/sub/photo","path":"C:\\Team\\sub\\photo","size":42}]}
        """#
        func parse(_ text: String) throws -> VVDownloadManifest {
            try VVDownloadManifest.make(item: folder, walk: Data(text.utf8))
        }
        XCTAssertEqual(try parse(json).files.count, 1)
        for bad in ["../escape", "Team/..", "Team/file:", #"Team/..\\escape"#, "Other/empty", "/Team/root"] {
            XCTAssertThrowsError(try parse(json.replacingOccurrences(of: "Team/empty", with: bad)))
        }
        XCTAssertThrowsError(try parse(json.replacingOccurrences(of: #"C:\\Team"#, with: #"D:\\Other"#)))
        XCTAssertThrowsError(try parse(json.replacingOccurrences(of: #""size":42"#, with: #""size":41"#)))
        XCTAssertThrowsError(try VVFileChannel.add(UInt64.max, 1))
    }

    func testOffsetNeedsMatchingSizeFingerprintAndAcceptedPosition() throws {
        let fp = String(repeating: "a", count: 64)
        var meta = VVFileMeta(total_bytes: 2048, effective_offset: 100, fp_hex: fp, restarted: false)
        XCTAssertEqual(try meta.checkedOffset(size: 2048, requested: 100, fingerprint: fp), 100)
        XCTAssertThrowsError(try meta.checkedOffset(size: 1024, requested: 100, fingerprint: fp))
        XCTAssertThrowsError(try meta.checkedOffset(size: 2048, requested: 200, fingerprint: fp))
        XCTAssertThrowsError(try meta.checkedOffset(size: 2048, requested: 100, fingerprint: "other"))
        meta.restarted = true
        XCTAssertThrowsError(try meta.checkedOffset(size: 2048, requested: 100, fingerprint: fp))
        meta.effective_offset = 0
        XCTAssertEqual(try meta.checkedOffset(size: 2048, requested: 100, fingerprint: "other"), 0)
    }

    func testOverlappingHeadAndTailUseVSPFingerprintAndSameStagedFile() throws {
        let tmp = try scratch()
        defer { try? fm.removeItem(at: tmp) }
        let source = tmp.appendingPathComponent("sample")
        try Data(repeating: 42, count: 65_537).write(to: source)
        try fm.setAttributes([.modificationDate: Date(timeIntervalSince1970: 1_700_000_000)], ofItemAtPath: source.path)
        let file = try FileHandle(forReadingFrom: source)
        defer { try? file.close() }
        XCTAssertEqual(try VVFileChannel.uploadFingerprint(file, size: 65_537, modified: source),
                       "0299e5daa746bec97d6d03da02722d9dad03ba73ede38f78e5ac23a9bff99261")
        XCTAssertThrowsError(try VVFileChannel.uploadFingerprint(file, size: 65_536, modified: source))
        let meta = VVFileMeta(fp_hex: "0299e5daa746bec97d6d03da02722d9dad03ba73ede38f78e5ac23a9bff99261",
                              mtime_ms: 1_700_000_000_000)
        XCTAssertTrue(meta.matchesCache(source, size: 65_537))
        try Data(repeating: 43, count: 65_537).write(to: source)
        XCTAssertFalse(meta.matchesCache(source, size: 65_537))
    }

    func testSavingNeverOverwritesExistingFile() throws {
        let parent = try scratch()
        defer { try? fm.removeItem(at: parent) }
        let out = parent.appendingPathComponent("out", isDirectory: true)
        try fm.createDirectory(at: out, withIntermediateDirectories: false)
        let source = parent.appendingPathComponent("data.zip")
        let prior = out.appendingPathComponent("data.zip")
        try Data([1]).write(to: prior)
        try Data([2]).write(to: source)
        let result = try VVFileChannel.publish(source, to: out, folder: false)
        XCTAssertEqual(result.lastPathComponent, "data (1).zip")
        XCTAssertEqual(try Data(contentsOf: prior), Data([1]))
        XCTAssertEqual(try Data(contentsOf: result), Data([2]))
    }

    func testShortTransferPublishesInitialAndFinalByteCountsWithoutEmptyFileBursts() {
        var reported = [UInt64]()
        let job = VVTransferJob { reported.append($0.done) }
        job.report(done: 0, total: 4)
        job.report(done: 4, total: 4)
        job.report(done: 4, total: 4)
        XCTAssertEqual(reported, [0, 4])
    }

    func testMultiSelectionKeepsDestinationAndRejectsCollisionsBeforeCopying() throws {
        let first = URL(fileURLWithPath: "/one/photo.jpg")
        let second = URL(fileURLWithPath: "/two/notes.txt")
        let other = URL(fileURLWithPath: "/three/PHOTO.JPG")
        let selection = try XCTUnwrap(VVUploadSelection([first, second], destination: "/work"))
        XCTAssertEqual(selection.destination, "/work")
        XCTAssertEqual(selection.sources, [first, second])
        XCTAssertNil(VVUploadSelection([first, other], destination: "/work"))
        XCTAssertNil(VVUploadSelection([first], destination: ""))
        XCTAssertNil(VVUploadSelection([], destination: "/work"))
        var values = [UInt64]()
        let job = VVTransferJob { values.append($0.done) }
        for _ in selection.sources {
            job.beginItem()
            job.report(done: 0, total: 0)
        }
        XCTAssertEqual(values, [0, 0])
    }

    func testPauseAndCancelRemainDistinctOnDismissal() throws {
        for discard in [true, false] {
            let job = VVTransferJob()
            try job.check()
            job.stop(discard: discard)
            job.stop(discard: !discard)
            XCTAssertThrowsError(try job.check()) { XCTAssertTrue($0 is CancellationError) }
            XCTAssertEqual(job.discarding, discard)
        }
    }

    #if targetEnvironment(simulator)
    func testPairedFileOnlyDirectoryRoundTripAndRevocation() async throws {
        let host = vv_test_start()
        guard host.server != 0 else { return XCTFail("missing loopback server") }
        defer { vv_test_stop(host) }
        let session = VVSession()
        let device = try await session.pair(address: "127.0.0.1:\(host.port)", pin: "003141", name: "Test files")
        defer { try? VVKeychain.update { $0.removeAll { $0.id == device.id } } }
        let route = VVFileRoute(sheet: UUID(), network: 1, mesh: 1, meshIPs: [], lanConfirmed: false)
        let target = VVTransferTarget.standalone(peer: device.id, route: route)
        let tmp = try scratch()
        defer { try? fm.removeItem(at: tmp) }
        let source = tmp.appendingPathComponent("Team", isDirectory: true)
        let payload = Data(repeating: 13, count: 131_077)
        try fm.createDirectory(at: source.appendingPathComponent("empty"), withIntermediateDirectories: true)
        try payload.write(to: source.appendingPathComponent("sample.dat"))
        let nested = source.appendingPathComponent("nested", isDirectory: true)
        try fm.createDirectory(at: nested, withIntermediateDirectories: true)
        for index in 0..<10 {
            try Data([UInt8(index)]).write(to: nested.appendingPathComponent("item\(index)"))
        }
        try await session.createRemoteFolder(baseDir: tmp.path, name: "host", target: target)
        let hostPath = tmp.appendingPathComponent("host").path
        let checkpoint = VVUploadCheckpoint()
        weak var running: VVTransferJob?
        let pauseAtEnd: (VVTransferProgress) -> Void = { progress in
            if progress.total > 0, progress.done == progress.total { running?.stop(discard: false) }
        }
        let upload = VVTransferJob(checkpoint: checkpoint, progress: pauseAtEnd)
        running = upload
        do {
            try await session.uploadLocalFile(source, to: hostPath, target: target, job: upload)
            XCTFail("Paused upload must not finish its final stream")
        } catch is CancellationError {}
        XCTAssertEqual(checkpoint.committed.count, 10)
        XCTAssertEqual(checkpoint.nextItem, 0)
        try await session.uploadLocalFile(source, to: hostPath, target: target,
                                          job: VVTransferJob(checkpoint: checkpoint))
        XCTAssertEqual(checkpoint.nextItem, 1)
        let listing = try await session.listRemoteDirectory(path: hostPath, target: target)
        let directory = try XCTUnwrap(listing.entries.first(where: { $0.name == "Team" && $0.isDirectory }))
        let download = VVTransferJob(progress: pauseAtEnd)
        running = download
        do {
            _ = try await session.downloadRemoteItem(directory, to: tmp, target: target, job: download)
            XCTFail("A paused folder must not be published")
        } catch is CancellationError {}
        XCTAssertFalse(fm.fileExists(atPath: tmp.appendingPathComponent("Team (1)").path))
        let saved = try await session.downloadRemoteItem(directory, to: tmp, target: target, job: VVTransferJob())
        XCTAssertEqual(saved.lastPathComponent, "Team (1)")
        XCTAssertEqual(try Data(contentsOf: saved.appendingPathComponent("sample.dat")), payload)
        XCTAssertTrue(fm.fileExists(atPath: saved.appendingPathComponent("empty").path))
        for index in 0..<10 {
            XCTAssertEqual(try Data(contentsOf: saved.appendingPathComponent("nested/item\(index)")), Data([UInt8(index)]))
        }
        XCTAssertNil(session.activeClient)

        // Revoke while the standalone file worker owns the connection. The
        // queued close cannot run yet, and no history sheet drives this job.
        let revoked = tmp.appendingPathComponent("revoked.dat")
        try payload.write(to: revoked)
        let revoke = VVTransferJob { progress in
            guard progress.done == 0 else { return }
            do {
                try VVKeychain.update { list in
                    if let idx = list.firstIndex(where: { $0.id == device.id }) { list[idx].requiresPairing = true }
                }
            } catch { XCTFail("Could not revoke test pairing") }
        }
        do {
            try await session.uploadLocalFile(revoked, to: hostPath, target: target, job: revoke)
            XCTFail("A revoked standalone channel committed a file")
        } catch {
            let reason = error as? VVSessionError
            XCTAssertTrue(reason == .disconnected || reason == .authorizationDenied)
        }
        XCTAssertFalse(fm.fileExists(atPath: tmp.appendingPathComponent("host/revoked.dat").path))
        do {
            try await session.createRemoteFolder(baseDir: tmp.path, name: "revoked", target: target)
            XCTFail("Stale paired card performed a file action")
        } catch VVSessionError.authorizationDenied {}
        XCTAssertFalse(fm.fileExists(atPath: tmp.appendingPathComponent("revoked").path))
    }
    #endif
}
