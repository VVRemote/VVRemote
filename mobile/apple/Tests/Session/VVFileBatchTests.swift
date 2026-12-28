import XCTest
@testable import VVRemote

final class VVFileBatchTests: XCTestCase {
    func testBoundedWorkersAccountForResumedOffsetsAndFinishWithTheLastIndex() throws {
        let lock = NSLock()
        var active = 0, peak = 0
        var finished: [Int] = []
        var values: [UInt64] = []
        let job = VVTransferJob { values.append($0.done) }
        job.report(done: 0, total: 400)
        try VVFileBatch.run(count: 40, job: job, reserveLast: true) { index in
            lock.withLock {
                active += 1
                peak = max(peak, active)
            }
            job.advance(2, total: 400)
            job.advance(8, total: 400)
            job.didCommit(10)
            lock.withLock {
                finished.append(index)
                active -= 1
            }
        }
        XCTAssertLessThanOrEqual(peak, VVFileBatch.limit)
        XCTAssertEqual(active, 0)
        XCTAssertEqual(finished.sorted(), Array(0..<40))
        XCTAssertEqual(finished.last, 39)
        XCTAssertEqual(job.committedBytes, 400)
        XCTAssertEqual(values, values.sorted())
        XCTAssertEqual(values.first, 0)
        XCTAssertEqual(values.last, 400)
    }

    func testFailureStopsNewWorkAndNeverAnnouncesCompletion() {
        let lock = NSLock()
        var started = [Int]()
        var closed = [Int]()
        let job = VVTransferJob()
        XCTAssertThrowsError(try VVFileBatch.run(count: 25, job: job, reserveLast: true) { index in
            lock.withLock { started.append(index) }
            defer { lock.withLock { closed.append(index) } }
            throw VVSessionError.disconnected
        }) { XCTAssertEqual($0 as? VVSessionError, .disconnected) }
        XCTAssertFalse(started.contains(24))
        XCTAssertLessThanOrEqual(started.count, VVFileBatch.limit)
        XCTAssertEqual(closed.sorted(), started.sorted())
        XCTAssertThrowsError(try job.check())
        XCTAssertFalse(job.discarding)
    }

    func testCheckpointOnlySkipsAcknowledgedFilesInTheSameSelection() throws {
        let state = VVUploadCheckpoint()
        let names: Set<String> = ["work/a", "work/b"]
        try state.validate(peer: "a", base: "/out", files: names, empty: [])
        state.markCommitted("work/a")
        try state.validate(peer: "a", base: "/out", files: names, empty: [])
        XCTAssertEqual(state.committed, ["work/a"])
        XCTAssertThrowsError(try state.validate(peer: "b", base: "/out", files: names, empty: []))
        XCTAssertThrowsError(try state.validate(peer: "a", base: "/else", files: names, empty: []))
        XCTAssertThrowsError(try state.validate(peer: "a", base: "/out", files: names.union(["work/c"]), empty: []))
        state.advanceItem()
        XCTAssertTrue(state.committed.isEmpty)
        XCTAssertEqual(state.nextItem, 1)
        try state.validate(peer: "a", base: "/out", files: ["next"], empty: [])
    }

    func testOnlySmallFilesInMultiFileSelectionsCanSkipTheDiskBarrier() {
        let chunk = UInt64(VVFileChannel.chunk)
        XCTAssertTrue(VVFileChannel.requiresSync(size: 1, fileCount: 1))
        XCTAssertTrue(VVFileChannel.requiresSync(size: chunk + 1, fileCount: 30))
        XCTAssertFalse(VVFileChannel.requiresSync(size: chunk, fileCount: 30))
    }

    @MainActor
    func testRetryResolvesFreshTransportForThePairedPeerAndUsesOriginalDestination() throws {
        let history = VVTransferHistory()
        let item = VVRemoteFileItem(name: "a", fullPath: "/work/a", isDirectory: false,
                                    sizeBytes: 900, modifiedMs: 1)
        let request = VVFileRequest(peer: "a", item: .download(item, URL(fileURLWithPath: "/saved")))
        let first = request.makeJob()
        XCTAssertTrue(history.begin(request, target: .stream(peer: "a", client: 10), job: first))
        XCTAssertFalse(history.begin(request, target: .standalone(peer: "a"), job: request.makeJob()))
        history.finish(request, job: first, interrupted: true, progress: VVTransferProgress(done: 200, total: 900))
        let paused = try XCTUnwrap(history.records(for: "a").first)
        XCTAssertNil(paused.failure)
        XCTAssertEqual(paused.progress?.done, 200)
        XCTAssertEqual(paused.request.item, request.item)
        XCTAssertTrue(history.records(for: "b").isEmpty)
        let retry = paused.request.makeJob()
        XCTAssertFalse(history.begin(paused.request, target: .stream(peer: "b", client: 10), job: retry))
        XCTAssertTrue(history.begin(paused.request, target: .stream(peer: "a", client: 11), job: retry))
        history.finish(request, job: first, interrupted: true)
        XCTAssertTrue(history.running(for: "a"))
        history.finish(request, job: retry, interrupted: true, failure: "offline")
        XCTAssertEqual(history.records(for: "a").first?.failure, "offline")
        let last = request.makeJob()
        XCTAssertTrue(history.begin(request, target: .standalone(peer: "a"), job: last))
        history.finish(request, job: last)
        XCTAssertTrue(history.records(for: "a").isEmpty)
    }

    @MainActor
    func testHistoryIsBoundedAndLateCompletionCannotRestoreForgottenPeer() throws {
        let history = VVTransferHistory()
        for index in 0...VVTransferHistory.limit {
            let source = URL(fileURLWithPath: "/source/\(index)")
            let choice = try XCTUnwrap(VVUploadSelection([source], destination: "/work"))
            let request = VVFileRequest(peer: "a", item: .upload(choice))
            let job = request.makeJob()
            XCTAssertTrue(history.begin(request, target: .standalone(peer: "a"), job: job))
            history.finish(request, job: job, interrupted: true)
        }
        XCTAssertEqual(history.records(for: "a").count, VVTransferHistory.limit)
        let active = try XCTUnwrap(history.records(for: "a").first).request
        let job = active.makeJob()
        XCTAssertTrue(history.begin(active, target: .standalone(peer: "a"), job: job))
        history.retainPaired([])
        XCTAssertThrowsError(try job.check())
        XCTAssertTrue(history.running(for: "a"))
        history.retainPaired([VVDevice(id: "a", address: "example.local", name: "a")])
        XCTAssertFalse(history.begin(active, target: .standalone(peer: "a"), job: active.makeJob()))
        history.finish(active, job: job, interrupted: true)
        XCTAssertTrue(history.records(for: "a").isEmpty)
        XCTAssertFalse(history.running(for: "a"))
        let fresh = VVFileRequest(peer: "a", item: active.item)
        XCTAssertTrue(history.begin(fresh, target: .standalone(peer: "a"), job: fresh.makeJob()))
    }

    @MainActor
    func testKeychainChangeInvalidatesOnlyLostPairingsEvenWhenRepairedBeforeRefresh() throws {
        let a = VVDevice(id: UUID().uuidString, address: "example.local", name: "a")
        var b = VVDevice(id: UUID().uuidString, address: "example.local", name: "b")
        let history = VVTransferHistory()
        let choice = try XCTUnwrap(VVUploadSelection([URL(fileURLWithPath: "/a")], destination: "/out"))
        let old = VVFileRequest(peer: a.id, item: .upload(choice))
        let active = old.makeJob()
        let unaffected = VVFileGeneration(peer: b.id)
        XCTAssertTrue(history.begin(old, target: .standalone(peer: a.id), job: active))
        b.name = "renamed"
        VVFileGeneration.invalidateLostPeers(from: [a, b], to: [b])
        XCTAssertThrowsError(try active.check()) { XCTAssertEqual($0 as? VVSessionError, .authorizationDenied) }
        XCTAssertTrue(unaffected.current)
        let new = VVFileRequest(peer: a.id, item: .upload(choice))
        XCTAssertNotEqual(new.generation, old.generation)
        history.retainPaired([a, b])
        XCTAssertFalse(history.begin(new, target: .standalone(peer: a.id), job: new.makeJob()))
        history.finish(old, job: active, interrupted: true)
        XCTAssertTrue(history.records(for: a.id).isEmpty)
        XCTAssertFalse(history.begin(old, target: .standalone(peer: a.id), job: old.makeJob()))
        let fresh = new.makeJob()
        XCTAssertTrue(history.begin(new, target: .standalone(peer: a.id), job: fresh))
        var disabled = a
        disabled.requiresPairing = true
        VVFileGeneration.invalidateLostPeers(from: [a, b], to: [disabled, b])
        XCTAssertThrowsError(try fresh.check())
        history.finish(new, job: fresh, interrupted: true)
        XCTAssertTrue(history.records(for: a.id).isEmpty)
    }
}
