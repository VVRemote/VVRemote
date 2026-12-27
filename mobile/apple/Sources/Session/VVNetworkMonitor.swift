import Foundation
import Network

/// Shared encoding for the network generation hint passed to QUIC.
enum VVNetworkMonitor {
    static let meteredHintBit: UInt64 = 1 << 63

    static func signature(status: NWPath.Status, interfaces: [String],
                          expensive: Bool, constrained: Bool) -> String {
        guard status == .satisfied else { return "unsatisfied" }
        return "\(interfaces.sorted().joined(separator: ","))|exp=\(expensive ? 1 : 0)|con=\(constrained ? 1 : 0)"
    }

    static func generationHint(epoch: UInt32, metered: Bool) -> UInt64 {
        let gen = UInt64(epoch) & 0x7FFF_FFFF_FFFF_FFFF
        return metered ? (meteredHintBit | gen) : gen
    }
}
