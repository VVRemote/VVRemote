import XCTest
@testable import VVRemote

final class ControllerTests: XCTestCase {
    func testExperimentsFollowGlobalSettingsUntilOverriddenForOneDevice() throws {
        let suite = "VVRemoteTests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let global = VVDeviceOptions(defaults: defaults)
        let device = VVDeviceOptions("tablet-host", defaults: defaults)
        func offer() -> Int {
            StreamProfile.read(from: defaults, maxFPS: 120, hevc: true,
                               deviceID: "tablet-host").experimentsMask
        }

        XCTAssertEqual(offer(), 0)
        global.experimentMask = 0xFF
        XCTAssertEqual(global.experimentMask, VVStreamSettings.clientExperiments)
        XCTAssertEqual(offer(), Int(VVStreamSettings.clientExperiments))
        XCTAssertTrue(device.overrides.isEmpty)
        device.experimentMask = 0
        global.experimentMask = 0x21
        XCTAssertEqual(offer(), 0)
        device.experimentMask |= 0x12
        XCTAssertEqual(offer(), 0x02)
        XCTAssertEqual(global.experimentMask, 0x21)
        XCTAssertEqual(device.overrides, [.experiments])
        device.follow([.experiments])
        XCTAssertEqual(offer(), 0x21)
    }

    func testLetterboxingAndReleaseOutsideVideo() {
        let rect = InputMapping.viewport(frame: CGSize(width: 1920, height: 1080),
                                         in: CGRect(x: 0, y: 0, width: 1024, height: 768))
        XCTAssertEqual(rect, CGRect(x: 0, y: 96, width: 1024, height: 576))
        XCTAssertEqual(InputMapping.project(CGPoint(x: 512, y: 384), in: rect, held: false),
                       CGPoint(x: 0.5, y: 0.5))
        let outside = CGPoint(x: 1030, y: 15)
        XCTAssertNil(InputMapping.project(outside, in: rect, held: false))
        XCTAssertEqual(InputMapping.project(outside, in: rect, held: true), CGPoint(x: 1, y: 0))
        XCTAssertNil(InputMapping.project(.zero, in: .zero, held: true))
        XCTAssertNil(InputMapping.project(CGPoint(x: CGFloat.nan, y: 0), in: rect, held: true))
    }

    func testStretchedInputUsesWholeSurface() {
        let bounds = CGRect(x: 12, y: 24, width: 1366, height: 768)
        XCTAssertEqual(InputMapping.viewport(frame: CGSize(width: 800, height: 600),
                                             in: bounds, stretch: true), bounds)
    }

    func testPortraitAndUnusualAspectRatios() {
        let rect = InputMapping.viewport(frame: CGSize(width: 1080, height: 1920),
                                         in: CGRect(x: 12, y: 24, width: 1024, height: 768))
        XCTAssertEqual(rect, CGRect(x: 308, y: 24, width: 432, height: 768))
        XCTAssertNil(InputMapping.project(CGPoint(x: 100, y: 400), in: rect, held: false))
        XCTAssertEqual(InputMapping.project(CGPoint(x: 308, y: 792), in: rect, held: false),
                       CGPoint(x: 0, y: 1))
    }

    func testKeyEdgesRetainExtendedFlags() {
        XCTAssertEqual(InputMapping.key(4), 0x41)
        XCTAssertEqual(InputMapping.key(29), 0x5A)
        XCTAssertEqual(InputMapping.key(39), 0x30)
        XCTAssertEqual(InputMapping.key(40), 0x0D)
        XCTAssertEqual(InputMapping.key(88), 0x10D)
        XCTAssertEqual(InputMapping.key(72), 0x213)
        XCTAssertEqual(InputMapping.key(224), 0xA2)
        XCTAssertEqual(InputMapping.key(228), 0x1A3)
        XCTAssertNil(InputMapping.key(0))
    }

    func testTrackpadMotionScalesToViewport() {
        let rect = CGRect(x: 100, y: 20, width: 1000, height: 500)
        let moved = InputMapping.moved(CGPoint(x: 0.5, y: 0.5), by: CGPoint(x: 100, y: -100), in: rect)
        XCTAssertEqual(moved.x, 0.635, accuracy: 0.00001)
        XCTAssertEqual(moved.y, 0.23, accuracy: 0.00001)
        XCTAssertEqual(InputMapping.moved(moved, by: CGPoint(x: -900, y: 450), in: rect), CGPoint(x: 0, y: 1))
        XCTAssertEqual(InputMapping.moved(moved, by: CGPoint(x: 200, y: 200), in: .zero), moved)
    }

    func testSettingsRespectDisplayAndDecoder() throws {
        let suite = "VVRemoteTests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let initial = StreamProfile.read(from: defaults, maxFPS: 120, hevc: true)
        XCTAssertEqual(initial.fps, 60)
        XCTAssertEqual(initial.bitrateKbps, 30_000)
        XCTAssertEqual(initial.remoteBitrateKbps, 15_000)
        XCTAssertTrue(initial.audio)
        XCTAssertTrue(initial.localCursor)
        XCTAssertFalse(initial.micUplink)
        XCTAssertNil(initial.codec)
        defaults.set("2732×2048", forKey: "video.size")
        defaults.set(120, forKey: "video.rate")
        defaults.set(75, forKey: "video.mbps")
        defaults.set(20, forKey: "video.remoteMbps")
        defaults.set("hevc", forKey: "video.codec")
        defaults.set(true, forKey: "video.virtual")
        defaults.set(false, forKey: "audio.enabled")
        let clipped = StreamProfile.read(from: defaults, maxFPS: 60, hevc: false)
        XCTAssertEqual(clipped.fps, 60)
        XCTAssertEqual(clipped.bitrateKbps, 75_000)
        XCTAssertEqual(clipped.remoteBitrateKbps, 20_000)
        XCTAssertNil(clipped.codec)
        let requested = StreamProfile.read(from: defaults, maxFPS: 120, hevc: true)
        XCTAssertEqual([requested.width, requested.height, requested.fps], [2732, 2048, 120])
        XCTAssertEqual(requested.codec, .hevc)
        XCTAssertTrue(requested.virtualDisplay)
        XCTAssertFalse(requested.audio)
        defaults.set(0, forKey: "video.displayMode")
        defaults.set(2, forKey: "audio.mode")
        defaults.set(false, forKey: "video.localCursor")
        defaults.set("native", forKey: "video.size")
        defaults.set("av1", forKey: "video.codec")
        defaults.set(255, forKey: "video.experiments")
        let explicit = StreamProfile.read(from: defaults, maxFPS: 120, hevc: true, av1: true,
                                          nativePixels: CGSize(width: 2049, height: 2733))
        XCTAssertEqual([explicit.width, explicit.height], [2732, 2048])
        XCTAssertFalse(explicit.virtualDisplay)
        XCTAssertEqual(explicit.audioMode, .both)
        XCTAssertTrue(explicit.audio)
        XCTAssertFalse(explicit.localCursor)
        XCTAssertEqual(explicit.codec, .av1)
        XCTAssertEqual(explicit.experimentsMask, Int(VVStreamSettings.clientExperiments))

        let cache = VVCursorShapeCache()
        let pixels: [UInt8] = [200, 100, 50, 128, 255, 255, 255, 0]
        pixels.withUnsafeBufferPointer { buf in
            let recorded = cache.record(hash: 0x1234, width: 2, height: 1, straightRGBA: buf)
            XCTAssertNotNil(recorded)
            XCTAssertEqual(recorded?.premultipliedRGBA[0], 100)
            XCTAssertEqual(recorded?.premultipliedRGBA[4], 0)
        }
        XCTAssertEqual(cache.lookup(hash: 0x1234, width: 2, height: 1)?.width, 2)
    }

    @MainActor func testInvitationPreviewUsesTheVerifiedEndpointParser() async {
        let fp = String(repeating: "a", count: 64)
        let host = "192.0.2.1:47999"
        let token = UUID().uuidString.replacingOccurrences(of: "-", with: "")
        let invite = "vsp://pair?host=\(host)&fp=\(fp)&token=\(token)"
        XCTAssertEqual(PairComputer.invitedHost(invite), host)
        XCTAssertNil(PairComputer.invitedHost(invite + "xyz"))
        XCTAssertNil(PairComputer.invitedHost(invite + "&room=example"))
        XCTAssertNil(PairComputer.invitedHost(invite + "&host=another.example"))
        XCTAssertNil(PairComputer.invitedHost("https://example.com"))
        XCTAssertNil(PairComputer.invitedHost("vsp://pair?host=\(host)"))
    }

    @MainActor func testUpdaterETagCacheDebounceAndPreviewSelection() async throws {
        final class MockState: @unchecked Sendable {
            let lock = NSLock()
            var now: TimeInterval = 1_000
            var calls = 0
            var lastIfNoneMatch: String?
            var payload = Data()
        }
        let suite = "VVRemoteUpdaterTests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        let releases: [[String: Any]] = [
            [
                "tag_name": "v1.0.3",
                "draft": false,
                "prerelease": false,
                "html_url": "https://github.com/VVRemote/VVRemote/releases/tag/v1.0.3",
                "assets": [["name": "VVRemote-iPadOS.ipa", "label": "VVRemote-iPadOS.ipa (build 10003)"]]
            ],
            [
                "tag_name": "v1.0.4",
                "draft": false,
                "prerelease": false,
                "body": "Seamless network switch recovery\nMore details",
                "html_url": "https://github.com/VVRemote/VVRemote/releases/tag/v1.0.4",
                "assets": [["name": "VVRemote-iPadOS.ipa", "label": "VVRemote-iPadOS.ipa (build 10004)"]]
            ],
            [
                "tag_name": "v1.0.5-rc.1",
                "draft": false,
                "prerelease": true,
                "body": "Preview build",
                "html_url": "https://github.com/VVRemote/VVRemote/releases/tag/v1.0.5-rc.1",
                "assets": [["name": "VVRemote-iPadOS.ipa", "label": "VVRemote-iPadOS.ipa (build 10005)"]]
            ]
        ]
        let mock = MockState()
        mock.payload = try JSONSerialization.data(withJSONObject: releases)

        let updater = VVAppUpdater(
            defaults: defaults,
            currentVersion: "1.0.3",
            currentBuild: 10003,
            clock: { mock.lock.withLock { mock.now } },
            transport: { req in
                let inm = req.value(forHTTPHeaderField: "If-None-Match")
                let body = mock.lock.withLock { () -> Data in
                    mock.calls += 1
                    mock.lastIfNoneMatch = inm
                    return mock.payload
                }
                if inm == "W/\"rel-1\"" {
                    return (304, ["ETag": "W/\"rel-1\""], Data())
                }
                return (200, ["ETag": "W/\"rel-1\""], body)
            }
        )

        await updater.precheckIfNeeded()
        XCTAssertEqual(mock.lock.withLock { mock.calls }, 1)
        XCTAssertNil(mock.lock.withLock { mock.lastIfNoneMatch })
        XCTAssertEqual(updater.report?.hasUpdate, true)
        XCTAssertEqual(updater.report?.latestVersion, "1.0.4")
        XCTAssertEqual(updater.promptCandidate?.latestVersion, "1.0.4")

        // Within the 2-minute session debounce window: no duplicate request.
        mock.lock.withLock { mock.now += 30 }
        await updater.precheckIfNeeded()
        XCTAssertEqual(mock.lock.withLock { mock.calls }, 1)

        // Past 2 minutes (no 6-hour persistent block!): sends If-None-Match and reuses 304 cache.
        mock.lock.withLock { mock.now += 100 }
        await updater.precheckIfNeeded()
        XCTAssertEqual(mock.lock.withLock { mock.calls }, 2)
        XCTAssertEqual(mock.lock.withLock { mock.lastIfNoneMatch }, "W/\"rel-1\"")
        XCTAssertEqual(updater.promptCandidate?.latestVersion, "1.0.4")

        if let candidate = updater.promptCandidate {
            updater.skip(candidate)
        }
        XCTAssertNil(updater.promptCandidate)

        // Opting into preview channel surfaces v1.0.5-rc.1 on manual check.
        defaults.set(true, forKey: VVAppUpdater.previewsKey)
        updater.invalidateChannelCache()
        let previewReport = await updater.checkNow()
        XCTAssertEqual(previewReport?.latestVersion, "1.0.5-rc.1")
        XCTAssertEqual(previewReport?.isPreview, true)

        XCTAssertEqual(VVAppUpdater.sanitizedReleaseURL("https://evil.example.com/VVRemote/VVRemote/releases/tag/v1"),
                       VVAppUpdater.officialReleasesPage)
        let localDevSameSemver = VVAppUpdater.evaluate(releases: releases, currentVersion: "1.0.4",
                                                       currentBuild: 1, includePreviews: false)
        XCTAssertFalse(localDevSameSemver.hasUpdate)
        let ciRebuildSameSemver = VVAppUpdater.evaluate(releases: releases, currentVersion: "1.0.4",
                                                        currentBuild: 10003, includePreviews: false)
        XCTAssertTrue(ciRebuildSameSemver.hasUpdate)

        updater.setAutoCheckEnabled(false)
        XCTAssertNil(updater.promptCandidate)
    }

    @MainActor func testDeviceCardDistinguishesReachableRoutes() async throws {
        let key = String(repeating: "e2", count: 32)
        var device = VVDevice(id: key, address: "192.0.2.10:47999", name: "Test",
                              meshAddress: "10.144.1.2:47999")
        let lan = VVLanHost(id: key, name: "Test", ip: "192.0.2.10", quicPort: 47999, virtualDisplayCapable: false)
        var mesh = VVMeshStatus()
        mesh.running = true
        func peer(_ route: String) -> VVMeshPeer {
            VVMeshPeer(peer_id: 3, hostname: "Test", virtual_ipv4: "10.144.1.2",
                       ula_endpoint: nil, route_kind: route, rtt_us: nil, tunnel_proto: nil)
        }
        mesh.reachable_peers = [peer("Relay")]
        XCTAssertEqual(VVAppStore.availableRoute(for: device, discovered: [], mesh: mesh), .meshRelay)
        mesh.reachable_peers = [peer("Direct")]
        XCTAssertEqual(VVAppStore.availableRoute(for: device, discovered: [], mesh: mesh), .meshP2P)
        XCTAssertEqual(VVAppStore.availableRoute(for: device, discovered: [lan], mesh: mesh), .lan)
        mesh.running = false
        XCTAssertEqual(VVAppStore.availableRoute(for: device, discovered: [], mesh: mesh), .unknown)
        device.requiresPairing = true
        XCTAssertEqual(VVAppStore.availableRoute(for: device, discovered: [lan], mesh: mesh), .unknown)
    }

    @MainActor func testUpdaterRejectsOtherPlatformsAndOlderPreviews() async throws {
        XCTAssertNil(VVReleaseVersion("1..2"))
        XCTAssertNil(VVReleaseVersion("1.0.4-"))
        XCTAssertLessThan(try XCTUnwrap(VVReleaseVersion("1.0.4-rc.2")),
                          try XCTUnwrap(VVReleaseVersion("1.0.4-rc.10")))
        let desktopOnly = ["name": "windows.exe", "label": "Windows (build 20000)"]
        let tablet = ["name": "VVRemote-iPadOS.ipa", "label": "VVRemote-iPadOS.ipa (build 10060)"]
        let releases: [[String: Any]] = [
            ["tag_name": "v2.0.0", "assets": [desktopOnly]],
            ["tag_name": "v1.0.4-rc.2", "prerelease": true, "assets": [tablet]]
        ]
        let current = VVAppUpdater.evaluate(releases: releases, currentVersion: "1.0.4",
                                            currentBuild: 10050, includePreviews: true)
        XCTAssertFalse(current.hasUpdate)
        XCTAssertEqual(VVAppUpdater.extractBuildNumber(from: [desktopOnly]), 0)
    }

    @MainActor func testTabletBuildLabelsAndStablePromotion() {
        let name = "VVRemote-v1.1.1-ipados-resign-required.ipa"
        func update(_ label: String) -> VVUpdateReport {
            VVAppUpdater.evaluate(releases: [["tag_name": "v1.1.1", "assets": [["name": name, "label": label]]]],
                                  currentVersion: "1.1.1-preview.6", currentBuild: 10100, includePreviews: false)
        }
        XCTAssertFalse(update("other.ipa (build 10102)").hasUpdate)
        XCTAssertFalse(update(name + " (build 10099)").hasUpdate)
        XCTAssertTrue(update(name + " (build 10101)").hasUpdate)
    }

    @MainActor func testReactiveAppLocaleAndStoreColorScheme() async throws {
        let suite = "VVRemoteAppStoreTests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        XCTAssertEqual(VVAppLocale.resolveLanguageTag(preference: "system", preferredLanguages: ["zh-Hans-CN"]), "zh-Hans")
        XCTAssertEqual(VVAppLocale.resolveLanguageTag(preference: "system", preferredLanguages: ["en-US"]), "en")
        XCTAssertEqual(VVAppLocale.resolveLanguageTag(preference: "zh-Hans", preferredLanguages: ["en-US"]), "zh-Hans")
        XCTAssertEqual(VVAppLocale.resolveLanguageTag(preference: "en", preferredLanguages: ["zh-Hans-CN"]), "en")

        let store = VVAppStore(defaults: defaults)
        XCTAssertNil(store.resolvedColorScheme)
        store.appearance = "dark"
        XCTAssertEqual(store.resolvedColorScheme, .dark)
        store.appearance = "light"
        XCTAssertEqual(store.resolvedColorScheme, .light)
        store.language = "zh-Hans"
        XCTAssertEqual(store.resolvedLocale.identifier, "zh-Hans")
        store.language = "en"
        XCTAssertEqual(store.resolvedLocale.identifier, "en")
    }
}
