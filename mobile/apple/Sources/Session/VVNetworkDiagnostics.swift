import Foundation

/// Both halves come from one sample of vsp.network-metrics.v1. Missing rates
/// are normal on the first sample of each path and never mean zero traffic.
struct VVNetworkSample: Decodable, Equatable {
    /// This is the existing controller path-setup measurement, not a live RTT.
    /// Reading it never sends an extra probe or discloses a mapped endpoint.
    struct Startup: Decodable, Equatable {
        let stun_us: UInt32?
        let mapping_source: UInt32?
        let warmed: Bool?
        var mappingWaitMs: Double? { stun_us.map { Double($0) / 1000 } }
    }

    struct Side: Decodable, Equatable {
        let p2p_startup: Startup?
        let route: Int32
        let rtt_us: UInt64
        let jitter_us: UInt32?
        let tx_kbps: UInt32?
        let rx_kbps: UInt32?
        let lost_packets: UInt32?
        let dgram_missing: UInt32?
        let dgram_expected: UInt32?
        let input_frame_gaps: UInt32?
        let presentation_drops: UInt32?
        var tier: VVRouteTier { VVRouteTier(rawValue: route) ?? .unknown }
        var rttMs: Double? { rtt_us > 0 ? Double(rtt_us) / 1000 : nil }
        var jitterMs: Double? { jitter_us.map { Double($0) / 1000 } }
        var datagramGaps: String? {
            guard let dgram_missing, let dgram_expected, dgram_expected > 0 else { return nil }
            return "\(dgram_missing)/\(dgram_expected)"
        }
    }

    let schema: Int
    let session: String
    let sample: UInt64
    let host: Side
    let controller: Side?

    static func decode(_ text: String) -> Self? {
        guard let value = try? JSONDecoder().decode(Self.self, from: Data(text.utf8)),
              value.schema == 1, value.sample > 0, !value.session.isEmpty else { return nil }
        return value
    }

    static func read(_ client: UInt64, full: Bool) -> String? {
        guard let ptr = vv_network_debug_json(client, full ? 1 : 0) else { return nil }
        defer { vv_free_string(ptr) }
        let text = String(cString: ptr)
        return text.isEmpty ? nil : text
    }
}

/// The diagnostics opt-in belongs to a single live handle. It is never a
/// stream preference and never follows the HUD across a reconnect.
struct VVNetworkDiagnostics: Equatable {
    private struct Pending: Equatable {
        let ticket: UUID
        let enabled: Bool
    }

    private var client: UInt64?
    private var pending: Pending?
    private var acknowledged = false
    private(set) var latest: VVNetworkSample?
    private(set) var hasHistory = false
    private(set) var failed = false
    var isOn: Bool { pending?.enabled ?? (acknowledged || latest != nil) }
    var busy: Bool { pending != nil }

    mutating func observe(client: UInt64?, sample: VVNetworkSample?) {
        if self.client != client { self = Self(); self.client = client }
        guard client != nil else { return }
        if sample != nil { hasHistory = true }
        // A host can start and stop independently of the tablet switch.
        if latest != nil && sample == nil { acknowledged = false }
        latest = sample
    }

    mutating func request(client: UInt64, enabled: Bool) -> UUID? {
        if self.client != client { observe(client: client, sample: nil) }
        guard isOn != enabled else { return nil }
        let id = UUID()
        pending = Pending(ticket: id, enabled: enabled)
        failed = false
        return id
    }

    mutating func complete(_ ticket: UUID, accepted: Bool) {
        guard let change = pending, change.ticket == ticket else { return }
        pending = nil
        failed = !accepted
        if accepted {
            acknowledged = change.enabled
            if !change.enabled { latest = nil }
        }
    }
}
