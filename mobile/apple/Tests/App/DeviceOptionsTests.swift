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
            settings.fps = 120
            let edit = VVLiveVideo(tier: .meshP2P, size: VVLiveVideo.lanSize, rate: VVLiveVideo.lanRate, mbps: 43,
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

    func testDeviceOptionCacheTracksChangesAcrossTwoEditors() throws {
        try isolated { root in
            let first = VVDeviceOptions("AA", defaults: root)
            let second = VVDeviceOptions("aa", defaults: root)
            XCTAssertFalse(first.value(.hud, false))
            second.set(.hud, true)
            XCTAssertTrue(first.value(.hud, false))
            first.saveScale(175, virtual: true)
            XCTAssertEqual(second.scale(virtual: true), 175)
            second.follow([.hud])
            XCTAssertFalse(first.value(.hud, false))
            XCTAssertEqual(first.scale(virtual: true), 175)
        }
    }

    func testLocalDictionaryCacheAvoidsRepeatedLookupsAndInvalidatesOnForget() throws {
        let name = "device-options-cache-" + UUID().uuidString
        let root = try XCTUnwrap(CountingUserDefaults(suiteName: name))
        defer { root.removePersistentDomain(forName: name) }

        let options = VVDeviceOptions("AA", defaults: root)
        XCTAssertEqual(root.dictionaryLookupCount, 0)

        for _ in 0..<10 {
            XCTAssertFalse(options.value(.hud, false))
            XCTAssertFalse(options.value(.trackpad, false))
            XCTAssertEqual(options.viewport, VVViewport())
        }
        XCTAssertEqual(root.dictionaryLookupCount, 1)

        let zoomed = VVViewport(zoom: 2, center: CGPoint(x: 0.6, y: 0.4))
        options.set(.hud, true)
        options.saveViewport(zoomed)
        for _ in 0..<10 {
            XCTAssertTrue(options.value(.hud, false))
            XCTAssertEqual(options.viewport, zoomed)
        }
        XCTAssertEqual(root.dictionaryLookupCount, 1)

        VVDeviceOptions.forget("aa", defaults: root)
        XCTAssertFalse(options.value(.hud, false))
        XCTAssertEqual(options.viewport, VVViewport())
        XCTAssertEqual(root.dictionaryLookupCount, 2)
    }
}

private final class CountingUserDefaults: UserDefaults {
    private(set) var dictionaryLookupCount = 0

    override func dictionary(forKey defaultName: String) -> [String: Any]? {
        dictionaryLookupCount += 1
        return super.dictionary(forKey: defaultName)
    }
}
