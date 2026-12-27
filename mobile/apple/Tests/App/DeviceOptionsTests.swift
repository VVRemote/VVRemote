import XCTest
@testable import VVRemote

final class DeviceOptionsTests: XCTestCase {
    private func isolated(_ body: (UserDefaults) throws -> Void) throws {
        let name = "device-options-" + UUID().uuidString
        let root = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { root.removePersistentDomain(forName: name) }
        try body(root)
    }

    func testNativeDefaultsAndIndependentFollowFlags() throws {
        try isolated { root in
            func profile() -> VVStreamSettings {
                StreamProfile.read(from: root, maxFPS: 120, hevc: true,
                                   nativePixels: CGSize(width: 2064, height: 2752), deviceID: "a")
            }
            let device = VVDeviceOptions("a", defaults: root)
            var state = profile()
            XCTAssertEqual([state.width, state.height, state.fps], [2752, 2064, 120])
            XCTAssertTrue(device.overrides.isEmpty)
            device.set(.rate, -1)
            let mode = UInt64(3840) << 32 | UInt64(2160) << 16 | UInt64(5994)
            state = profile()
            XCTAssertFalse(state.followHostResolution)
            XCTAssertTrue(state.followHostFrameRate)
            XCTAssertEqual(state.dimensions(host: mode).fps, 60)
            XCTAssertEqual(state.dimensions(host: mode).width, 2752)
            device.set(.size, "host")
            device.set(.rate, 90)
            state = profile()
            XCTAssertEqual(state.dimensions(host: mode).width, 3840)
            XCTAssertEqual(state.dimensions(host: mode).fps, 90)
            XCTAssertEqual(state.dimensions(host: 0).height, 2064)
            let catalog = try state.catalog(supportsHEVC: true)
            let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(catalog.utf8)) as? [String: Any])
            XCTAssertEqual(fields["followHostResolution"] as? Bool, true)
            XCTAssertNil(fields["followHostFrameRate"])
        }
    }

    func testIndividualOverridesAndIndependentZoomAndHostScale() throws {
        try isolated { root in
            let global = VVDeviceOptions(defaults: root)
            let a = VVDeviceOptions("AA", defaults: root)
            let b = VVDeviceOptions("bb", defaults: root)
            let view = VVViewport(zoom: 2, center: CGPoint(x: 0.7, y: 0.5))
            a.saveViewport(view)
            a.saveScale(150, virtual: true)
            a.saveScale(125, virtual: false)
            a.set(.localMbps, 88)
            global.set(.localMbps, 25)
            global.set(.rate, 90)
            XCTAssertEqual(a.value(.rate, 60), 90)
            XCTAssertEqual(a.value(.localMbps, 30), 88)
            XCTAssertEqual(b.value(.localMbps, 30), 25)
            XCTAssertEqual(a.overrides, [.localMbps])
            a.follow([.localMbps])
            XCTAssertEqual(a.value(.localMbps, 30), 25)
            XCTAssertEqual(a.viewport, view)
            a.saveScale(nil, virtual: true)
            XCTAssertNil(a.scale(virtual: true))
            XCTAssertEqual(a.scale(virtual: false), 125)
            XCTAssertEqual(b.viewport, VVViewport())
            VVDeviceOptions.forget("aa", defaults: root)
            XCTAssertNil(a.scale(virtual: false))
            XCTAssertEqual(a.viewport, VVViewport())
            XCTAssertEqual(global.value(.localMbps, 30), 25)
        }
    }

    func testLiveEditOnlyPinsChangedFieldsAndRespectsRelayCeiling() throws {
        try isolated { root in
            let options = VVDeviceOptions("host", defaults: root)
            var settings = VVStreamSettings()
            let edit = VVLiveVideo(tier: .meshP2P, size: "native", rate: 0, mbps: 43,
                                   native: CGSize(width: 1920, height: 1080), maximumFPS: 120)
            let dimensions = edit.apply(to: &settings, host: 0)
            XCTAssertTrue(options.overrides.isEmpty)
            XCTAssertEqual(dimensions.fps, 120)
            edit.saveChanges(to: options)
            XCTAssertEqual(options.overrides, [.remoteMbps])
            XCTAssertEqual(settings.effectiveBitrateKbps(forAddress: "", routeCost: 1), 43_000)
            settings.relayLimitKbps = 6_000
            XCTAssertEqual(settings.effectiveBitrateKbps(forAddress: "", routeCost: 2), 6_000)
            XCTAssertEqual(settings.effectiveBitrateKbps(forAddress: "", routeCost: 0), 30_000)
            XCTAssertFalse(options.value(.pip, false))
        }
    }

    @MainActor func testFullKeyboardHas104UniqueMappedKeysAndDoesNotReleasePhysicalModifiers() {
        let keys = (VVKeyDeck.main + VVKeyDeck.extended + VVKeyDeck.number).flatMap { $0 }
        XCTAssertEqual(keys.count, 104)
        XCTAssertEqual(Set(keys.map(\.id)).count, 104)
        XCTAssertTrue(keys.allSatisfy { InputMapping.key($0.id) != nil })
        XCTAssertEqual(VVInput.ownedKeys([0xa2, 0x41, 0x41, 0], held: [0xa2]), [0x41])
    }

    func testViewportGeometryIsBoundedAndHitTestingUsesTheSameRect() {
        let bounds = CGRect(x: 0, y: 0, width: 1200, height: 900)
        let frame = CGSize(width: 1920, height: 1080)
        let zoomed = VVViewport(zoom: 2, center: CGPoint(x: 0.625, y: 0.5))
        let shown = zoomed.rect(frame: frame, bounds: bounds, stretch: false)
        XCTAssertEqual(shown, CGRect(x: -900, y: -225, width: 2400, height: 1350))
        XCTAssertEqual(InputMapping.project(CGPoint(x: 600, y: 450), in: shown, held: false), zoomed.center)
        XCTAssertEqual(VVViewport(zoom: .nan).zoom, 1)
        XCTAssertEqual(VVViewport(zoom: 11).zoom, 8)
        XCTAssertTrue(VVViewport(zoom: 3, center: .zero).rect(frame: frame, bounds: bounds, stretch: true).contains(bounds))
    }

    func testThreeTierRouteProfilesPrivacyPersistenceAndGlobalReset() throws {
        try isolated { root in
            let global = VVDeviceOptions(defaults: root)
            global.set(.p2pSize, "1920x1080")
            global.set(.p2pRate, 60)
            global.set(.relaySize, "1280x720")
            global.set(.relayRate, 30)
            global.set(.privacyScreen, true)
            global.set(.privacyCurtain, true)
            global.set(.experiments, 0x07)

            let settings = StreamProfile.read(from: root, maxFPS: 120, hevc: true,
                                              nativePixels: CGSize(width: 2752, height: 2064), deviceID: "dev1")
            XCTAssertEqual(settings.p2pProfile?.width, 1920)
            XCTAssertEqual(settings.p2pProfile?.height, 1080)
            XCTAssertEqual(settings.p2pProfile?.fps, 60)
            XCTAssertEqual(settings.relayProfile?.width, 1280)
            XCTAssertEqual(settings.relayProfile?.height, 720)
            XCTAssertEqual(settings.relayProfile?.fps, 30)
            XCTAssertTrue(settings.privacyScreen)
            XCTAssertTrue(settings.privacyCurtain)
            XCTAssertEqual(settings.experimentsMask, 0x07)

            let data = Data(try settings.catalog(supportsHEVC: true).utf8)
            let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            XCTAssertEqual(json["privacyScreen"] as? Bool, true)
            XCTAssertEqual(json["privacyCurtain"] as? Bool, true)
            XCTAssertEqual((json["p2pProfile"] as? [String: Int])?["width"], 1920)
            XCTAssertEqual((json["p2pProfile"] as? [String: Int])?["fpsX100"], 6000)
            XCTAssertEqual((json["relayProfile"] as? [String: Int])?["height"], 720)
            XCTAssertEqual((json["relayProfile"] as? [String: Int])?["fpsX100"], 3000)

            let dev = VVDeviceOptions("dev1", defaults: root)
            let liveRelay = VVLiveVideo(tier: .meshRelay, size: "1280x720", rate: 30, mbps: 8,
                                        native: CGSize(width: 2752, height: 2064), maximumFPS: 120)
            liveRelay.saveChanges(to: dev)
            XCTAssertEqual(dev.value(.relaySize, ""), "1280x720")
            XCTAssertEqual(dev.value(.relayRate, 0), 30)
            XCTAssertEqual(dev.value(.relayMbps, 0), 8)

            global.resetGlobalDefaults()
            XCTAssertEqual(global.value(.p2pSize, "follow_lan"), "follow_lan")
            XCTAssertEqual(global.value(.relayRate, -2), -2)
            XCTAssertFalse(global.value(.privacyScreen, false))
            XCTAssertFalse(global.value(.privacyCurtain, false))
            XCTAssertEqual(global.value(.experiments, 0), 0)
            // Per-device override remains untouched by global reset.
            XCTAssertEqual(dev.value(.relayMbps, 12), 8)
        }
    }
}
