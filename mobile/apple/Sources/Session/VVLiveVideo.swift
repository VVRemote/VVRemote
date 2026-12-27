import Foundation
import CoreGraphics

extension VVStreamSettings {
    func dimensions(host: UInt64) -> (width: Int, height: Int, fps: Int) {
        let w = Int((host >> 32) & 0xffff), h = Int((host >> 16) & 0xffff)
        let f = Int(host & 0xffff)
        let useSize = followHostResolution && (320...4096).contains(w) && (240...4096).contains(h)
        let rate = followHostFrameRate && (1500...24000).contains(f) ? (f + 50) / 100 : fps
        return (useSize ? w & ~1 : width, useSize ? h & ~1 : height, rate)
    }
}

struct VVLiveVideo {
    let tier: VVRouteTier
    let size: String
    let rate: Int
    let mbps: Int
    let native: CGSize
    let maximumFPS: Int

    static func bitrateKey(_ tier: VVRouteTier) -> VVDeviceOptions.Option {
        switch tier {
        case .lan: .localMbps
        case .meshRelay: .relayMbps
        default: .remoteMbps
        }
    }

    func apply(to settings: inout VVStreamSettings, host: UInt64) -> (width: Int, height: Int, fps: Int) {
        StreamProfile.resolveVideo(&settings, size: size, rate: rate, pixels: native,
                                   maxFPS: maximumFPS, automaticFPS: maximumFPS)
        let cap = StreamProfile.bitrate(mbps, fallback: 15)
        switch tier {
        case .lan: settings.bitrateKbps = cap
        case .meshP2P: settings.remoteBitrateKbps = cap
        case .meshRelay: settings.relayLimitKbps = min(cap, 12_000)
        default: break
        }
        return settings.dimensions(host: host)
    }

    func saveChanges(to options: VVDeviceOptions) {
        if size != options.value(.size, "native") { options.set(.size, size) }
        if rate != options.value(.rate, 0) { options.set(.rate, rate) }
        let key = Self.bitrateKey(tier)
        let fallback = tier == .lan ? 30 : tier == .meshRelay ? 12 : 15
        if mbps != options.value(key, fallback) { options.set(key, mbps) }
    }
}
