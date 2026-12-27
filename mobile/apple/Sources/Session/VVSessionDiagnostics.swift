import Foundation

struct VVStunProbeResult: Equatable, Sendable {
    let endpoint: String
    let mappedEndpoint: String
    let latencyMs: Double
}

extension VVSession {
    /// Exports dual-end client + host network diagnostics as bounded JSONL (or latest snapshot when `full == false`).
    /// Executes off the main thread on the session's background worker queue.
    func networkDebugJSON(full: Bool = true) async -> String? {
        guard let client = activeClient else { return nil }
        return try? await perform {
            guard let ptr = vv_network_debug_json(client, full ? 1 : 0) else { return nil }
            defer { vv_free_string(ptr) }
            let text = String(cString: ptr)
            return text.isEmpty ? nil : text
        }
    }

    /// Probes direct NAT reachability via RFC 5389 STUN off the main thread.
    func probeDirectStunEndpoint(_ endpoint: String, timeoutMs: UInt32 = 450) async -> VVStunProbeResult? {
        try? await perform {
            Self.probeDirectStunBlocking(endpoint, timeoutMs: timeoutMs)
        }
    }

    static func probeDirectStunBlocking(_ endpoint: String, timeoutMs: UInt32 = 450) -> VVStunProbeResult? {
        let trimmed = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.utf8.contains(0) else { return nil }
        let started = DispatchTime.now().uptimeNanoseconds
        var buffer = [CChar](repeating: 0, count: 128)
        let rc = buffer.withUnsafeMutableBufferPointer { buf in
            vv_probe_direct_stun_endpoint(trimmed, 0, timeoutMs, buf.baseAddress, buf.count)
        }
        guard rc == 0 else { return nil }
        let elapsedMs = Double(DispatchTime.now().uptimeNanoseconds - started) / 1_000_000.0
        let mapped = String(cString: buffer).trimmingCharacters(in: .whitespacesAndNewlines)
        return VVStunProbeResult(endpoint: trimmed, mappedEndpoint: mapped.isEmpty ? trimmed : mapped,
                                 latencyMs: elapsedMs)
    }

    /// Returns true for non-local, non-EasyTier-virtual endpoints eligible for direct STUN reachability probing.
    static func isDirectStunCandidate(_ endpoint: String) -> Bool {
        if VVStreamSettings.isLikelyLocalAddress(endpoint) { return false }
        let host = endpoint.split(separator: ":").first.map(String.init) ?? endpoint
        if host.hasPrefix("10.144.") || host.hasPrefix("10.126.") || host.hasPrefix("[fd56:5350:") {
            return false
        }
        return true
    }

    /// Reorders connection candidates by probing eligible direct WAN endpoints with STUN (off main thread).
    static func prioritizeCandidatesWithStun(_ candidates: [String], timeoutMs: UInt32 = 400,
                                             onResult: (VVStunProbeResult) -> Void) -> [String] {
        guard candidates.count > 1 else {
            if let only = candidates.first, isDirectStunCandidate(only),
               let res = probeDirectStunBlocking(only, timeoutMs: timeoutMs) {
                onResult(res)
            }
            return candidates
        }
        var verifiedDirect: [String] = []
        var remaining: [String] = []
        for candidate in candidates {
            if isDirectStunCandidate(candidate) {
                if let res = probeDirectStunBlocking(candidate, timeoutMs: timeoutMs) {
                    onResult(res)
                    verifiedDirect.append(candidate)
                    continue
                }
            }
            remaining.append(candidate)
        }
        guard !verifiedDirect.isEmpty else { return candidates }
        let localFirst = remaining.filter { VVStreamSettings.isLikelyLocalAddress($0) }
        let otherRemaining = remaining.filter { !VVStreamSettings.isLikelyLocalAddress($0) }
        return localFirst + verifiedDirect + otherRemaining
    }

    var micActive: Bool { stream?.isMicActive ?? false }

    func setMicMuted(_ muted: Bool) async -> Bool {
        guard let stream else { return false }
        return (try? await perform {
            stream.setMicEnabled(!muted)
        }) ?? false
    }

    /// Releases host privacy screen and privacy curtain before first frame arrives, then requests video repair.
    func releaseStartupPrivacy() async -> Bool {
        guard let client = activeClient else { return false }
        return (try? await perform {
            guard vv_set_privacy_screen(client, 0, 0) == 0 else { return false }
            _ = vv_set_privacy_curtain(client, 0)
            vv_repair(client)
            return true
        }) ?? false
    }

    func holdFirstFrameTimeout(_ hold: Bool) {
        stream?.holdFirstFrameTimeout(hold)
    }

    func renewFirstFrameTimeout() {
        stream?.renewFirstFrameTimeout()
    }
}
