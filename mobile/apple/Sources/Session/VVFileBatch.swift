import Foundation

/// The outer file worker retains the connection, security scope and private
/// staging area until every lane has closed its stream. No work escapes run().
final class VVFileBatch: @unchecked Sendable {
    static let limit = 4
    private let lock = NSLock()
    private var next = 0
    private var failure: Error?

    static func run(count: Int, job: VVTransferJob, reserveLast: Bool = false,
                    work: (Int) throws -> Void) throws {
        try job.check()
        guard count > 0 else { return }
        let queue = VVFileBatch()
        let end = reserveLast ? count - 1 : count
        if end > 0 {
            DispatchQueue.concurrentPerform(iterations: min(limit, end)) { _ in
                while let index = queue.take(before: end) {
                    do {
                        try job.check()
                        try autoreleasepool { try work(index) }
                    } catch {
                        queue.lock.withLock {
                            if queue.failure == nil { queue.failure = error }
                        }
                        // Preserve resumable parts on an I/O error. An explicit
                        // discard, if requested first, still wins.
                        job.stop(discard: false)
                        return
                    }
                }
            }
            if let error = queue.failure { throw error }
        }
        // The host announces completion on the highest upload index.
        if reserveLast {
            try job.check()
            try work(end)
        }
    }

    private func take(before end: Int) -> Int? {
        lock.withLock {
            guard next < end, failure == nil else { return nil }
            defer { next += 1 }
            return next
        }
    }
}

/// Kept only with this user-confirmed selection. A host upload commit
/// replaces its destination, so a retry must skip acknowledged files.
final class VVUploadCheckpoint: @unchecked Sendable {
    private struct Selection: Equatable {
        let peer: String
        let base: String
        let files: Set<String>
        let empty: Set<String>
    }

    private let lock = NSLock()
    private var index = 0
    private var sent = Set<String>()
    private var selection: Selection?

    var nextItem: Int { lock.withLock { index } }
    var committed: Set<String> { lock.withLock { sent } }

    // Restaging a folder must not implicitly include newly added files on retry.
    func validate(peer: String, base: String, files: Set<String>, empty: Set<String>) throws {
        let snapshot = Selection(peer: peer, base: base, files: files, empty: empty)
        try lock.withLock {
            if let selection, selection != snapshot { throw VVSessionError.unavailable }
            selection = snapshot
        }
    }

    func markCommitted(_ relative: String) {
        lock.withLock { _ = sent.insert(relative) }
    }

    func advanceItem() {
        lock.withLock {
            sent.removeAll()
            selection = nil
            index += 1
        }
    }
}
