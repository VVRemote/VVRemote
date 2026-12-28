import XCTest
@testable import VVRemote

final class ExperimentSettingsTests: XCTestCase {
    func testHDRLimitsMatchTheOfferAndDoNotClearSDRPreferences() throws {
        let suite = "VVRemoteTests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let options = VVDeviceOptions("pc", defaults: defaults)
        options.set(.hdr, true)
        options.experimentMask = 0x6F
        for edr in [true, false] {
            let profile = StreamProfile.read(from: defaults, maxFPS: 120, hevc: true, edr: edr, deviceID: "pc")
            let limits = VVExperimentLimits(hdr10: profile.hdr10)
            let json = try profile.catalog(supportsHEVC: true, desktopRenderer: true)
            let offer = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
            XCTAssertEqual(limits.available, edr ? 7 : 0xEF)
            XCTAssertEqual(offer["experimentRequests"] as? Int, Int(options.experimentMask & limits.available))
            XCTAssertEqual(InputMapping.experimentBits.filter(limits.blockedByHDR), edr ? [8, 32, 64, 128] : [])
            XCTAssertEqual(options.experimentMask, 0x6F)
        }
    }

    func testAvailabilitySeparatesActiveFeaturesFromRequestsAndPreservesDisabledBits() {
        var metrics = VVStreamMetrics()
        XCTAssertNil(VVExperimentLimits(hdr10: false, metrics: metrics).active)
        metrics.clientOptions = 7
        XCTAssertEqual(VVExperimentLimits(hdr10: false, metrics: metrics).available, 7)
        metrics.clientOptions = VVStreamSettings.clientExperiments
        metrics.performancePlan = (UInt64(1) << 56) | (UInt64(0xA5) << 48) | 1
        let limits = VVExperimentLimits(hdr10: false, metrics: metrics)
        XCTAssertEqual(limits.active, 1)
        XCTAssertEqual(limits.available, 0xA5)
        XCTAssertEqual(limits.updating(0x6F, bit: 8, enabled: false), 0x6F)
        XCTAssertEqual(limits.updating(0x6F, bit: 128, enabled: true), 0xCF)
        XCTAssertEqual(limits.updating(0x81, bit: 32, enabled: true), 0x21)
        XCTAssertEqual(VVExperimentLimits(hdr10: true, metrics: metrics).available, 5)
        metrics.hdrActive = true
        XCTAssertEqual(VVExperimentLimits(hdr10: false, metrics: metrics).available, 5)
        metrics.performancePlan = UInt64(1) << 56
        XCTAssertEqual(VVExperimentLimits(hdr10: false, metrics: metrics).available, 0)
    }

    @MainActor func testDraftRequiresSuccessfulReconnectOnTheOriginalDevice() async throws {
        let suite = "VVRemoteTests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let global = VVDeviceOptions(defaults: defaults)
        global.experimentMask = 0x69
        let options = VVDeviceOptions("pc", defaults: defaults)
        let limits = VVExperimentLimits(hdr10: true)
        var draft = VVExperimentDraft(client: 9, mask: options.experimentMask)
        let unchanged = await draft.apply(to: options, limits: limits, currentClient: { 9 }) { _ in 0 }
        XCTAssertTrue(unchanged)
        XCTAssertTrue(options.overrides.isEmpty)

        draft.mask = limits.updating(draft.mask, bit: 2, enabled: true)
        XCTAssertEqual(options.experimentMask, 0x69)
        let failed = await draft.apply(to: options, limits: limits, currentClient: { 9 }) { request in
            XCTAssertEqual(request, 3)
            return -1
        }
        XCTAssertFalse(failed)
        XCTAssertTrue(options.overrides.isEmpty)
        var client: UInt64 = 9
        let replaced = await draft.apply(to: options, limits: limits, currentClient: { client }) { _ in
            client = 10
            return 1
        }
        XCTAssertFalse(replaced)
        let stale = await draft.apply(to: options, limits: limits, currentClient: { client }) { _ in
            XCTFail("A stale draft must not restart a new session")
            return 1
        }
        XCTAssertFalse(stale)
        XCTAssertTrue(options.overrides.isEmpty)
        let success = await draft.apply(to: options, limits: limits, currentClient: { 9 }) { request in
            XCTAssertEqual(request, 3)
            return 1
        }
        XCTAssertTrue(success)
        XCTAssertEqual(options.experimentMask, 0x6B)
        XCTAssertEqual(options.overrides, [.experiments])
        XCTAssertEqual(global.experimentMask, 0x69)
    }
}
