import Foundation
import CoreGraphics

struct VVVideoDimensions: Equatable {
    let width: Int
    let height: Int
    let fpsX100: Int
    var fps: Int { (fpsX100 + 50) / 100 }

    static func offerLimits(_ routes: [VVRouteVideo], editor: Self?) -> Self {
        var width = editor?.width ?? 0, height = editor?.height ?? 0, rate = editor?.fpsX100 ?? 0
        for route in routes {
            // Bootstrap following uses these same limits in ffi_abr.rs.
            width = max(width, route.width, route.followSize ? 4096 : 0)
            height = max(height, route.height, route.followSize ? 4096 : 0)
            rate = max(rate, route.followRate ? 24000 : route.fps * 100)
        }
        return Self(width: width, height: height, fpsX100: rate)
    }
}

struct VVRouteVideo: Equatable {
    var width: Int
    var height: Int
    var fps: Int
    var followSize: Bool
    var followRate: Bool
    var inheritSize = false
    var inheritRate = false

    init(_ settings: VVStreamSettings) {
        width = settings.width
        height = settings.height
        fps = settings.fps
        followSize = settings.followHostResolution
        followRate = settings.followHostFrameRate
    }

    var valid: Bool {
        (320...8192).contains(width) && (240...8192).contains(height)
            && width.isMultiple(of: 2) && height.isMultiple(of: 2) && (15...144).contains(fps)
    }

    func offer(kbps: Int) -> [String: Any] {
        var fields: [String: Any] = ["width": width, "height": height,
                                     "fpsX100": fps * 100, "bitrateKbps": kbps]
        if followSize { fields["followHostResolution"] = true }
        if followRate { fields["followHostFrameRate"] = true }
        return fields
    }

    func dimensions(host: UInt64) -> VVVideoDimensions {
        let w = Int((host >> 32) & 0xffff), h = Int((host >> 16) & 0xffff)
        let f = Int(host & 0xffff)
        let useSize = followSize && (320...4096).contains(w) && (240...4096).contains(h)
        let rate = followRate && (1500...24000).contains(f) ? f : fps * 100
        return VVVideoDimensions(width: useSize ? w & ~1 : width, height: useSize ? h & ~1 : height,
                                 fpsX100: rate)
    }
}

extension VVStreamSettings {
    // The original size/rate are LAN defaults. Resolve inherited fields on every
    // use so a live LAN edit also reaches the next P2P or relay transition.
    func video(for tier: VVRouteTier) -> VVRouteVideo {
        guard var video = routeVideo[tier] else { return VVRouteVideo(self) }
        if video.inheritSize { video.followSize = followHostResolution }
        if video.inheritRate { video.followRate = followHostFrameRate }
        // Rust starts from the LAN launch arguments if the host has no valid mode.
        if video.inheritSize || video.followSize {
            video.width = width
            video.height = height
        }
        if video.inheritRate || video.followRate { video.fps = fps }
        return video
    }

    func dimensions(host: UInt64, tier: VVRouteTier = .lan) -> VVVideoDimensions {
        video(for: tier).dimensions(host: host)
    }

    mutating func setRouteVideo(_ tier: VVRouteTier, size: String, rate: Int, native: CGSize,
                                maxFPS: Int, automaticFPS: Int) {
        if tier == .lan {
            StreamProfile.resolveVideo(&self, size: size, rate: rate, pixels: native,
                                       maxFPS: maxFPS, automaticFPS: automaticFPS)
            return
        }
        guard tier == .meshP2P || tier == .meshRelay else { return }
        var selected = VVStreamSettings()
        StreamProfile.resolveVideo(&selected, size: size, rate: rate, pixels: native,
                                   maxFPS: maxFPS, automaticFPS: automaticFPS)
        var video = VVRouteVideo(selected)
        video.inheritSize = size == VVLiveVideo.lanSize
        video.inheritRate = rate == VVLiveVideo.lanRate
        routeVideo[tier] = video
    }
}

extension VVRouteTier {
    var sizeKey: VVDeviceOptions.Option {
        switch self {
        case .meshP2P: .p2pSize
        case .meshRelay: .relaySize
        default: .size
        }
    }

    var rateKey: VVDeviceOptions.Option {
        switch self {
        case .meshP2P: .p2pRate
        case .meshRelay: .relayRate
        default: .rate
        }
    }

    var defaultSize: String { self == .lan ? "native" : VVLiveVideo.lanSize }
    var defaultRate: Int { self == .lan ? 0 : VVLiveVideo.lanRate }
    var defaultMbps: Int { self == .lan ? 30 : self == .meshRelay ? 12 : 15 }
}

// Freeze the route and authenticated client when the editor opens. SwiftUI
// can re-evaluate the sheet's content while its draft values remain in State.
struct VVVideoEditTarget: Equatable, Identifiable {
    let id: UInt64
    let tier: VVRouteTier

    init?(client: UInt64?, tier: VVRouteTier) {
        guard let client, client != 0, tier != .unknown, tier != .relayBlocked else { return nil }
        self.id = client
        self.tier = tier
    }
}

struct VVLiveVideo {
    // Separate from native (0) and host (-1), including when both currently match.
    static let lanSize = "lan"
    static let lanRate = -2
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

    func apply(to settings: inout VVStreamSettings, host: UInt64) -> VVVideoDimensions {
        settings.setRouteVideo(tier, size: size, rate: rate, native: native,
                               maxFPS: maximumFPS, automaticFPS: maximumFPS)
        let cap = StreamProfile.bitrate(mbps, fallback: tier.defaultMbps)
        switch tier {
        case .lan: settings.bitrateKbps = cap
        case .meshP2P: settings.remoteBitrateKbps = cap
        case .meshRelay: settings.relayLimitKbps = min(cap, 12_000)
        default: break
        }
        return settings.dimensions(host: host, tier: tier)
    }

    func saveChanges(to options: VVDeviceOptions) {
        guard tier == .lan || tier == .meshP2P || tier == .meshRelay else { return }
        if size != options.value(tier.sizeKey, tier.defaultSize) { options.set(tier.sizeKey, size) }
        if rate != options.value(tier.rateKey, tier.defaultRate) { options.set(tier.rateKey, rate) }
        let key = Self.bitrateKey(tier)
        if mbps != options.value(key, tier.defaultMbps) { options.set(key, mbps) }
    }
}
