import Combine
import Foundation

struct VVFileRequest: Identifiable {
    enum Item: Equatable {
        case upload(VVUploadSelection)
        case download(VVRemoteFileItem, URL?)
    }

    let id = UUID()
    let generation: VVFileGeneration
    let item: Item
    let checkpoint = VVUploadCheckpoint()

    var peer: String { generation.peer }

    init(peer: String, item: Item) {
        generation = VVFileGeneration(peer: peer)
        self.item = item
    }

    func makeJob(progress: @escaping (VVTransferProgress) -> Void = { _ in }) -> VVTransferJob {
        VVTransferJob(checkpoint: checkpoint, generation: generation, progress: progress)
    }
}

/// Only the running app retains Files picker URLs. Never persist a grant,
/// transport handle, route or host credential as part of a retry.
@MainActor
final class VVTransferHistory: ObservableObject {
    static let shared = VVTransferHistory()
    static let limit = 12

    struct Interrupted: Identifiable {
        let request: VVFileRequest
        let failure: String?
        let progress: VVTransferProgress?

        var id: UUID { request.id }
    }

    @Published private var pending = [Interrupted]()
    private struct Active {
        let job: VVTransferJob
        var revoked = false
    }
    @Published private var active = [String: Active]()
    private var paired: Set<String>?

    func records(for peer: String) -> [Interrupted] {
        pending.filter { $0.request.peer == peer && $0.request.generation.current }
    }

    func running(for peer: String) -> Bool { active[peer] != nil }

    // A freshly presented sheet can have a different session or route.
    // Always resolve those from the current device, even on a retry.
    func begin(_ request: VVFileRequest, target: VVTransferTarget, job: VVTransferJob) -> Bool {
        let peer = target.peer
        guard request.peer == peer, paired?.contains(peer) != false, !running(for: peer),
              request.generation.current, job.generation == request.generation,
              job.checkpoint === request.checkpoint else { return false }
        active[peer] = Active(job: job)
        pending.removeAll { $0.request.peer == peer && $0.request.item == request.item }
        return true
    }

    func finish(_ request: VVFileRequest, job: VVTransferJob, interrupted: Bool = false, failure: String? = nil,
                progress: VVTransferProgress? = nil) {
        guard let attempt = active[request.peer], attempt.job === job else { return }
        active[request.peer] = nil
        guard interrupted, !attempt.revoked, request.generation.current else { return }
        pending.insert(Interrupted(request: request, failure: failure, progress: progress), at: 0)
        if pending.count > Self.limit { pending.removeLast() }
    }

    func remove(_ id: UUID, peer: String) {
        pending.removeAll { $0.id == id && $0.request.peer == peer }
    }

    func retainPaired(_ devices: [VVDevice]) {
        let trusted = Set(devices.filter { !$0.requiresPairing }.map(\.id))
        paired = trusted
        pending.removeAll { !trusted.contains($0.request.peer) || !$0.request.generation.current }
        // Keep the peer occupied until its worker has closed all streams and
        // released the staging directory. Re-pairing cannot cancel this drain.
        for (peer, attempt) in active where !trusted.contains(peer) || attempt.job.generation?.current == false {
            attempt.job.stop(discard: false)
            active[peer]?.revoked = true
        }
    }
}
