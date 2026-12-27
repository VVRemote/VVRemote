import Combine
import Foundation

struct VVUpdateReport: Equatable {
    let currentVersion: String
    let currentBuild: Int
    let latestVersion: String
    let latestBuild: Int
    let isPreview: Bool
    let hasUpdate: Bool
    let releaseNotes: String
    let releaseURL: URL

    var versionKey: String { "\(latestVersion)#\(latestBuild)" }
    var displayVersion: String { "v\(latestVersion)" }
}

struct VVReleaseVersion: Comparable, Equatable {
    let major: Int
    let minor: Int
    let patch: Int
    let prerelease: String?

    init?(_ raw: String) {
        var cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.hasPrefix("v") || cleaned.hasPrefix("V") {
            cleaned.removeFirst()
        }
        guard !cleaned.isEmpty else { return nil }
        let mainAndPre = cleaned.split(separator: "-", maxSplits: 1, omittingEmptySubsequences: false)
        let parts = mainAndPre[0].split(separator: ".", omittingEmptySubsequences: false)
        let nums = parts.compactMap { Int($0) }
        guard (2...3).contains(parts.count), parts.count == nums.count,
              parts.allSatisfy({ !$0.isEmpty && $0.utf8.allSatisfy { (48...57).contains($0) } })
        else { return nil }
        major = nums[0]
        minor = nums[1]
        patch = nums.count == 3 ? nums[2] : 0
        if mainAndPre.count == 2 {
            let pre = String(mainAndPre[1]).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !pre.isEmpty else { return nil }
            prerelease = pre.lowercased()
        } else {
            prerelease = nil
        }
    }

    var coreTuple: (Int, Int, Int) { (major, minor, patch) }

    static func < (lhs: VVReleaseVersion, rhs: VVReleaseVersion) -> Bool {
        if lhs.coreTuple != rhs.coreTuple {
            return lhs.coreTuple < rhs.coreTuple
        }
        switch (lhs.prerelease, rhs.prerelease) {
        case (nil, nil):
            return false
        case (.some, nil):
            return true
        case (nil, .some):
            return false
        case (.some(let lp), .some(let rp)):
            return lp.compare(rp, options: .numeric) == .orderedAscending
        }
    }
}

@MainActor
final class VVAppUpdater: ObservableObject {
    typealias Transport = @Sendable (URLRequest) async throws -> (statusCode: Int, headers: [String: String], body: Data)

    static let officialReleasesPage = URL(string: "https://github.com/VVRemote/VVRemote/releases")!
    static let releaseListAPI = URL(string: "https://api.github.com/repos/VVRemote/VVRemote/releases?per_page=30")!
    static let latestReleaseAPI = URL(string: "https://api.github.com/repos/VVRemote/VVRemote/releases/latest")!
    static let sessionDebounceSeconds: TimeInterval = 120

    static let autoCheckKey = "update.autoCheck"
    static let previewsKey = "update.previews"
    static let ignoredVersionKey = "update.ignoredVersion"

    static let shared = VVAppUpdater()

    @Published private(set) var report: VVUpdateReport?
    @Published private(set) var checking = false
    @Published private(set) var lastManualError: Bool = false

    private struct CachedEntry {
        let etag: String
        let body: Data
    }

    private let defaults: UserDefaults
    private let currentVersion: String
    private let currentBuild: Int
    private let transport: Transport
    private let clock: () -> TimeInterval
    private var httpCache: [URL: CachedEntry] = [:]
    private var lastAutoCheckTime: TimeInterval?

    init(defaults: UserDefaults = .standard,
         currentVersion: String? = nil,
         currentBuild: Int? = nil,
         clock: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime },
         transport: Transport? = nil) {
        self.defaults = defaults
        let info = Bundle.main.infoDictionary
        let releaseTag = info?["VVReleaseTag"] as? String
        self.currentVersion = currentVersion
            ?? releaseTag.flatMap { VVReleaseVersion($0) == nil ? nil : String($0.dropFirst()) }
            ?? (info?["CFBundleShortVersionString"] as? String)
            ?? "1.1.1"
        self.currentBuild = currentBuild
            ?? ((info?["CFBundleVersion"] as? String).flatMap(Int.init))
            ?? 1
        self.clock = clock
        self.transport = transport ?? Self.defaultTransport
    }

    var currentDisplayVersion: String { "v\(currentVersion) (\(currentBuild))" }

    var autoCheckEnabled: Bool {
        defaults.object(forKey: Self.autoCheckKey) as? Bool ?? true
    }

    var includePreviews: Bool {
        defaults.bool(forKey: Self.previewsKey)
    }

    var promptCandidate: VVUpdateReport? {
        guard autoCheckEnabled, let report, report.hasUpdate, includePreviews || !report.isPreview else { return nil }
        let ignored = defaults.string(forKey: Self.ignoredVersionKey) ?? ""
        return report.versionKey == ignored ? nil : report
    }

    func setAutoCheckEnabled(_ enabled: Bool) {
        defaults.set(enabled, forKey: Self.autoCheckKey)
        objectWillChange.send()
        if enabled {
            Task { await precheckIfNeeded() }
        }
    }

    func setIncludePreviews(_ enabled: Bool) {
        defaults.set(enabled, forKey: Self.previewsKey)
        invalidateChannelCache()
        objectWillChange.send()
        if autoCheckEnabled {
            Task { await checkNow() }
        }
    }

    func skip(_ candidate: VVUpdateReport) {
        defaults.set(candidate.versionKey, forKey: Self.ignoredVersionKey)
        objectWillChange.send()
    }

    func invalidateChannelCache() {
        httpCache.removeAll()
        lastAutoCheckTime = nil
        report = nil
        lastManualError = false
    }

    func precheckIfNeeded() async {
        guard autoCheckEnabled, !checking else { return }
        let now = clock()
        if let last = lastAutoCheckTime, (now - last) < Self.sessionDebounceSeconds {
            return
        }
        lastAutoCheckTime = now
        _ = await performCheck(manual: false)
    }

    @discardableResult
    func checkNow() async -> VVUpdateReport? {
        await performCheck(manual: true)
    }

    private func performCheck(manual: Bool) async -> VVUpdateReport? {
        if checking { return report }
        checking = true
        if manual { lastManualError = false }
        defer { checking = false }

        let previews = includePreviews
        do {
            let listData = try await fetchCached(Self.releaseListAPI)
            guard var releases = try JSONSerialization.jsonObject(with: listData) as? [[String: Any]] else {
                throw URLError(.cannotParseResponse)
            }
            if !previews && releases.count >= 30 && !releases.contains(where: Self.isStableReleaseObject) {
                if let latestData = try? await fetchCached(Self.latestReleaseAPI),
                   let latestObj = try? JSONSerialization.jsonObject(with: latestData) as? [String: Any] {
                    releases.append(latestObj)
                }
            }
            let evaluated = Self.evaluate(releases: releases,
                                          currentVersion: currentVersion,
                                          currentBuild: currentBuild,
                                          includePreviews: includePreviews)
            lastManualError = false
            report = evaluated
            return evaluated
        } catch {
            if manual { lastManualError = true }
            return nil
        }
    }

    private func fetchCached(_ url: URL) async throws -> Data {
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 10)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue("2022-11-28", forHTTPHeaderField: "X-GitHub-Api-Version")
        request.setValue("VVRemote-iPad-Updater/\(currentVersion)", forHTTPHeaderField: "User-Agent")
        let cached = httpCache[url]
        if let etag = cached?.etag, !etag.isEmpty {
            request.setValue(etag, forHTTPHeaderField: "If-None-Match")
        }
        let response = try await transport(request)
        if response.statusCode == 304, let body = cached?.body {
            return body
        }
        guard (200...299).contains(response.statusCode) else {
            throw URLError(.badServerResponse)
        }
        if let etag = Self.headerValue("ETag", in: response.headers), !etag.isEmpty {
            httpCache[url] = CachedEntry(etag: etag, body: response.body)
        }
        return response.body
    }

    private static func headerValue(_ name: String, in headers: [String: String]) -> String? {
        let target = name.lowercased()
        return headers.first { $0.key.lowercased() == target }?.value
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static let defaultTransport: Transport = { request in
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw URLError(.badServerResponse)
        }
        var headers: [String: String] = [:]
        for (k, v) in http.allHeaderFields {
            if let ks = k as? String, let vs = v as? String {
                headers[ks] = vs
            }
        }
        return (http.statusCode, headers, data)
    }

    private static func isStableReleaseObject(_ obj: [String: Any]) -> Bool {
        guard (obj["draft"] as? Bool) != true,
              (obj["prerelease"] as? Bool) != true,
              let tag = obj["tag_name"] as? String,
              let ver = VVReleaseVersion(tag) else { return false }
        return ver.prerelease == nil
    }

    static func sanitizedReleaseURL(_ raw: String?) -> URL {
        guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              let url = URL(string: raw),
              url.scheme?.lowercased() == "https",
              url.host?.lowercased() == "github.com",
              url.user == nil, url.password == nil, url.port == nil,
              url.path == "/VVRemote/VVRemote/releases" || url.path.hasPrefix("/VVRemote/VVRemote/releases/")
        else { return officialReleasesPage }
        return url
    }

    private static func isTabletAsset(_ asset: [String: Any]) -> Bool {
        let name = ((asset["name"] as? String) ?? "").lowercased()
        return name.contains("ipad") && (name.hasSuffix(".ipa") || name.hasSuffix(".zip"))
    }

    static func extractBuildNumber(from assets: [[String: Any]]) -> Int {
        func parseLabelBuild(_ asset: [String: Any]) -> Int? {
            guard let name = asset["name"] as? String, let label = asset["label"] as? String else { return nil }
            let prefix = name + " (build "
            guard label.hasPrefix(prefix), label.hasSuffix(")") else { return nil }
            let digits = label.dropFirst(prefix.count).dropLast()
            guard !digits.isEmpty, digits.utf8.allSatisfy({ (48...57).contains($0) }) else { return nil }
            return Int(digits)
        }
        for asset in assets {
            if isTabletAsset(asset), let b = parseLabelBuild(asset), b > 0 {
                return b
            }
        }
        return 0
    }

    static func evaluate(releases: [[String: Any]],
                         currentVersion: String,
                         currentBuild: Int,
                         includePreviews: Bool) -> VVUpdateReport {
        let installed = VVReleaseVersion(currentVersion) ?? VVReleaseVersion("1.1.1")!
        struct Candidate {
            let versionString: String
            let parsed: VVReleaseVersion
            let build: Int
            let preview: Bool
            let notes: String
            let url: URL
        }
        var best: Candidate?
        for rel in releases {
            if (rel["draft"] as? Bool) == true { continue }
            guard let tag = rel["tag_name"] as? String,
                  let parsed = VVReleaseVersion(tag) else { continue }
            let preview = ((rel["prerelease"] as? Bool) == true) || (parsed.prerelease != nil)
            if preview && !includePreviews { continue }
            let assets = (rel["assets"] as? [[String: Any]]) ?? []
            guard assets.contains(where: isTabletAsset) else { continue }
            let build = extractBuildNumber(from: assets)
            if currentBuild >= 10_000 && (build <= currentBuild || parsed < installed) { continue }
            var cleanTag = tag.trimmingCharacters(in: .whitespacesAndNewlines)
            if cleanTag.hasPrefix("v") || cleanTag.hasPrefix("V") { cleanTag.removeFirst() }
            let cand = Candidate(
                versionString: cleanTag,
                parsed: parsed,
                build: build,
                preview: preview,
                notes: ((rel["body"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                url: sanitizedReleaseURL(rel["html_url"] as? String)
            )
            if let prev = best {
                let newer = currentBuild >= 10_000 ? cand.build > prev.build :
                    (cand.parsed > prev.parsed || (cand.parsed == prev.parsed && cand.build > prev.build))
                if newer {
                    best = cand
                }
            } else {
                best = cand
            }
        }
        guard let winner = best else {
            return VVUpdateReport(
                currentVersion: currentVersion,
                currentBuild: currentBuild,
                latestVersion: currentVersion,
                latestBuild: currentBuild,
                isPreview: false,
                hasUpdate: false,
                releaseNotes: "",
                releaseURL: officialReleasesPage
            )
        }
        let newerSemver = winner.parsed > installed
        let newerCiBuild = (winner.parsed == installed)
            && (currentBuild >= 10_000)
            && (winner.build > currentBuild)
        return VVUpdateReport(
            currentVersion: currentVersion,
            currentBuild: currentBuild,
            latestVersion: winner.versionString,
            latestBuild: winner.build,
            isPreview: winner.preview,
            hasUpdate: newerSemver || newerCiBuild,
            releaseNotes: winner.notes,
            releaseURL: winner.url
        )
    }
}
