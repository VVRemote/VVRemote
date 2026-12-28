import XCTest
@testable import VVRemote

final class RouteVideoTests: XCTestCase {
    private let pixels = CGSize(width: 2064, height: 2752)
    private let host = UInt64(3839) << 32 | UInt64(2161) << 16 | UInt64(5994)

    private func isolated(_ body: (UserDefaults) throws -> Void) throws {
        let name = "route-video-" + UUID().uuidString
        let root = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { root.removePersistentDomain(forName: name) }
        try body(root)
    }

    private func read(_ root: UserDefaults, device: String = "a") -> VVStreamSettings {
        StreamProfile.read(from: root, maxFPS: 120, hevc: true, nativePixels: pixels, deviceID: device)
    }

    func testLiveEditorKeepsItsOriginalRouteAndConnection() throws {
        let opened = try XCTUnwrap(VVVideoEditTarget(client: 7, tier: .meshP2P))
        XCTAssertFalse(opened == VVVideoEditTarget(client: 7, tier: .lan))
        XCTAssertFalse(opened == VVVideoEditTarget(client: 8, tier: .meshP2P))
        XCTAssertNil(VVVideoEditTarget(client: 7, tier: .unknown))
        XCTAssertNil(VVVideoEditTarget(client: 7, tier: .relayBlocked))
        XCTAssertNil(VVVideoEditTarget(client: nil, tier: .lan))
    }

    func testExistingSharedPreferencesRemainTheLANDefaults() throws {
        try isolated { defaults in
            defaults.set("1280×720", forKey: "video.size")
            defaults.set(30, forKey: "video.rate")
            let profile = read(defaults)
            let expected = VVVideoDimensions(width: 1280, height: 720, fpsX100: 3000)
            for tier in [VVRouteTier.lan, .meshP2P, .meshRelay] {
                XCTAssertEqual(profile.dimensions(host: host, tier: tier), expected)
            }
            let data = Data(try profile.catalog(supportsHEVC: true).utf8)
            let catalog = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            XCTAssertEqual(catalog["maxWidth"] as? Int, 3840)
            XCTAssertEqual(catalog["maxHeight"] as? Int, 2160)
            XCTAssertEqual(catalog["maxFps"] as? Int, 120)
            let launch = try XCTUnwrap(catalog["lanProfile"] as? [String: Int])
            XCTAssertEqual(launch["width"], 1280)
            XCTAssertEqual(launch["fpsX100"], 3000)
            XCTAssertTrue(VVDeviceOptions("a", defaults: defaults).overrides.isEmpty)
        }
    }

    func testRouteFieldInheritanceAndResetRemainIndependent() throws {
        try isolated { defaults in
            let global = VVDeviceOptions(defaults: defaults)
            let a = VVDeviceOptions("A", defaults: defaults)
            global.set(.size, "1280×720")
            global.set(.rate, 60)
            global.set(.p2pSize, "2560×1440")
            global.set(.relayRate, 30)
            a.set(.p2pSize, VVLiveVideo.lanSize)
            a.set(.rate, 90)
            a.set(.relaySize, "host")
            let local = read(defaults)
            XCTAssertEqual(local.dimensions(host: host, tier: .meshP2P),
                           VVVideoDimensions(width: 1280, height: 720, fpsX100: 9000))
            XCTAssertEqual(local.dimensions(host: host, tier: .meshRelay),
                           VVVideoDimensions(width: 3838, height: 2160, fpsX100: 3000))
            XCTAssertEqual(read(defaults, device: "b").dimensions(host: host, tier: .meshP2P),
                           VVVideoDimensions(width: 2560, height: 1440, fpsX100: 6000))
            global.set(.p2pSize, "1920×1080")
            a.follow([.p2pSize])
            XCTAssertEqual(read(defaults).dimensions(host: host, tier: .meshP2P),
                           VVVideoDimensions(width: 1920, height: 1080, fpsX100: 9000))
            XCTAssertEqual(a.overrides, [.rate, .relaySize])
            a.follow(a.overrides)
            XCTAssertEqual(read(defaults).dimensions(host: host, tier: .meshRelay),
                           VVVideoDimensions(width: 1280, height: 720, fpsX100: 3000))
        }
    }

    func testCatalogAndSwitchUseTheSameProfilesAndExactHostRefresh() throws {
        try isolated { defaults in
            let options = VVDeviceOptions("a", defaults: defaults)
            options.set(.size, "1280×720")
            options.set(.rate, 30)
            options.set(.p2pSize, "2732×2048")
            options.set(.p2pRate, -1)
            options.set(.relaySize, "host")
            options.set(.relayRate, 144)
            options.set(.remoteMbps, 7)
            let state = read(defaults)
            let data = Data(try state.catalog(supportsHEVC: true).utf8)
            let catalog = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            let lan = try XCTUnwrap(catalog["lanProfile"] as? [String: Any])
            let p2p = try XCTUnwrap(catalog["p2pProfile"] as? [String: Any])
            let relay = try XCTUnwrap(catalog["relayProfile"] as? [String: Any])
            XCTAssertEqual(lan["width"] as? Int, 1280)
            XCTAssertEqual(lan["fpsX100"] as? Int, 3000)
            XCTAssertEqual(p2p["width"] as? Int, 2732)
            XCTAssertEqual(p2p["followHostFrameRate"] as? Bool, true)
            XCTAssertNil(p2p["followHostResolution"])
            XCTAssertEqual(relay["followHostResolution"] as? Bool, true)
            XCTAssertNil(relay["followHostFrameRate"])
            XCTAssertEqual(relay["fpsX100"] as? Int, 12000)
            XCTAssertEqual(relay["bitrateKbps"] as? Int, 7000)
            XCTAssertEqual(catalog["maxWidth"] as? Int, 4096)
            XCTAssertEqual(catalog["maxFps"] as? Int, 240)
            XCTAssertEqual(state.dimensions(host: host, tier: .meshP2P),
                           VVVideoDimensions(width: 2732, height: 2048, fpsX100: 5994))
            XCTAssertEqual(state.dimensions(host: 0, tier: .meshP2P).fps, 30)
            XCTAssertEqual(state.dimensions(host: 0, tier: .meshRelay).width, 1280)
            XCTAssertEqual(state.dimensions(host: host, tier: .meshRelay).fps, 120)
        }
    }

    func testLiveChangesOnlyAffectTheCurrentRouteAndItsFollowers() throws {
        try isolated { defaults in
            let options = VVDeviceOptions("a", defaults: defaults)
            var state = read(defaults)
            let remote = VVLiveVideo(tier: .meshP2P, size: "1920×1080", rate: VVLiveVideo.lanRate,
                                     mbps: 15, native: pixels, maximumFPS: 120)
            let changed = remote.apply(to: &state, host: host)
            XCTAssertEqual(changed, VVVideoDimensions(width: 1920, height: 1080, fpsX100: 12000))
            XCTAssertTrue(options.overrides.isEmpty)
            remote.saveChanges(to: options)
            XCTAssertEqual(options.overrides, [.p2pSize])
            let lan = VVLiveVideo(tier: .lan, size: "1280×720", rate: -1, mbps: 24,
                                  native: pixels, maximumFPS: 120)
            _ = lan.apply(to: &state, host: host)
            lan.saveChanges(to: options)
            XCTAssertEqual(state.dimensions(host: host, tier: .meshP2P),
                           VVVideoDimensions(width: 1920, height: 1080, fpsX100: 5994))
            XCTAssertEqual(state.dimensions(host: host, tier: .meshRelay),
                           VVVideoDimensions(width: 1280, height: 720, fpsX100: 5994))
            let reopened = read(defaults)
            for tier in [VVRouteTier.lan, .meshP2P, .meshRelay] {
                XCTAssertEqual(reopened.dimensions(host: host, tier: tier), state.dimensions(host: host, tier: tier))
            }
            let blocked = VVLiveVideo(tier: .relayBlocked, size: "host", rate: 30, mbps: 2,
                                      native: pixels, maximumFPS: 120)
            blocked.saveChanges(to: options)
            XCTAssertEqual(options.overrides, [.size, .rate, .p2pSize, .localMbps])
        }
    }
}
