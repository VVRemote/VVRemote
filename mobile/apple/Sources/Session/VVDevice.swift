import Foundation

/// A discovery reply or a mesh peer is a path hint for a saved device. Neither
/// grants access. A relay RTT or a bootstrap server RTT is not a direct sample.
struct VVPairedRoute: Equatable {
    let tier: VVRouteTier
    let directMs: Double?

    init(device: VVDevice, discovered: [VVLanHost], mesh: VVMeshStatus) {
        let key = device.id.lowercased()
        if !device.requiresPairing, VVEnrollment.validKey(key) {
            if let match = discovered.first(where: { $0.id == key }) {
                tier = .lan
                directMs = Self.ms(match.responseUs)
                return
            }
            if mesh.running {
                let reachable = mesh.reachableIPv4Set
                for address in [device.meshAddress, device.address].compactMap({ $0 }) {
                    guard let ip = address.split(separator: ":").first.map(String.init),
                          reachable.contains(ip),
                          let peer = mesh.reachable_peers.first(where: { $0.virtual_ipv4 == ip }),
                          peer.isRelay || peer.isDirect else { continue }
                    tier = peer.isRelay ? .meshRelay : .meshP2P
                    directMs = peer.isDirect ? Self.ms(peer.rtt_us) : nil
                    return
                }
            }
        }
        tier = .unknown
        directMs = nil
    }

    private static func ms(_ us: UInt64?) -> Double? {
        guard let us, us > 0, us != .max else { return nil }
        return Double(us) / 1000
    }
}

struct VVDevice: Identifiable, Equatable, Codable {
    // Only the public key returned by a successful VSP pairing identifies a computer.
    let id: String
    var address: String
    var name: String
    var requiresPairing = false
    var lanAddress: String?
    var meshAddress: String?
    var macAddress: String?
    var virtualDisplayCapable = false
    var hdrCapable = false

    init(id: String, address: String, name: String, requiresPairing: Bool = false,
         lanAddress: String? = nil, meshAddress: String? = nil, macAddress: String? = nil,
         virtualDisplayCapable: Bool = false, hdrCapable: Bool = false) {
        self.id = id
        self.address = address
        self.name = name
        self.requiresPairing = requiresPairing
        self.lanAddress = lanAddress
        self.meshAddress = meshAddress
        self.macAddress = macAddress
        self.virtualDisplayCapable = virtualDisplayCapable
        self.hdrCapable = hdrCapable
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        address = try c.decode(String.self, forKey: .address)
        name = try c.decode(String.self, forKey: .name)
        requiresPairing = try c.decodeIfPresent(Bool.self, forKey: .requiresPairing) ?? false
        lanAddress = try c.decodeIfPresent(String.self, forKey: .lanAddress)
        meshAddress = try c.decodeIfPresent(String.self, forKey: .meshAddress)
        macAddress = try c.decodeIfPresent(String.self, forKey: .macAddress)
        virtualDisplayCapable = try c.decodeIfPresent(Bool.self, forKey: .virtualDisplayCapable) ?? false
        hdrCapable = try c.decodeIfPresent(Bool.self, forKey: .hdrCapable) ?? false
    }

    func candidateAddresses(reachableMeshIPs: Set<String> = [], lanConfirmed: Bool = false) -> [String] {
        var out: [String] = []
        func push(_ raw: String?) {
            guard let raw, let clean = try? VVEnrollment.endpoint(raw), !out.contains(clean) else { return }
            out.append(clean)
        }
        let meshLive = meshAddress?.split(separator: ":").first.map { reachableMeshIPs.contains(String($0)) } == true
        // A cached LAN address can now belong to another machine. Only favour
        // it above a live mesh route while the same key was seen on this LAN.
        if lanConfirmed || !meshLive { push(lanAddress) }
        if meshLive { push(meshAddress) }
        push(address)
        push(lanAddress)
        push(meshAddress)
        return out
    }
}

extension VVStreamSettings {
    static func isLikelyLocalAddress(_ rawAddress: String) -> Bool {
        let trimmed = rawAddress.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let host: String
        if trimmed.hasPrefix("["), let end = trimmed.firstIndex(of: "]") {
            host = String(trimmed[..<end].dropFirst())
        } else if trimmed.filter({ $0 == ":" }).count == 1,
                  let idx = trimmed.firstIndex(of: ":") {
            host = String(trimmed[..<idx])
        } else {
            host = trimmed
        }
        if host == "localhost" || host == "127.0.0.1" || host == "::1" || host.hasSuffix(".local") {
            return true
        }
        if host.hasPrefix("fe80:") {
            return true
        }
        if host.hasPrefix("fd56:5350:") {
            return false
        }
        let octets = host.split(separator: ".").compactMap { UInt8($0) }
        guard octets.count == 4 else { return false }
        if octets[0] == 192 && octets[1] == 168 { return true }
        if octets[0] == 172 && (16...31).contains(octets[1]) { return true }
        if octets[0] == 10 && octets[1] != 144 && octets[1] != 126 { return true }
        return false
    }

    func effectiveBitrateKbps(forAddress address: String, routeCost: Int32 = -1) -> Int {
        if routeCost == 0 { return bitrateKbps }
        if routeCost >= 2 { return min(remoteBitrateKbps, relayLimitKbps, 12_000) }
        if routeCost == 1 { return remoteBitrateKbps }
        return Self.isLikelyLocalAddress(address) ? bitrateKbps : remoteBitrateKbps
    }
}
