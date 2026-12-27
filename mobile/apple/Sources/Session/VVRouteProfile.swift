import Foundation

/// Enforces the 80% frame work budget (20% headroom) across 60 / 90 / 120 / 144 Hz refresh tiers.
enum VVFrameBudget {
    static func intervalMs(fps: Int) -> Double { 1000.0 / Double(max(1, fps)) }
    static func workBudgetMs(fps: Int) -> Double { 800.0 / Double(max(1, fps)) }
    static func workBudgetUs(fps: Int) -> UInt32 { UInt32(800_000 / max(1, fps)) }
    static func withinBudget(workUs: UInt32, fps: Int) -> Bool { Double(workUs) <= 800_000.0 / Double(max(1, fps)) }
}

/// Per-route video profile for LAN, P2P, and Relay tiers.
struct VVRouteTierProfile: Equatable {
    var width: Int
    var height: Int
    var fps: Int
    var bitrateKbps: Int
    var followHostResolution = false
    var followHostFrameRate = false

    func dimensions(host: UInt64) -> (width: Int, height: Int, fps: Int) {
        let w = Int((host >> 32) & 0xffff), h = Int((host >> 16) & 0xffff)
        let f = Int(host & 0xffff)
        let useSize = followHostResolution && (320...4096).contains(w) && (240...4096).contains(h)
        let rate = followHostFrameRate && (1500...24000).contains(f) ? (f + 50) / 100 : fps
        return (useSize ? w & ~1 : width, useSize ? h & ~1 : height, rate)
    }

    func catalogDictionary() -> [String: Any] {
        var dict: [String: Any] = [
            "width": width,
            "height": height,
            "fps": fps,
            "fpsX100": max(1500, min(24_000, fps * 100)),
            "bitrateKbps": bitrateKbps
        ]
        if followHostResolution { dict["followHostResolution"] = true }
        if followHostFrameRate { dict["followHostFrameRate"] = true }
        return dict
    }
}

extension VVStreamSettings {
    var lanTierProfile: VVRouteTierProfile {
        VVRouteTierProfile(
            width: width, height: height, fps: fps, bitrateKbps: bitrateKbps,
            followHostResolution: followHostResolution, followHostFrameRate: followHostFrameRate
        )
    }

    var p2pTierProfile: VVRouteTierProfile {
        if var p = p2pProfile {
            p.bitrateKbps = remoteBitrateKbps
            return p
        }
        return VVRouteTierProfile(
            width: width, height: height, fps: fps, bitrateKbps: remoteBitrateKbps,
            followHostResolution: followHostResolution, followHostFrameRate: followHostFrameRate
        )
    }

    var relayTierProfile: VVRouteTierProfile {
        let cap = min(remoteBitrateKbps, relayLimitKbps, 12_000)
        if var p = relayProfile {
            p.bitrateKbps = min(p.bitrateKbps, cap)
            return p
        }
        return VVRouteTierProfile(
            width: width, height: height, fps: fps, bitrateKbps: cap,
            followHostResolution: followHostResolution, followHostFrameRate: followHostFrameRate
        )
    }

    func profile(for tier: VVRouteTier) -> VVRouteTierProfile {
        switch tier {
        case .lan: return lanTierProfile
        case .meshP2P: return p2pTierProfile
        case .meshRelay, .relayBlocked: return relayTierProfile
        case .unknown: return lanTierProfile
        }
    }

    func dimensions(for tier: VVRouteTier, host: UInt64) -> (width: Int, height: Int, fps: Int) {
        profile(for: tier).dimensions(host: host)
    }
}
