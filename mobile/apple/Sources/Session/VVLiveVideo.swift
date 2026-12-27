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

    static func sizeKey(_ tier: VVRouteTier) -> VVDeviceOptions.Option {
        switch tier {
        case .lan: .size
        case .meshRelay: .relaySize
        default: .p2pSize
        }
    }

    static func rateKey(_ tier: VVRouteTier) -> VVDeviceOptions.Option {
        switch tier {
        case .lan: .rate
        case .meshRelay: .relayRate
        default: .p2pRate
        }
    }

    static func bitrateKey(_ tier: VVRouteTier) -> VVDeviceOptions.Option {
        switch tier {
        case .lan: .localMbps
        case .meshRelay: .relayMbps
        default: .remoteMbps
        }
    }

    func apply(to settings: inout VVStreamSettings, host: UInt64) -> (width: Int, height: Int, fps: Int) {
        let cap = StreamProfile.bitrate(mbps, fallback: tier == .lan ? 30 : tier == .meshRelay ? 12 : 15)
        switch tier {
        case .lan:
            StreamProfile.resolveVideo(&settings, size: size, rate: rate, pixels: native,
                                       maxFPS: maximumFPS, automaticFPS: maximumFPS)
            settings.bitrateKbps = cap
        case .meshP2P:
            settings.remoteBitrateKbps = cap
            settings.p2pProfile = StreamProfile.resolveTierProfile(
                size: size, rate: rate, bitrateKbps: cap, fallback: settings.lanTierProfile,
                pixels: native, maxFPS: maximumFPS, automaticFPS: maximumFPS)
        case .meshRelay:
            let relayCap = min(cap, 12_000)
            settings.relayLimitKbps = relayCap
            settings.relayProfile = StreamProfile.resolveTierProfile(
                size: size, rate: rate, bitrateKbps: relayCap, fallback: settings.lanTierProfile,
                pixels: native, maxFPS: maximumFPS, automaticFPS: maximumFPS)
        default:
            StreamProfile.resolveVideo(&settings, size: size, rate: rate, pixels: native,
                                       maxFPS: maximumFPS, automaticFPS: maximumFPS)
        }
        return settings.dimensions(for: tier, host: host)
    }

    func saveChanges(to options: VVDeviceOptions) {
        let sKey = Self.sizeKey(tier)
        let rKey = Self.rateKey(tier)
        let defaultSize = tier == .lan ? "native" : "lan"
        let defaultRate = tier == .lan ? 0 : -2
        if size != options.value(sKey, defaultSize) { options.set(sKey, size) }
        if rate != options.value(rKey, defaultRate) { options.set(rKey, rate) }
        let key = Self.bitrateKey(tier)
        let fallback = tier == .lan ? 30 : tier == .meshRelay ? 12 : 15
        if mbps != options.value(key, fallback) { options.set(key, mbps) }
    }
}
